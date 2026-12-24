import XCTest

/// Sharing to Gleanash as a person does it, in the simulator: another app's share sheet, "Gleanash", a folder, a tag, a note,
/// "Add"; then the app is opened and has it. mobile-tauri/tools/e2e-ios.mjs prepares the simulator and runs this.
final class ShareTests: XCTestCase {
  private let app = XCUIApplication()
  private let password = "passw0rd!"
  /// A tag no earlier test made.
  private let tag = "t\(Int.random(in: 100_000...999_999))"

  override func setUpWithError() throws {
    continueAfterFailure = false
    app.launchEnvironment["GLEANASH_TEST_PORT"] = String(Channel.port)
    app.launch()
    try Channel.wait()
    if try Channel.call(["cmd": "status"])["exists"] as? Bool != true {
      _ = try Channel.call(["cmd": "create", "name": "시험", "password": password])
      try Channel.js("location.reload()")
      try Channel.wait()
    }
    // The page takes the shares in once it shows the scrapbook.
    try until("the scrapbook is on screen") { try Channel.js("typeof APPUI !== 'undefined' && APPUI.entered") as? Bool == true }
  }

  /// Files from the Photos app, into a folder, with a tag that is new, and a note.
  func testPicturesFromPhotos() throws {
    let folder = try folderNamed("여행")
    let before = try count()
    let photos = XCUIApplication(bundleIdentifier: "com.apple.mobileslideshow")
    photos.launch()
    openNewestPhoto(photos)
    share(in: photos)

    tap(photos.buttons["folder"].firstMatch, "the folder's row")
    XCTAssert(photos.buttons["여행"].firstMatch.waitForExistence(timeout: 10))
    shot("folders")
    tap(photos.buttons["여행"].firstMatch, "the folder")
    newTag(in: photos)
    let note = photos.descendants(matching: .any).matching(identifier: "note").firstMatch
    tap(note, "the note")
    note.typeText("from Photos")
    shot("form")
    tap(photos.buttons["add"].firstMatch, "add")
    XCTAssert(photos.descendants(matching: .any)["message"].firstMatch.waitForExistence(timeout: 10), "it says that it was added")
    shot("added")

    app.activate()
    try until("the picture is in the scrapbook") { try self.count() == before + 1 }
    let it = try newest()
    XCTAssertEqual(it["folders"] as? [String], [folder])
    XCTAssertEqual(it["tags"] as? [String], [tag])
    XCTAssertEqual(it["annotation"] as? String, "from Photos")
    XCTAssertGreaterThan(it["size"] as? Int ?? 0, 0)
    XCTAssertEqual(try waiting(), 0, "nothing stays in the inbox")
  }

  /// A page from Safari: its address, and the picture the app finds there.
  func testAddressFromSafari() throws {
    let before = try count()
    let page = ProcessInfo.processInfo.environment["GLEANASH_TEST_PAGE"] ?? "http://127.0.0.1:21487/page.html"
    let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
    safari.launch()
    safari.open(try XCTUnwrap(URL(string: page)))
    XCTAssert(safari.webViews.staticTexts["A page to share"].firstMatch.waitForExistence(timeout: 30), "the page is open")
    let menu = safari.buttons["MoreMenuButton"].firstMatch // (where a narrow Safari keeps its share button)
    if menu.exists { menu.tap() }
    share(in: safari)
    shot("address")
    tap(safari.buttons["add"].firstMatch, "add")
    app.activate()
    try until("the address is in the scrapbook") { try self.count() == before + 1 }
    let it = try newest()
    XCTAssertEqual(it["url"] as? String, page)
    XCTAssertEqual(try waiting(), 0)
  }

  /// From this app itself, which stays in front and hears of it at once; cancelled, nothing comes and nothing is left.
  func testFromItselfAndCancelled() throws {
    try Channel.js(Self.makePicture)
    try until("a picture is made") { try Channel.js("window.__made") as? Int == 1 }
    let id = try XCTUnwrap(try newest()["id"] as? String)
    let before = try count()
    try Channel.js("DS.shareOut(['\(id)']); 1")
    pick(in: app)
    newTag(in: app)
    tap(app.buttons["add"].firstMatch, "add")
    // The same picture: the entry it is gets the tag, with the app never leaving the screen.
    try until("the tag is there") { (try Channel.call(["cmd": "item", "id": id])["tags"] as? [String])?.contains(self.tag) == true }
    XCTAssertEqual(try count(), before)

    // The next one waits until the sheet on the screen is gone.
    try Channel.js("DS.shareOut(['\(id)']); 1")
    pick(in: app)
    XCTAssertEqual(try waiting(halfWritten: true), 1)
    tap(app.buttons["cancel"].firstMatch, "cancel")
    try until("the share is gone") { try self.waiting(halfWritten: true) == 0 }
    XCTAssertEqual(try count(), before)
  }

