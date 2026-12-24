import UIKit

// Signing check only: replaced by the real extension.
final class ShareViewController: UIViewController {
  override func viewDidLoad() {
    super.viewDidLoad()
    view.backgroundColor = .systemBackground
    let group = Bundle.main.object(forInfoDictionaryKey: "GleanashAppGroup") as? String ?? "?"
    if let url = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group) {
      let dir = url.appendingPathComponent("inbox")
      try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
      try? "shared".write(to: dir.appendingPathComponent(UUID().uuidString), atomically: true, encoding: .utf8)
    }
    extensionContext?.completeRequest(returningItems: nil)
  }
}
