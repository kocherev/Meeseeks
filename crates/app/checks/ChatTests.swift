import XCTest

@MainActor
final class ChatTests: XCTestCase {
  private let app = XCUIApplication(bundleIdentifier: "com.kocherev.meeseeks.preview")

  private func open(_ scene: String) {
    app.launchArguments = ["--scene", scene]
    app.launch()
    XCTAssertTrue(app.wait(for: .runningForeground, timeout: 20))
  }

  private func shot(_ name: String) {
    let item = XCTAttachment(screenshot: app.screenshot())
    item.name = name
    item.lifetime = .keepAlways
    add(item)
  }

  private func wait(_ element: XCUIElement, _ name: String) -> Bool {
    if element.waitForExistence(timeout: 6) { return true }
    if app.state == .runningForeground { shot("missing-" + name) }
    XCTFail("Missing " + name)
    return false
  }

  func testKeyboardTravel() {
    open("notes")
    let field = app.textViews["message"]
    let plus = app.buttons["file"]
    let keyboard = app.keyboards.firstMatch
    guard wait(field, "message"), wait(plus, "file") else { return }
    let resting = plus.frame.maxY
    field.tap()
    guard keyboard.waitForExistence(timeout: 5) else {
      XCTFail("Enable the simulator software keyboard to check keyboard travel")
      return
    }
    let raised = plus.frame.maxY
    XCTAssertLessThan(raised, resting)
    // On the portrait iPhone simulator, XCTest excludes the prediction row from the key grid.
    let keyboardTop = keyboard.frame.minY - 44
    XCTAssertEqual(keyboardTop - raised, 10 + 4, accuracy: 2)
    field.typeText("How about the other offices?\nAny updates?")
    XCTAssertEqual(plus.frame.maxY, raised, accuracy: 1)
    shot("lower")
    let start = app.coordinate(withNormalizedOffset: CGVector(dx: 0.52, dy: 0.24))
    let end = start.withOffset(CGVector(dx: 0, dy: 206))
    start.press(forDuration: 0.04, thenDragTo: end, withVelocity: .slow, thenHoldForDuration: 0.28)
    XCTAssertTrue(keyboard.waitForNonExistence(timeout: 5))
    XCTAssertEqual(plus.frame.maxY, resting, accuracy: 1)
    XCTAssertTrue((field.value as? String)?.contains("Any updates?") == true)
    shot("restored")
  }

