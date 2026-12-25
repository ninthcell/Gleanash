import SwiftUI
import UIKit

/// "Gleanash" in the share sheet of every app: a folder, tags and a note for what is shared, and "Add". The scrapbook itself
/// is never opened here; the app adds the share when it is next in front (mobile-tauri/src/inbox.rs).
final class ShareViewController: UIViewController {
  private var intake: Intake?

  override func viewDidLoad() {
    super.viewDidLoad()
    let names = Names.read()
    if let lang = names?.lang, !lang.isEmpty { Words.lang = lang }
    let items = (extensionContext?.inputItems ?? []).compactMap { $0 as? NSExtensionItem }
    var failure: String?
    if names != nil, let group = Group.dir {
      do { intake = try Intake(items, group: group) } catch { failure = error.localizedDescription }
    }
    if let names, let intake {
      show(ShareView(intake: intake, names: names) { [weak self] in self?.close(added: $0) })
      Task { await intake.take() }
    } else {
      let title = failure == nil ? t("먼저 Gleanash를 열어 스크랩북을 만들거나 연결하세요") : t("저장하지 못했습니다")
      show(MessageView(icon: "photo.on.rectangle.angled", title: title, text: failure ?? t("그다음부터 여기에서 공유한 것이 스크랩북에 들어갑니다")) { [weak self] in self?.close(added: false) })
    }
  }

  /// Swiped away, too.
  override func viewDidDisappear(_ animated: Bool) {
    super.viewDidDisappear(animated)
    intake?.drop()
  }

  private func close(added: Bool) {
    intake?.drop()
    if added {
      extensionContext?.completeRequest(returningItems: nil)
    } else {
      extensionContext?.cancelRequest(withError: CocoaError(.userCancelled))
    }
  }

  private func show(_ content: some View) {
    let host = UIHostingController(rootView: content.tint(Color(uiColor: ShareViewController.ink)))
    addChild(host)
    host.view.frame = view.bounds
    host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
    view.addSubview(host.view)
    host.didMove(toParent: self)
  }

  /// The app's own colour of a main button (web/style.css).
  private static let ink = UIColor { $0.userInterfaceStyle == .dark ? UIColor(white: 0.86, alpha: 1) : UIColor(red: 0.24, green: 0.26, blue: 0.31, alpha: 1) }
}
