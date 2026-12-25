import XCTest

/// What takes a finger, in the simulator. Sharing to Gleanash: another app's share sheet, "Gleanash", a folder, a tag, a note,
/// "Add"; then the app is opened and has it. And a link that leaves the app, the swipe from the screen's edge, the device on its
/// side, and a window that iOS took away. mobile-tauri/tools/e2e-ios.mjs prepares the simulator and runs this.
final class AppTests: XCTestCase {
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

  /// A photo of the Photos app, into a folder, with a tag that is new, and a note. It comes as it is: a HEIC, not the JPEG that
  /// Photos offers first.
  func testPhotoFromPhotos() throws {
    let folder = try folderNamed("여행")
    let photos = openInPhotos(Self.heic)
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
    // (found by its tag: a photo that was in the scrapbook already stays one entry)
    try until("the photo is in the scrapbook") { try self.tagged() != nil }
    let it = try XCTUnwrap(try tagged())
    XCTAssert((it["folders"] as? [String] ?? []).contains(folder))
    XCTAssertEqual(it["annotation"] as? String, "from Photos")
    XCTAssertEqual(it["ext"] as? String, "heic")
    XCTAssertGreaterThan(it["size"] as? Int ?? 0, 0)
    XCTAssertEqual(try waiting(), 0, "nothing stays in the inbox")
  }