  /// Without a scrapbook there is nothing to add to: the extension says what to do first.
  func testZWithoutAScrapbook() throws {
    _ = try Channel.call(["cmd": "forget"])
    try until("the extension's list is gone") { try self.names() == nil }
    let photos = XCUIApplication(bundleIdentifier: "com.apple.mobileslideshow")
    photos.launch()
    openNewestPhoto(photos)
    tap(photos.buttons.matching(Self.shareButton).firstMatch, "share")
    tapGleanash(in: photos)
    let close = photos.buttons["close"].firstMatch
    XCTAssert(close.waitForExistence(timeout: 15), "it says so")
    shot("no-scrapbook")
    close.tap()
    XCTAssertEqual(try waiting(halfWritten: true), 0)
  }

  // MARK: the other apps

  private static let shareButton = NSPredicate(format: "identifier CONTAINS[c] 'share' OR label IN {'공유', 'Share'}")

  private func openNewestPhoto(_ photos: XCUIApplication) {
    for _ in 0..<12 {
      // It comes back to where it was: one photo, with its bars.
      if photos.buttons.matching(Self.shareButton).firstMatch.exists { return }
      // What it shows the first time it is opened.
      let next = photos.buttons.matching(NSPredicate(format: "label IN {'계속', '나중에', 'Continue', 'Not Now'}")).firstMatch
      if next.exists { next.tap() }
      Thread.sleep(forTimeInterval: 0.5)
      if !next.exists && photos.images.count > 0 { break }
    }
    if photos.buttons.matching(Self.shareButton).firstMatch.exists { return }
    let grid = photos.images.matching(NSPredicate(format: "identifier CONTAINS 'PXGGridLayout' OR label CONTAINS '사진' OR label CONTAINS 'Photo'"))
    XCTAssert(grid.firstMatch.waitForExistence(timeout: 20), photos.debugDescription)
    grid.element(boundBy: grid.count - 1).tap()
  }

  /// The share sheet of `other`, and Gleanash in it.
  private func share(in other: XCUIApplication) {
    tap(other.buttons.matching(Self.shareButton).firstMatch, "share")
    pick(in: other)
  }

  private func pick(in other: XCUIApplication) {
    tapGleanash(in: other)
    XCTAssert(other.buttons["add"].firstMatch.waitForExistence(timeout: 20), other.debugDescription)
  }

  /// A tag that is in no list yet: typed, made, and back to the form.
  private func newTag(in other: XCUIApplication) {
    tap(other.buttons["tags"].firstMatch, "the tags' row")
    let search = other.searchFields.firstMatch
    tap(search, "the tags' search")
    search.typeText(tag)
    tap(other.buttons["new-tag"].firstMatch, "the new tag")
    XCTAssert(other.buttons[tag].firstMatch.waitForExistence(timeout: 10))
    shot("tags")
    // (named after the form's title: the app behind the sheet may have a "back" of its own)
    let name = (try? Channel.call(["cmd": "status"])["name"] as? String) ?? ""
    let back = other.buttons.matching(NSPredicate(format: "identifier == 'BackButton' AND label == %@", name)).firstMatch
    XCTAssert(back.waitForExistence(timeout: 10), "back is not there")
    back.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
    XCTAssert(other.buttons["add"].firstMatch.waitForExistence(timeout: 10), "the form again")
  }

  private func tapGleanash(in other: XCUIApplication) {
    let row = other.cells.matching(NSPredicate(format: "label == 'Gleanash'")).firstMatch
    XCTAssert(row.waitForExistence(timeout: 20), "Gleanash is not in the share sheet")
    // The sheet fills its rows once more a moment after it is there.
    Thread.sleep(forTimeInterval: 1)
    XCTAssert(row.waitForExistence(timeout: 20), "Gleanash went from the share sheet")
    row.tap()
  }

  private func tap(_ e: XCUIElement, _ what: String, line: UInt = #line) {
    XCTAssert(e.waitForExistence(timeout: 20), "\(what) is not there", line: line)
    e.tap()
  }

  private func shot(_ name: String) {
    let a = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
    a.name = name
    a.lifetime = .keepAlways
    add(a)
  }

