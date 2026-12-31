import UIKit
import WebKit

// What the Rust side (mobile-tauri/src/app.rs) needs of UIKit. Every function here may be called from any thread unless it
// says otherwise; UIKit is only touched on the main one.

// MARK: the life cycle

/// The background time the app holds, by the number Rust knows it under.
@MainActor private var background: [UInt64: UIBackgroundTaskIdentifier] = [:]

/// Tell Rust when the app leaves the screen, comes back and ends, and when something was shared to it. On the main thread, once.
@_cdecl("gl_life_start")
public func lifeStart() {
  MainActor.assumeIsolated {
    let center = NotificationCenter.default
    center.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { _ in
      MainActor.assumeIsolated { enterBackground() }
    }
    center.addObserver(forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main) { _ in gl_foreground() }
    center.addObserver(forName: UIApplication.willTerminateNotification, object: nil, queue: .main) { _ in gl_terminate() }
    // The share extension, a process of its own (ios/Share/Inbox.swift, `Group.tell`).
    let group = Bundle.main.object(forInfoDictionaryKey: "GleanashAppGroup") as? String ?? ""
    CFNotificationCenterAddObserver(
      CFNotificationCenterGetDarwinNotifyCenter(), nil, { _, _, _, _, _ in gl_shared() }, "\(group).inbox" as CFString, nil, .deliverImmediately)
  }
}

/// iOS stops the app when the last background time is given back, or ends it when one runs out: Rust gives it back as soon as
/// the devices have what there is, and at the latest a moment after it is told to hurry.
@MainActor private func enterBackground() {
  var task = UIBackgroundTaskIdentifier.invalid
  task = UIApplication.shared.beginBackgroundTask(withName: "sync") {
    gl_hurry()
    DispatchQueue.main.asyncAfter(deadline: .now() + 3) { backgroundDone(UInt64(task.rawValue)) }
  }
  let id = UInt64(max(0, task.rawValue))
  background[id] = task
  gl_background(id)
}

@_cdecl("gl_background_done")
public func backgroundDone(_ id: UInt64) {
  DispatchQueue.main.async {
    guard let task = background.removeValue(forKey: id), task != .invalid else { return }
    UIApplication.shared.endBackgroundTask(task)
  }
}

// MARK: the webview

/// The page lays out its own scrolling, safe areas included (`viewport-fit=cover`, web/style.css). On the main thread.
@_cdecl("gl_webview")
public func webview(_ pointer: UnsafeMutableRawPointer) {
  MainActor.assumeIsolated {
    let view = Unmanaged<WKWebView>.fromOpaque(pointer).takeUnretainedValue()
    view.scrollView.contentInsetAdjustmentBehavior = .never
    view.scrollView.bounces = false
    // The page's own colours (web/style.css `--bg`) until it has drawn.
    let paper = UIColor { $0.userInterfaceStyle == .dark ? UIColor(red: 0.13, green: 0.13, blue: 0.14, alpha: 1) : UIColor(red: 0.93, green: 0.94, blue: 0.95, alpha: 1) }
    view.isOpaque = false
    view.backgroundColor = paper
    view.scrollView.backgroundColor = paper
    view.window?.backgroundColor = paper
    #if DEBUG
      view.isInspectable = true
    #endif
    newWindowsGoOut(view)
    view.addSubview(Ends())
  }
}

/// An iPhone on its side keeps the same room free at both ends of the screen, though the camera is at one of them. The other
/// end is the page's too: this view, which shows nothing, takes that room off its safe area (`env(safe-area-inset-…)`) while
/// the phone turns. The page itself is told which way it was turned only when it is done.
@MainActor private final class Ends: UIView {
  private var turning: NSKeyValueObservation?

  override func didMoveToWindow() {
    super.didMoveToWindow()
    turning = window?.windowScene?.observe(\.effectiveGeometry) { [weak self] _, _ in MainActor.assumeIsolated { self?.look() } }
    look()
  }

  override func safeAreaInsetsDidChange() {
    super.safeAreaInsetsDidChange()
    look()
  }

  private func look() {
    guard let window, let scene = window.windowScene, let root = window.rootViewController, traitCollection.userInterfaceIdiom == .phone else { return }
    let room = window.safeAreaInsets, way = scene.effectiveGeometry.interfaceOrientation
    var less = UIEdgeInsets.zero
    if room.left == room.right, way.isLandscape { // (named after where the home button would be: across from the camera)
      if way == .landscapeRight { less.right = -room.right } else { less.left = -room.left }
    }
    if root.additionalSafeAreaInsets != less { root.additionalSafeAreaInsets = less }
  }
}