  func testNativeDraft() {
    open("chat")
    let field = app.textViews["message"]
    guard wait(field, "message") else { return }
    let plus = app.buttons["file"]
    let mic = app.buttons["mic"]
    let send = app.buttons["send"]
    guard wait(plus, "file"), wait(mic, "mic") else { return }
    XCTAssertFalse(app.buttons["search"].exists)
    XCTAssertFalse(app.buttons["settings"].exists)
    shot("chat")
    XCTAssertEqual(plus.frame.width, 44, accuracy: 0.5)
    XCTAssertEqual(plus.frame.height, 44, accuracy: 0.5)
    XCTAssertEqual(field.frame.height, 44, accuracy: 0.5)
    XCTAssertEqual(plus.frame.minY, field.frame.minY, accuracy: 0.5)
    XCTAssertEqual(plus.frame.maxY, field.frame.maxY, accuracy: 0.5)
    XCTAssertEqual(mic.frame.width, 44, accuracy: 0.5)
    XCTAssertEqual(mic.frame.height, 44, accuracy: 0.5)
    XCTAssertEqual(mic.frame.midY, plus.frame.midY, accuracy: 0.5)
    XCTAssertEqual(field.frame.minX, plus.frame.maxX, accuracy: 0.5)
    XCTAssertEqual(mic.frame.minX, field.frame.maxX, accuracy: 0.5)
    XCTAssertFalse(send.exists)
    XCTAssertTrue(mic.isEnabled)
    field.tap()
    field.typeText("Keep this")
    XCTAssertEqual(plus.frame.minY, field.frame.minY, accuracy: 0.5)
    guard wait(send, "send") else { return }
    XCTAssertFalse(mic.exists)
    XCTAssertTrue(send.isEnabled)
    shot("typing")
    field.typeText("\nLine two")
    let second = field.frame.height
    XCTAssertEqual(second, 52, accuracy: 2)
    field.typeText("\nLine three")
    XCTAssertTrue((field.value as? String)?.contains("Line three") == true)
    XCTAssertEqual(field.frame.height - second, 21, accuracy: 2)
    XCTAssertEqual(plus.frame.midY, send.frame.midY, accuracy: 1)
    XCTAssertEqual(field.frame.maxY, plus.frame.minY, accuracy: 1)
    XCTAssertLessThan(field.frame.minX, plus.frame.midX)
    XCTAssertGreaterThan(field.frame.maxX, send.frame.midX)
    if app.keyboards.firstMatch.exists {
      XCTAssertLessThanOrEqual(plus.frame.maxY, app.keyboards.firstMatch.frame.minY + 1)
    }
    shot("multiline")
    app.buttons["profile"].tap()
    let search = app.buttons["search"]
    guard wait(search, "search") else { return }
    search.tap()
    let query = app.textFields["query"]
    guard wait(query, "query") else { return }
    query.tap()
    query.typeText("Bayside")
    XCTAssertEqual(query.value as? String, "Bayside")
    XCTAssertTrue(app.buttons["locate-preview-2"].waitForExistence(timeout: 5))
    XCTAssertFalse(app.buttons["locate-preview-1"].exists)
    shot("search")
    app.buttons["close-search"].tap()
    guard wait(field, "draft-retained") else { return }
    XCTAssertTrue((field.value as? String)?.contains("Keep this") == true)
    app.buttons["profile"].tap()
    let toggle = app.switches["notifications"]
    guard wait(toggle, "notifications") else { return }
    shot("settings")
    app.buttons["done"].tap()
    guard wait(field, "return") else { return }
    XCTAssertTrue((field.value as? String)?.contains("Line three") == true)
    shot("returned")
  }

  // The controls and eyes can still appear when the gallery loses its bodies.
  private func assertBodyVisible(_ button: XCUIElement, solidTeal: Bool = false) throws {
    let tile = try XCTUnwrap(button.screenshot().image.cgImage)
    var pixels = [UInt8](repeating: 0, count: 16 * 16 * 4)
    let tinted = try pixels.withUnsafeMutableBytes { bytes in
      let context = try XCTUnwrap(CGContext(
        data: bytes.baseAddress, width: 16, height: 16, bitsPerComponent: 8, bytesPerRow: 64,
        space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
      ))
      context.draw(tile, in: CGRect(x: 0, y: 0, width: 16, height: 16))
      return stride(from: 0, to: bytes.count, by: 4).filter {
        Int(bytes[$0 + 2]) - Int(bytes[$0]) > 60
      }.count
    }
    XCTAssertGreaterThan(tinted, 40, "Missing body in \(button.identifier)")
    if solidTeal {
      // A teal Glass tile has a gradient. Flat has a large area of the exact swatch.
      var solid = 0
      for i in stride(from: 0, to: pixels.count, by: 4) {
        let red = Int(pixels[i])
        let green = Int(pixels[i + 1])
        let blue = Int(pixels[i + 2])
        if abs(red - 20) < 12 && abs(green - 179) < 12 && abs(blue - 165) < 12 {
          solid += 1
        }
      }
      XCTAssertGreaterThan(solid, 20, "Expected a solid teal portrait")
    }
  }