  // MARK: the app, through its test channel

  private static let makePicture = """
    const c = document.createElement("canvas"); c.width = 300; c.height = 200;
    const g = c.getContext("2d"); g.fillStyle = `hsl(${Date.now() % 360} 70% 50%)`; g.fillRect(0, 0, 300, 200); g.fillText(String(Date.now()), 20, 40);
    c.toBlob((b) => DS.addFile(new File([b], "own.png", { type: "image/png" })).then(() => (window.__made = 1))); 1
    """

  private func until(_ what: String, _ timeout: TimeInterval = 40, _ done: () throws -> Bool) throws {
    let end = Date().addingTimeInterval(timeout)
    while Date() < end {
      if try done() { return }
      Thread.sleep(forTimeInterval: 0.3)
    }
    XCTFail("timed out: \(what)")
  }

  private func count() throws -> Int { try Channel.call(["cmd": "counts"])["all"] as? Int ?? -1 }

  private func newest() throws -> [String: Any] {
    let list = try Channel.call(["cmd": "list", "query": ["view": "all", "sort": "Added"], "offset": 0, "limit": 500])["items"] as? [[String: Any]] ?? []
    let id = list.max { ($0["added"] as? Double ?? 0) < ($1["added"] as? Double ?? 0) }?["id"] as? String ?? ""
    return try Channel.call(["cmd": "item", "id": id])
  }

  private func folderNamed(_ name: String) throws -> String {
    let all = try Channel.ask(["call": ["v": 1, "id": 1, "cmd": "folders"]])["result"] as? [[String: Any]] ?? []
    if let f = all.first(where: { $0["name"] as? String == name }) { return f["id"] as? String ?? "" }
    let id = try Channel.ask(["call": ["v": 1, "id": 1, "cmd": "folder", "name": name]])["result"] as? String ?? ""
    try until("the extension knows the folder") { try self.names()?.contains(id) == true }
    return id
  }

  /// `names.json`, as the extension finds it.
  private func names() throws -> String? { try Channel.ask(["names": true])["names"] as? String }
  /// The shares in the inbox.
  private func waiting(halfWritten: Bool = false) throws -> Int { try Channel.ask(["names": true])[halfWritten ? "folders" : "waiting"] as? Int ?? -1 }
}

/// The app's test channel (mobile-tauri/src/app.rs, `test_channel`): the simulator's 127.0.0.1 is the Mac's.
private enum Channel {
  static let port = UInt16(ProcessInfo.processInfo.environment["GLEANASH_TEST_PORT"] ?? "") ?? 21486

  struct Failure: Error { let text: String }

  static func ask(_ v: [String: Any]) throws -> [String: Any] {
    let s = socket(AF_INET, SOCK_STREAM, 0)
    defer { close(s) }
    var to = sockaddr_in()
    to.sin_family = sa_family_t(AF_INET)
    to.sin_port = port.bigEndian
    to.sin_addr.s_addr = inet_addr("127.0.0.1")
    let ok = withUnsafePointer(to: &to) { $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { connect(s, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) } }
    guard ok == 0 else { throw Failure(text: "no test channel on \(port)") }
    var line = try JSONSerialization.data(withJSONObject: v)
    line.append(10)
    _ = line.withUnsafeBytes { send(s, $0.baseAddress, line.count, 0) }
    var got = Data(), buf = [UInt8](repeating: 0, count: 65536)
    while got.last != 10 {
      let n = recv(s, &buf, buf.count, 0)
      guard n > 0 else { break }
      got.append(contentsOf: buf[0..<n])
    }
    return try JSONSerialization.jsonObject(with: got) as? [String: Any] ?? [:]
  }

  /// A command of the dispatcher; its result.
  static func call(_ v: [String: Any]) throws -> [String: Any] {
    let a = try ask(["call": v.merging(["v": 1, "id": 1]) { x, _ in x }])
    guard a["ok"] as? Bool == true else { throw Failure(text: "\(v["cmd"] ?? ""): \(a)") }
    return a["result"] as? [String: Any] ?? [:]
  }

  @discardableResult static func js(_ code: String) throws -> Any? { try ask(["js": code])["value"] }

  /// Until the app is up and its page has loaded.
  static func wait() throws {
    for _ in 0..<150 {
      Thread.sleep(forTimeInterval: 0.2)
      if let r = try? js("document.readyState"), r as? String == "complete" { return }
    }
    throw Failure(text: "the app does not answer")
  }
}