  /// A video of the Photos app comes as it is too, not as the small copy that Photos makes of a HEVC.
  func testVideoFromPhotos() throws {
    let size = try videoSize()
    let photos = openInPhotos(Self.video)
    share(in: photos)
    newTag(in: photos)
    tap(photos.buttons["add"].firstMatch, "add")
    app.activate()
    try until("the video is in the scrapbook") { try self.tagged() != nil }
    let it = try XCTUnwrap(try tagged())
    XCTAssertEqual(it["ext"] as? String, "mov")
    XCTAssertEqual(it["size"] as? Int, size)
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

  /// "Choose photos and videos" in the app: a photo and a video of the library, both as they are. First it is closed again.
  func testPickedPhotos() throws {
    let size = try videoSize()
    tap(app.webViews.descendants(matching: .any).matching(NSPredicate(format: "label IN {'추가', 'Add'}")).firstMatch, "the add button")
    let choose = app.webViews.buttons.matching(NSPredicate(format: "label IN {'사진·동영상 선택…', 'Choose photos and videos…'}")).firstMatch
    tap(choose, "photos and videos")
    let photo = app.images.matching(Self.heic).firstMatch
    XCTAssert(photo.waitForExistence(timeout: 20), "the picker is there")
    tap(app.navigationBars.buttons.matching(NSPredicate(format: "label IN {'취소', '닫기', 'Cancel', 'Close'}")).firstMatch, "cancel")
    XCTAssert(photo.waitForNonExistence(timeout: 10))

    tap(app.webViews.descendants(matching: .any).matching(NSPredicate(format: "label IN {'추가', 'Add'}")).firstMatch, "the add button")
    tap(choose, "photos and videos")
    tap(photo, "the photo")
    tap(app.images.matching(Self.video).firstMatch, "the video")
    shot("picker")
    tap(app.navigationBars.buttons.matching(NSPredicate(format: "label IN {'완료', '추가', 'Done', 'Add'}")).firstMatch, "done")
    var ids: [String] = []
    try until("the app says what it saved") {
      let shown = try Channel.js("JSON.stringify([...document.querySelectorAll('.shared-thumbs [data-t]')].map((e) => e.dataset.t))") as? String ?? "[]"
      ids = (try JSONSerialization.jsonObject(with: Data(shown.utf8)) as? [String]) ?? []
      return ids.count == 2
    }
    XCTAssert(photo.waitForNonExistence(timeout: 10))
    shot("picked")
    let items = try ids.map { try Channel.call(["cmd": "item", "id": $0]) }
    XCTAssertEqual(items.map { $0["ext"] as? String }, ["heic", "mov"], "in the order they were picked")
    XCTAssertEqual(items[1]["size"] as? Int, size)
  }

  /// A link in the app opens in the browser; the page stays where it is.
  func testALinkOpensInTheBrowser() throws {
    let safari = XCUIApplication(bundleIdentifier: "com.apple.mobilesafari")
    safari.terminate()
    try Channel.js("closeAll(); document.querySelector('#b-more').click(); 1")
    let link = app.webViews.links.matching(NSPredicate(format: "label IN {'개인정보처리방침', 'Privacy policy'}")).firstMatch
    tap(link, "the link to the privacy policy")
    XCTAssert(safari.wait(for: .runningForeground, timeout: 20), "the browser is in front")
    app.activate()
    XCTAssertEqual(try Channel.js("location.href") as? String, "tauri://localhost/")
  }

  /// The app has no "back" that a swipe from the screen's left edge could mean, as a browser has: it opens the sidebar.
  func testTheLeftEdgeOpensTheSidebar() throws {
    let edge = app.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0.6)).withOffset(CGVector(dx: 3, dy: 0))
    edge.press(forDuration: 0.02, thenDragTo: edge.withOffset(CGVector(dx: 230, dy: 0)), withVelocity: 900, thenHoldForDuration: 0)
    try until("the sidebar is open", 10) { try Channel.js("!!document.querySelector('#drawer.open')") as? Bool == true }
    XCTAssertEqual(try Channel.js("location.href") as? String, "tauri://localhost/")
    try Channel.js("closeAll(); 1")
  }

  /// On an iPhone's side only the camera's end is left free, whichever it is; the page has all the rest. An iPad has nothing to
  /// leave free.
  func testOnItsSide() throws {
    defer { XCUIDevice.shared.orientation = .portrait }
    let phone = min(app.frame.width, app.frame.height) < 600
    for (turned, camera) in [(UIDeviceOrientation.landscapeLeft, "left"), (.landscapeRight, "right")] {
      XCUIDevice.shared.orientation = turned
      let free = """
        (() => {
          const e = document.body.appendChild(document.createElement("i"));
          e.style.cssText = "position:fixed;padding:0 env(safe-area-inset-right) 0 env(safe-area-inset-left)";
          const c = getComputedStyle(e), l = parseFloat(c.paddingLeft), r = parseFloat(c.paddingRight);
          e.remove();
          return innerWidth <= innerHeight ? "upright" : l && r ? "both" : l > 40 ? "left" : r > 40 ? "right" : "none";
        })()
        """
      try until("turned, the end to leave free: \(camera)", 15) { try Channel.js(free) as? String == (phone ? camera : "none") }
      XCTAssertEqual(try Channel.js("innerWidth") as? Double, app.frame.width, "the page has the whole screen")
      shot("on its side, \(camera)")
    }
  }

  /// iOS may take the window of an app in the background away, to have its memory, and let the app live. Wanted again, the app
  /// makes a new one. (Nobody can ask the system for it: the app's test channel makes the same calls.)
  func testAWindowTakenAwayComesBack() throws {
    try Channel.js("window.old = true")
    _ = try Channel.ask(["window": "away"])
    try until("the app goes on without a window", 10) { try Channel.ask(["js": "1"])["error"] as? String == "no window" }
    _ = try Channel.ask(["window": "back"])
    try until("a new page with the scrapbook", 20) { try Channel.js("typeof APPUI !== 'undefined' && APPUI.entered && !window.old") as? Bool == true }
    shot("a new window")
  }

  /// Without a scrapbook there is nothing to add to: the extension says what to do first.
  func testZWithoutAScrapbook() throws {
    _ = try Channel.call(["cmd": "forget"])
    try until("the extension's list is gone") { try self.names() == nil }
    let photos = openInPhotos(Self.heic)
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

  /// In the grid of the Photos app and of the picker: the one HEIC among a simulator's photos, and a video (e2e-ios.mjs).
  private static let heic = NSPredicate(format: "identifier CONTAINS 'PXGGridLayout' AND label CONTAINS '2018'")
  private static let video = NSPredicate(format: "identifier CONTAINS 'PXGGridLayout' AND (label BEGINSWITH '비디오' OR label BEGINSWITH 'Video')")

  /// The bytes of the video that was put into the library.
  private func videoSize() throws -> Int {
    guard let size = Int(ProcessInfo.processInfo.environment["GLEANASH_TEST_VIDEO"] ?? "") else { throw XCTSkip("no video was put into the photo library") }
    return size
  }

  /// The Photos app with one of its photos or videos open.
  private func openInPhotos(_ which: NSPredicate) -> XCUIApplication {
    let photos = XCUIApplication(bundleIdentifier: "com.apple.mobileslideshow")
    photos.launch()
    let one = photos.images.matching(which).firstMatch, share = photos.buttons.matching(Self.shareButton).firstMatch
    let next = photos.buttons.matching(NSPredicate(format: "label IN {'계속', '나중에', 'Continue', 'Not Now'}")).firstMatch
    let back = photos.buttons["BackButton"].firstMatch
    var opened = false
    for _ in 0..<30 {
      Thread.sleep(forTimeInterval: 0.8)
      if next.exists {
        // What it says over its photos when it is opened first.
        next.tap()
        opened = false
      } else if opened, share.exists {
        return photos
      } else if !opened, one.exists {
        one.tap()
        opened = true
      } else {
        // It came back to the one it showed last; a tap brings bars that are hidden.
        (!opened && back.exists ? back : photos).coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).tap()
      }
    }
    XCTFail(photos.debugDescription)
    return photos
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

  private func list() throws -> [[String: Any]] {
    try Channel.call(["cmd": "list", "query": ["view": "all", "sort": "Added"], "offset": 0, "limit": 500])["items"] as? [[String: Any]] ?? []
  }

  private func newest() throws -> [String: Any] {
    let id = try list().max { ($0["added"] as? Double ?? 0) < ($1["added"] as? Double ?? 0) }?["id"] as? String ?? ""
    return try Channel.call(["cmd": "item", "id": id])
  }

  /// The entry with this test's tag.
  private func tagged() throws -> [String: Any]? {
    for x in try list() {
      let it = try Channel.call(["cmd": "item", "id": x["id"] as? String ?? ""])
      if (it["tags"] as? [String] ?? []).contains(tag) { return it }
    }
    return nil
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