  func testPortraitSelection() throws {
    open("chat")
    let profile = app.buttons["profile"]
    guard wait(profile, "profile") else { return }
    profile.tap()
    let chad = app.buttons["face-0"]
    guard wait(chad, "chad") else { return }
    shot("initial-gallery")
    try assertBodyVisible(chad)
    try assertBodyVisible(app.buttons["face-23"])
    chad.tap()
    let glass = app.buttons["material-item-2"]
    guard wait(glass, "glass") else { return }
    glass.tap()
    let teal = app.buttons["color-4"]
    teal.tap()
    shot("chad-glass")
    try assertBodyVisible(app.buttons["face-23"])
    app.buttons["done"].tap()
    guard wait(profile, "chad-in-chat") else { return }
    shot("chad-chat")
    profile.tap()
    guard wait(chad, "saved-chad") else { return }
    XCTAssertTrue(chad.isSelected)
    XCTAssertTrue(teal.isSelected)
    XCTAssertTrue(glass.isSelected)
    shot("chad-glass-restored")
    let meeseeks = app.buttons["face-24"]
    meeseeks.tap()
    shot("meeseeks-glass")
    XCTAssertTrue(glass.isSelected)
    let flat = app.buttons["material-item-1"]
    flat.tap()
    XCTAssertTrue(flat.isSelected)
    chad.tap()
    XCTAssertTrue(flat.isSelected)
    shot("chad-flat")
    meeseeks.tap()
    XCTAssertTrue(flat.isSelected)
    XCTAssertTrue(teal.isSelected)
    try assertBodyVisible(meeseeks)
    shot("meeseeks-flat")
    app.buttons["done"].tap()
    guard wait(profile, "flat-in-chat") else { return }
    shot("meeseeks-flat-chat")
    profile.tap()
    guard wait(meeseeks, "saved-meeseeks") else { return }
    XCTAssertTrue(meeseeks.isSelected)
    XCTAssertTrue(flat.isSelected)
    XCTAssertTrue(teal.isSelected)
    try assertBodyVisible(meeseeks, solidTeal: true)
    shot("meeseeks-flat-restored")
  }

