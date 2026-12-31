import Combine
import Foundation
import UniformTypeIdentifiers

/// One share on its way into the inbox. Its files are copied while the person still picks a folder; `finish` writes down what
/// they are and moves the whole to where the app looks. Files only ever go from disk to disk: an extension has little memory.
@MainActor
final class Intake: ObservableObject {
  struct File: Identifiable {
    let id: Int
    let url: URL
  }

  @Published private(set) var files: [File] = []
  @Published private(set) var links: [URL] = []
  /// What was written with it, without the address.
  @Published private(set) var note = ""
  /// Attachments looked at, of `count`.
  @Published private(set) var done = 0
  /// Attachments that did not come.
  @Published private(set) var failed = 0
  /// Every attachment was looked at.
  @Published private(set) var ready = false
  let count: Int

  var things: Int { files.isEmpty ? links.count : files.count }

  private let attachments: [NSItemProvider]
  private let inbox: URL
  private let tmp: URL
  private var gone = false

  init(_ items: [NSExtensionItem], group: URL) throws {
    attachments = items.flatMap { $0.attachments ?? [] }
    count = attachments.count
    inbox = group.appendingPathComponent("inbox", isDirectory: true)
    tmp = inbox.appendingPathComponent(".tmp-\(UUID().uuidString)", isDirectory: true)
    try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true, attributes: Given.protection)
  }

  /// Take every attachment, one after the other.
  func take() async {
    var texts: [String] = []
    for (i, p) in attachments.enumerated() {
      let link = await Intake.link(p)
      if let type = Given.type(p), let url = await Given.file(p, type, in: tmp.appendingPathComponent("\(i)", isDirectory: true), nameless: t("공유된 파일")) {
        files.append(File(id: i, url: url))
      } else if link == nil, let text = await Intake.text(p) {
        texts.append(text)
      } else if link == nil {
        failed += 1
      }
      if let link, !links.contains(link) { links.append(link) }
      done = i + 1
      if gone {
        // (this one came after `drop`, and made the folder again)
        try? FileManager.default.removeItem(at: tmp)
        return
      }
    }
    var said = texts.joined(separator: "\n")
    if links.isEmpty, let (link, written) = Intake.firstLink(in: said) {
      links = [link]
      said = said.replacingOccurrences(of: written, with: "")
    }
    // One address says where files are from; more of them stay in the note.
    let from = files.isEmpty ? links : Array(links.prefix(1))
    for l in from { said = said.replacingOccurrences(of: l.absoluteString, with: "") }
    for l in links.dropFirst(from.count) where !said.contains(l.absoluteString) { said += "\n" + l.absoluteString }
    note = said.trimmingCharacters(in: .whitespacesAndNewlines)
    ready = true
  }

  /// Hand the share to the app. Everything before the last step is invisible to it.
  func finish(folder: String?, tags: [String], note: String) throws {
    let items: [[String: String]] =
      files.isEmpty
      ? links.map { ["url": $0.absoluteString] }
      : files.map { f in
        // An address that came with files is where they are from.
        var item = ["file": "\(f.id)/\(f.url.lastPathComponent)"]
        if let from = links.first { item["url"] = from.absoluteString }
        return item
      }
    let share: [String: Any] = [
      "v": 1, "at": Int(Date().timeIntervalSince1970 * 1000), "folder": folder ?? NSNull(), "tags": tags, "note": note, "items": items,
    ]
    try JSONSerialization.data(withJSONObject: share).write(to: tmp.appendingPathComponent("share.json"), options: .completeFileProtectionUntilFirstUserAuthentication)
    try FileManager.default.moveItem(at: tmp, to: inbox.appendingPathComponent(UUID().uuidString, isDirectory: true))
    gone = true
    Group.tell()
  }

  /// The person changed their mind: nothing stays.
  func drop() {
    guard !gone else { return }
    gone = true
    try? FileManager.default.removeItem(at: tmp)
  }

  // MARK: one attachment

  /// The web address `p` gives.
  nonisolated private static func link(_ p: NSItemProvider) async -> URL? {
    guard p.registeredTypeIdentifiers.contains(where: { UTType($0).map { $0.conforms(to: .url) && !$0.conforms(to: .fileURL) } ?? false }) else { return nil }
    let url: URL? = await withCheckedContinuation { done in
      _ = p.loadObject(ofClass: URL.self) { url, _ in done.resume(returning: url) }
    }
    return url.flatMap { isWeb($0) ? $0 : nil }
  }

  nonisolated private static func text(_ p: NSItemProvider) async -> String? {
    guard p.canLoadObject(ofClass: String.self) else { return nil }
    return await withCheckedContinuation { done in
      _ = p.loadObject(ofClass: String.self) { text, _ in done.resume(returning: text) }
    }
  }

  nonisolated private static func isWeb(_ u: URL) -> Bool { ["http", "https"].contains(u.scheme?.lowercased() ?? "") && u.host != nil }

  /// The first address written out in `text`, and how it is written there.
  nonisolated private static func firstLink(in text: String) -> (URL, String)? {
    guard let detector = try? NSDataDetector(types: NSTextCheckingResult.CheckingType.link.rawValue) else { return nil }
    for m in detector.matches(in: text, range: NSRange(text.startIndex..., in: text)) {
      guard let url = m.url, isWeb(url), let r = Range(m.range, in: text) else { continue }
      let written = String(text[r])
      if written.lowercased().hasPrefix("http") { return (url, written) }
    }
    return nil
  }
}
