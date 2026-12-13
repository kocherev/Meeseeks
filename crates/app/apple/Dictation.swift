import AVFAudio
import Foundation
import Speech
import UIKit

// SpeechAnalyzer is a Swift async API. Only text and lifecycle events cross into Rust.
typealias Report = @convention(c) (UInt64, Int32, UnsafePointer<CChar>) -> Void

private enum Event: Int32 {
    case partial, finished, denied, interrupted, listening, unavailable
}

@MainActor
private final class Dictation {
    static var current: Dictation?
    let id: UInt64
    let report: Report
    let engine = AVAudioEngine()
    var listening = false
    var finishing = false
    var ownsAudio = false
    var transcript = ""
    var finish: (() -> Void)?
    var cancel: (() -> Void)?
    var setup: Task<Void, Never>?
    var observers: [NSObjectProtocol] = []

    init(id: UInt64, report: @escaping Report) {
        self.id = id
        self.report = report
    }

    func start() {
        setup = Task { [self] in
            guard await AVAudioApplication.requestRecordPermission() else {
                return end(.denied)
            }
            guard Self.current === self, !finishing else { return }
            do {
                let audio = AVAudioSession.sharedInstance()
                try audio.setCategory(.record, mode: .measurement)
                try audio.setActive(true)
                ownsAudio = true
                for name in [UIApplication.didEnterBackgroundNotification, AVAudioSession.interruptionNotification, Notification.Name.AVAudioEngineConfigurationChange] {
                    observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                        Task { @MainActor in
                            if let self, self.listening { self.end(.interrupted) }
                        }
                    })
                }
                if #available(iOS 26, *), SpeechTranscriber.isAvailable,
                   let locale = await SpeechTranscriber.supportedLocale(equivalentTo: .current),
                   await SpeechTranscriber.installedLocales.contains(locale) {
                    try await analyze(locale)
                } else {
                    try await recognize()
                }
            } catch {
                end(.interrupted)
            }
        }
    }

    func listen(_ tap: @escaping AVAudioNodeTapBlock) throws {
        guard Self.current === self, !finishing, UIApplication.shared.applicationState == .active else {
            return end(.interrupted)
        }
        let node = engine.inputNode
        let format = node.outputFormat(forBus: 0)
        guard format.sampleRate > 0, format.channelCount > 0 else { return end(.interrupted) }
        node.installTap(onBus: 0, bufferSize: 1024, format: format, block: tap)
        listening = true
        try engine.start()
        report(id, Event.listening.rawValue, "")
    }

    @available(iOS 26, *)
    func analyze(_ locale: Locale) async throws {
        let recognizer = SpeechTranscriber(locale: locale, transcriptionOptions: [],
            reportingOptions: [.volatileResults, .fastResults], attributeOptions: [])
        let analyzer = SpeechAnalyzer(modules: [recognizer])
        let source = engine.inputNode.outputFormat(forBus: 0)
        guard let format = await SpeechAnalyzer.bestAvailableAudioFormat(compatibleWith: [recognizer], considering: source),
              let converter = AVAudioConverter(from: source, to: format) else { return end(.interrupted) }
        try Task.checkCancellation()
        let (stream, sink) = AsyncStream<AnalyzerInput>.makeStream(bufferingPolicy: .bufferingOldest(96))
        let reader = Task { [weak self] in
            guard let self else { return }
            do {
                var stable = ""
                for try await result in recognizer.results {
                    guard Self.current === self else { return }
                    let text = String(result.text.characters)
                    transcript = stable + text
                    if result.isFinal { stable = transcript }
                    report(id, Event.partial.rawValue, transcript)
                }
            } catch {
                self.end(.interrupted)
                throw error
            }
        }
        // Capture immediately while the on-device model warms up. A short utterance
        // can end before the analyzer is ready to drain the stream.
        let ready = Task {
            try await analyzer.prepareToAnalyze(in: format)
            try Task.checkCancellation()
            try await analyzer.start(inputSequence: stream)
        }
        cancel = {
            sink.finish()
            ready.cancel()
            reader.cancel()
            Task { await analyzer.cancelAndFinishNow() }
        }
        finish = { [weak self] in
            sink.finish()
            Task { @MainActor in
                do {
                    try await ready.value
                    try await analyzer.finalizeAndFinishThroughEndOfInput()
                    try await reader.value
                    self?.end(.finished)
                } catch { self?.end(.interrupted) }
            }
        }
        try listen { buffer, _ in
            let capacity = ceil(Double(buffer.frameLength) * format.sampleRate / source.sampleRate)
            guard let output = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(capacity)) else { return }
            var consumed = false
            let status = converter.convert(to: output, error: nil) { _, state in
                state.pointee = consumed ? .noDataNow : .haveData
                defer { consumed = true }
                return consumed ? nil : buffer
            }
            if status != .error && output.frameLength > 0 {
                sink.yield(AnalyzerInput(buffer: output))
            }
        }
        try await ready.value
    }

    func recognize() async throws {
        guard let recognizer = SFSpeechRecognizer(), recognizer.supportsOnDeviceRecognition else { return end(.unavailable) }
        let allowed = await withCheckedContinuation { reply in
            SFSpeechRecognizer.requestAuthorization { reply.resume(returning: $0 == .authorized) }
        }
        guard allowed else { return end(.denied) }
        try Task.checkCancellation()
        let input = SFSpeechAudioBufferRecognitionRequest()
        input.requiresOnDeviceRecognition = true
        input.shouldReportPartialResults = true
        input.addsPunctuation = true
        let task = recognizer.recognitionTask(with: input) { [weak self] result, error in
            Task { @MainActor in
                guard let self, Self.current === self else { return }
                if let result {
                    self.transcript = result.bestTranscription.formattedString
                    self.report(self.id, Event.partial.rawValue, self.transcript)
                }
                if error != nil { self.end(.interrupted) }
                else if result?.isFinal == true { self.end(.finished) }
            }
        }
        finish = { input.endAudio() }
        cancel = { task.cancel() }
        try listen { buffer, _ in input.append(buffer) }
    }

    func releaseAudio() {
        observers.forEach(NotificationCenter.default.removeObserver)
        observers.removeAll()
        if listening {
            listening = false
            engine.stop()
            engine.inputNode.removeTap(onBus: 0)
        }
        if ownsAudio {
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
            ownsAudio = false
        }
    }

    func stop() {
        guard !finishing else { return }
        finishing = true
        guard listening, let finish else { return end(.finished) }
        releaseAudio()
        finish()
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(5))
            self?.end(.interrupted)
        }
    }

    func end(_ event: Event?) {
        guard Self.current === self else { return }
        Self.current = nil
        releaseAudio()
        setup?.cancel()
        cancel?()
        cancel = nil
        finish = nil
        if let event { report(id, event.rawValue, transcript) }
    }
}

@MainActor @_cdecl("meeseeks_voice_start")
func start(_ id: UInt64, report: @escaping Report) {
    Dictation.current?.end(nil)
    let session = Dictation(id: id, report: report)
    Dictation.current = session
    session.start()
}

@MainActor @_cdecl("meeseeks_voice_stop")
func stop(_ id: UInt64, cancel: Bool) {
    guard let session = Dictation.current, session.id == id else { return }
    if cancel { session.end(nil) } else { session.stop() }
}