  func testComposerWrapAndShrink() {
    open("chat")
    let field = app.textViews["message"]
    let plus = app.buttons["file"]
    let send = app.buttons["send"]
    guard wait(field, "message"), wait(plus, "file"), wait(app.buttons["mic"], "mic") else { return }
    field.tap()
    XCTAssertEqual(field.frame.height, 44, accuracy: 1)
    field.typeText("Can you suggest ")
    XCTAssertEqual(field.frame.minX, plus.frame.maxX, accuracy: 1)
    XCTAssertEqual(field.frame.maxY, send.frame.maxY, accuracy: 1)
    let anchor = send.frame
    let rest = "two times for Friday afternoon?"
    field.typeText(rest)
    XCTAssertEqual(field.frame.height, 52, accuracy: 2)
    shot("two-lines")
    let more = " Please include the time zone."
    field.typeText(more)
    XCTAssertEqual(field.frame.maxY, plus.frame.minY, accuracy: 1)
    XCTAssertLessThan(field.frame.minX, plus.frame.midX)
    XCTAssertGreaterThan(field.frame.maxX, send.frame.midX)
    XCTAssertEqual(send.frame.maxY, anchor.maxY, accuracy: 1)
    shot("wrapped")
    field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: rest.count + more.count))
    let short = NSPredicate(format: "value == %@", "Can you suggest ")
    let deleted = XCTNSPredicateExpectation(predicate: short, object: field)
    XCTAssertEqual(XCTWaiter.wait(for: [deleted], timeout: 5), .completed)
    XCTAssertEqual(field.value as? String, "Can you suggest ")
    XCTAssertEqual(field.frame.height, 44, accuracy: 1)
    XCTAssertEqual(field.frame.minX, plus.frame.maxX, accuracy: 1)
    XCTAssertEqual(field.frame.maxY, send.frame.maxY, accuracy: 1)
    shot("collapsed")
  }

  func testAttachmentMenu() {
    open("chat")
    let plus = app.buttons["file"]
    guard wait(plus, "file") else { return }
    let anchor = plus.frame
    plus.tap()
    guard wait(app.buttons["Photo Library"], "photos"),
          wait(app.buttons["Choose File"], "files") else { return }
    let file = app.buttons["Choose File"].frame
    XCTAssertLessThan(file.width, app.frame.width * 0.8)
    XCTAssertLessThan(file.midY, anchor.midY)
    XCTAssertLessThan(file.minX, anchor.maxX)
    XCTAssertFalse(app.sheets.firstMatch.exists)
    XCTAssertFalse(app.keyboards.firstMatch.exists)
    XCTAssertTrue(app.buttons["Photo Library"].isHittable)
    shot("attachment-menu")
    app.buttons["Photo Library"].tap()
    let cancel = app.buttons["Cancel"]
    guard wait(cancel, "photo-picker") else { return }
    cancel.tap()
    guard wait(plus, "return") else { return }
    XCTAssertFalse(app.buttons["send"].exists)
    XCTAssertTrue(app.buttons["mic"].isEnabled)
  }

  func testReactions() {
    open("chat")
    guard wait(app.textViews["message"], "message") else { return }
    let answer = app.staticTexts.matching(
      NSPredicate(format: "label CONTAINS %@", "Bayside Dental")
    ).firstMatch
    guard wait(answer, "answer") else { return }
    shot("reply-before")
    answer.press(forDuration: 0.75)
    let up = app.buttons["Thumbs up"]
    guard wait(up, "react") else { return }
    shot("menu")
    up.tap()
    shot("reacted")
    XCTAssertFalse(app.buttons["history-area"].exists)
    let badge = app.buttons["badge-chad-preview-2"]
    guard wait(badge, "badge") else { return }
    badge.tap()
    let remove = app.buttons["react-0"]
    guard wait(remove, "remove") else { return }
    XCTAssertEqual(remove.label.lowercased(), "remove thumbs up")
    remove.tap()
    XCTAssertTrue(badge.waitForNonExistence(timeout: 3))
    shot("removed")
  }

  func testPairing() {
    open("pair")
    let field = app.secureTextFields["invite"]
    guard wait(field, "secure-invitation") else { return }
    XCTAssertTrue(field.isEnabled)
    shot("pair")
    field.tap()
    field.typeText("unusable")
    let masked = field.value as? String ?? ""
    XCTAssertFalse(masked.contains("unusable"))
    XCTAssertFalse(masked.isEmpty)
    XCTAssertEqual(masked, String(repeating: "•", count: "unusable".count))
    XCTAssertTrue(app.buttons["pair"].isEnabled)
    shot("secure")
  }

  func testOneFinishForAllCharacters() throws {
    open("roster")
    let profile = app.buttons["profile"]
    let chad = app.buttons["agent-chad"]
    let pixel = app.buttons["agent-local-2"]
    let meeseeks = app.buttons["face-24"]
    let camera = app.buttons["face-12"]
    let teal = app.buttons["color-4"]
    let pink = app.buttons["color-7"]
    let flat = app.buttons["material-item-1"]
    let fluffy = app.buttons["material-item-0"]

    guard wait(chad, "chad-roster") else { return }
    chad.tap()
    guard wait(profile, "chad-profile") else { return }
    profile.tap()
    guard wait(meeseeks, "chad-gallery") else { return }
    flat.tap()
    teal.tap()
    XCTAssertTrue(meeseeks.isSelected && teal.isSelected && flat.isSelected)
    try assertBodyVisible(meeseeks, solidTeal: true)
    app.buttons["done"].tap()
    app.buttons["back"].tap()
    guard wait(pixel, "pixel-roster") else { return }
    shot("flat-roster")

    pixel.tap()
    guard wait(profile, "pixel-profile") else { return }
    profile.tap()
    guard wait(camera, "pixel-gallery") else { return }
    XCTAssertTrue(camera.isSelected && pink.isSelected && flat.isSelected)
    shot("flat-pixel")
    fluffy.tap()
    XCTAssertTrue(camera.isSelected && pink.isSelected && fluffy.isSelected)
    app.buttons["done"].tap()
    app.buttons["back"].tap()
    guard wait(chad, "chad-restored") else { return }
    shot("fluffy-roster")

    chad.tap()
    guard wait(profile, "chad-profile-again") else { return }
    profile.tap()
    guard wait(meeseeks, "chad-gallery-again") else { return }
    XCTAssertTrue(meeseeks.isSelected && teal.isSelected && fluffy.isSelected)
    shot("fluffy-chad")
  }

  func testRosterNavigation() {
    open("roster")
    let account = app.buttons["settings"]
    let add = app.buttons["add-agent"]
    let chad = app.buttons["agent-chad"]
    let pixel = app.buttons["agent-local-2"]
    guard wait(pixel, "pixel"), wait(chad, "chad") else { return }
    XCTAssertFalse(app.buttons["search"].exists)
    XCTAssertFalse(app.buttons["recent-0"].exists)
    XCTAssertTrue(account.isHittable)
    XCTAssertLessThan(account.frame.minX, add.frame.minX)
    XCTAssertLessThan(account.frame.maxY, chad.frame.minY)
    XCTAssertEqual(chad.frame.minY, app.buttons["agent-sales"].frame.minY, accuracy: 1)
    shot("bots")
    pixel.press(forDuration: 0.75, thenDragTo: chad)
    guard wait(pixel, "pinned") else { return }
    XCTAssertTrue(pixel.label.contains("Pinned"))
    shot("pinned")
    pixel.press(forDuration: 0.75, thenDragTo: app.buttons["agent-local-3"])
    XCTAssertTrue(pixel.label.contains("Unpinned"))
    shot("unpinned")
    add.tap()
    let name = app.textFields["agent-name"]
    guard wait(name, "agent-name") else { return }
    name.typeText("Willow")
    app.buttons["create-agent"].tap()
    let willow = app.buttons["agent-local-8"]
    guard wait(willow, "created") else { return }
    XCTAssertTrue(willow.label.contains("Willow"))
    shot("created")
    willow.tap()
    guard wait(app.textViews["message"], "willow-draft") else { return }
    XCTAssertTrue(app.textViews["message"].label.contains("Willow"))
  }

  func testRoster() {
    open("roster")
    let tile = app.buttons["agent-chad"]
    let sales = app.buttons["agent-sales"]
    guard wait(tile, "roster") else { return }
    XCTAssertTrue(tile.label.contains("Chad"))
    XCTAssertTrue(sales.label.contains("Sales"))
    shot("roster")
    tile.tap()
    let field = app.textViews["message"]
    guard wait(field, "selected") else { return }
    field.tap()
    field.typeText("Keep this for Chad")
    shot("selected")
    if !sales.exists { app.buttons["back"].tap() }
    guard wait(sales, "sales") else { return }
    sales.tap()
    guard wait(field, "sales-field") else { return }
    XCTAssertTrue(field.label.contains("Sales"))
    XCTAssertFalse((field.value as? String)?.contains("Keep this for Chad") == true)
    field.tap()
    field.typeText("Keep this for Sales")
    shot("sales")
    if !tile.exists { app.buttons["back"].tap() }
    guard wait(tile, "chad") else { return }
    tile.tap()
    guard wait(field, "restored-field") else { return }
    XCTAssertTrue(field.label.contains("Chad"))
    XCTAssertEqual(field.value as? String, "Keep this for Chad")
    shot("restored")
  }

  func testCompletedReply() {
    open("arrival")
    let answer = app.staticTexts.matching(
      NSPredicate(format: "label CONTAINS %@", "who makes sure they get an appointment?"))
    guard wait(answer.firstMatch, "reply") else { return }
    XCTAssertEqual(answer.count, 1)
    XCTAssertFalse(app.buttons["stop-4"].exists)
    shot("finished")
  }
}
