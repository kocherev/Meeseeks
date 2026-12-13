use super::{Control, Draft, Item, NSString, TextEdit, update};
use crate::{
    help::Help,
    ios::{dictation::Dictation, native},
};
use objc2::{DefinedClass, MainThreadOnly};
use objc2_ui_kit::{NSObjectUIAccessibility, UIColor};
use std::{
    ffi::{CStr, c_char},
    sync::atomic::{AtomicU64, Ordering},
};

// Keep the callback values in sync with Event in apple/Dictation.swift.
const PARTIAL: i32 = 0;
const FINISHED: i32 = 1;
const DENIED: i32 = 2;
const LISTENING: i32 = 4;
const UNAVAILABLE: i32 = 5;

unsafe extern "C" {
    fn meeseeks_voice_start(id: u64, report: extern "C" fn(u64, i32, *const c_char));
    fn meeseeks_voice_stop(id: u64, cancel: bool);
}

extern "C" fn report(id: u64, event: i32, value: *const c_char) {
    // SAFETY: Swift lends the UTF-8 transcript for this main-actor call.
    let text = unsafe { CStr::from_ptr(value) }.to_string_lossy();
    native::with_draft(|control| control.receive(id, event, &text));
}

impl Draft {
    pub(super) fn record(&self) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if self.voice.get().id().is_some()
            || !self.text.text().is_empty()
            || self.mic.superview().is_none()
        {
            return;
        }
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut state = Dictation::Idle;
        state.start(id);
        self.voice.set(state);
        self.text.resignFirstResponder();
        self.text.setUserInteractionEnabled(false);
        self.text
            .setTextColor(Some(&UIColor::secondaryLabelColor()));
        self.show(&self.mic, false);
        self.show(&self.file, false);
        self.show(&self.stop, true);
        self.stop.setEnabled(true);
        self.show(&self.send, true);
        self.send.setEnabled(false);
        self.hint.setText(Some(&NSString::from_str("Starting…")));
        // SAFETY: all buttons and the speech adapter run on the main thread.
        unsafe {
            meeseeks_voice_start(id, report);
        }
    }

    pub(super) fn finish(&self, send: bool) {
        let mut state = self.voice.get();
        if let Some(id) = state.id()
            && state.stop(send)
        {
            self.voice.set(state);
            self.stop.setEnabled(false);
            self.send.setEnabled(false);
            // SAFETY: only the live session receives this main-thread request.
            unsafe {
                meeseeks_voice_stop(id, false);
            }
        }
    }

    pub(super) fn cancel_voice(&self) {
        if let Some(id) = self.voice.take().id() {
            // SAFETY: disarm callbacks before releasing or replacing the editor.
            unsafe {
                meeseeks_voice_stop(id, true);
            }
            self.text.setTextColor(Some(&UIColor::labelColor()));
            self.text.setUserInteractionEnabled(true);
            self.show(&self.stop, false);
        }
    }
}

impl Control {
    fn receive(&self, id: u64, event: i32, value: &str) {
        let Item::Message(editor) = self.target.ivars() else {
            return;
        };
        let mut state = editor.voice.get();
        if !state.live(id) {
            return;
        }
        if event == LISTENING {
            editor.hint.setText(Some(&NSString::from_str("Listening…")));
            return;
        }
        let value = value.trim();
        let text = NSString::from_str(value);
        editor.text.setText(Some(&text));
        editor.hint.setHidden(!value.is_empty());
        editor.measure();
        if !value.is_empty() {
            editor
                .text
                .scrollRangeToVisible(objc2_foundation::NSRange::new(text.length(), 0));
        }
        if event == PARTIAL {
            editor
                .send
                .setEnabled(!value.is_empty() && matches!(state, Dictation::Recording(_)));
            return;
        }
        let send = state.finish(id, event == FINISHED);
        editor.voice.set(state);
        editor.show(&editor.stop, false);
        editor.show(&editor.file, true);
        editor.text.setTextColor(Some(&UIColor::labelColor()));
        editor.text.setUserInteractionEnabled(true);
        editor.show(&editor.mic, value.is_empty());
        editor.show(&editor.send, !value.is_empty());
        editor
            .hint
            .setText(editor.text.accessibilityLabel(self.target.mtm()).as_deref());
        let error = match event {
            FINISHED => None,
            DENIED => Some(Help::new(
                "Dictation needs permission",
                "Allow microphone and speech access in Settings.",
            )),
            UNAVAILABLE => Some(Help::new(
                "Dictation unavailable",
                "Enable on-device dictation for your language in Keyboard settings.",
            )),
            _ => Some(Help::new(
                "Dictation interrupted",
                "Check the draft before sending.",
            )),
        };
        let edit = editor.edits.queue();
        let value = value.to_owned();
        update(move |chat, tx| {
            let _pending = edit;
            if !chat.latest.paired || !chat.draft.text.is_empty() || chat.pending.is_some() {
                return;
            }
            if let Some(error) = error {
                chat.error = Some(error)
            }
            if !value.is_empty() {
                chat.draft = TextEdit::new(value);
                chat.changed(tx);
                if send {
                    chat.submit(tx)
                } else {
                    chat.focus_draft(tx)
                }
            }
        });
    }
}