/// A link that asks for a new window (`target="_blank"`, also in a frame) goes to the browser, as on a computer. The webview
/// asks its delegate for the window; wry's has the method on macOS only, and without it nothing happens at all.
@MainActor private func newWindowsGoOut(_ view: WKWebView) {
  guard let delegate = view.uiDelegate else { return }
  let ask = #selector(WKUIDelegate.webView(_:createWebViewWith:for:windowFeatures:))
  let answer: @convention(block) (AnyObject, WKWebView, WKWebViewConfiguration, WKNavigationAction, WKWindowFeatures) -> WKWebView? = { _, _, _, action, _ in
    if let address = action.request.url?.absoluteString { address.withCString { gl_new_window($0) } }
    return nil
  }
  guard !delegate.responds(to: ask), class_addMethod(object_getClass(delegate), ask, imp_implementationWithBlock(answer), "@@:@@@@") else { return }
  // (which methods a delegate has is looked up once, when it is set)
  view.uiDelegate = nil
  view.uiDelegate = delegate
}

// MARK: sheets over the page

/// Answer what Rust asked under `token` (app.rs, `ask`).
func answer(_ token: UInt64, _ value: some Encodable) {
  let json = (try? JSONEncoder().encode(value)).flatMap { String(data: $0, encoding: .utf8) } ?? "null"
  json.withCString { gl_answer(token, $0) }
}

/// The system's share sheet for files (`paths`: a JSON list of paths). Answers whether they went somewhere.
@_cdecl("gl_share")
public func share(_ paths: UnsafePointer<CChar>, _ token: UInt64) {
  let files = ((try? JSONDecoder().decode([String].self, from: Data(String(cString: paths).utf8))) ?? []).map { URL(fileURLWithPath: $0) }
  DispatchQueue.main.async {
    guard !files.isEmpty else { return answer(token, false) }
    let sheet = UIActivityViewController(activityItems: files, applicationActivities: nil), mine = Sharing(token, sheet)
    sheet.completionWithItemsHandler = { _, completed, _, _ in if completed { mine.end(true) } else { mine.untilClosed() } }
    show(sheet) { mine.end(false) }
  }
}

/// A share sheet on the screen. It may tell of an end more than once: who leaves the mail they began is back in the sheet, and
/// the files are still wanted there. So one that brought nothing ends when the sheet is gone.
@MainActor private final class Sharing {
  private let token: UInt64
  private weak var sheet: UIViewController?
  private var ended = false

  init(_ token: UInt64, _ sheet: UIViewController) { (self.token, self.sheet) = (token, sheet) }

  func end(_ went: Bool) {
    guard !ended else { return }
    ended = true
    answer(token, went)
  }

  func untilClosed() {
    guard !ended else { return }
    guard sheet?.presentingViewController != nil else { return end(false) }
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.3) { self.untilClosed() }
  }
}

/// Show `sheet` over the page. One at a time: another one on the screen would take this one with it when it goes, so it is
/// waited for (`tries`). `nowhere`: it could not be shown.
@MainActor func show(_ sheet: UIViewController, tries: Int = 20, nowhere: @escaping () -> Void) {
  let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
  guard let top = (windows.first(where: \.isKeyWindow) ?? windows.first)?.rootViewController, tries > 0 else { return nowhere() }
  if top.presentedViewController != nil {
    return DispatchQueue.main.asyncAfter(deadline: .now() + 0.25) { show(sheet, tries: tries - 1, nowhere: nowhere) }
  }
  // iPad: a popover needs a place to come from, also when the window changes its size under it.
  if let pop = sheet.popoverPresentationController {
    pop.sourceView = bottom(of: top.view)
    pop.permittedArrowDirections = .down
  }
  top.present(sheet, animated: true)
}

/// A point at the middle of the lower edge of `view`, wherever that is.
@MainActor private func bottom(of view: UIView) -> UIView {
  let tag = 0x676c
  if let there = view.viewWithTag(tag) { return there }
  let point = UIView(frame: CGRect(x: view.bounds.midX, y: view.bounds.maxY - 40, width: 1, height: 1))
  point.tag = tag
  point.isUserInteractionEnabled = false
  point.autoresizingMask = [.flexibleLeftMargin, .flexibleRightMargin, .flexibleTopMargin]
  view.addSubview(point)
  return point
}
