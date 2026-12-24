import AVFoundation
import UIKit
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
    try FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true, attributes: Intake.protection)
  }

  /// The app may take a share in as soon as the phone was unlocked once since it started.
  nonisolated private static let protection: [FileAttributeKey: Any] = [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication]

  /// Take every attachment, one after the other.
  func take() async {
    var texts: [String] = []
    for (i, p) in attachments.enumerated() {
      let link = await Intake.link(p)
      if let type = Intake.fileType(p), let url = await Intake.file(p, type, in: tmp.appendingPathComponent("\(i)", isDirectory: true)) {
        files.append(File(id: i, url: url))
      } else if link == nil, let text = await Intake.text(p) {
        texts.append(text)
      } else if link == nil {
        failed += 1
      }
      if let link, !links.contains(link) { links.append(link) }
      done = i + 1
      if gone { return }
    }
    var said = texts.joined(separator: "\n")
    if links.isEmpty, let (link, written) = Intake.firstLink(in: said) {
      links = [link]
      said = said.replacingOccurrences(of: written, with: "")
    }
    for l in links { said = said.replacingOccurrences(of: l.absoluteString, with: "") }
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

  /// The type under which `p` gives a file: a picture, a video, a sound or a PDF; any other type only when it is no text or
  /// address, or comes from a file. An app lists its types from the best to the poorest, but Photos puts a JPEG it makes before
  /// the photo itself when that is a HEIC, a camera's raw file or the like.
  nonisolated private static func fileType(_ p: NSItemProvider) -> String? {
    let types = p.registeredTypeIdentifiers.compactMap { id in UTType(id).map { (id: id, type: $0) } }
    if let media = types.first(where: { t in [.image, .audiovisualContent, .pdf].contains { t.type.conforms(to: $0) } }) {
      guard media.type == .jpeg else { return media.id }
      let itself = types.first { $0.type.conforms(to: .image) && ![.jpeg, .png].contains($0.type) && $0.type.preferredFilenameExtension != nil }
      return (itself ?? media).id
    }
    let file = p.hasItemConformingToTypeIdentifier(UTType.fileURL.identifier)
    if !file, types.contains(where: { $0.type.conforms(to: .url) || $0.type.conforms(to: .text) }) { return nil }
    return types.first { $0.type.conforms(to: .data) && !$0.type.conforms(to: .url) }?.id ?? (file ? UTType.fileURL.identifier : nil)
  }

  /// The file of `p`, put into `dir` under its own name. The system copies it; an app that gives the picture itself, its bytes
  /// or only the place of a file has it written here.
  nonisolated private static func file(_ p: NSItemProvider, _ type: String, in dir: URL) async -> URL? {
    if let video = await video(p, in: dir) { return video }
    if type != UTType.fileURL.identifier {
      let copied: URL? = await withCheckedContinuation { done in
        // (the file is gone when the closure returns)
        _ = p.loadFileRepresentation(forTypeIdentifier: type) { url, _ in done.resume(returning: url.flatMap { place($0, in: dir) }) }
      }
      if let copied { return copied }
    }
    guard let item = try? await p.loadItem(forTypeIdentifier: type) else { return nil }
    let ext = UTType(type)?.preferredFilenameExtension ?? ""
    switch item {
    case let url as URL where url.isFileURL:
      let scoped = url.startAccessingSecurityScopedResource()
      defer { if scoped { url.stopAccessingSecurityScopedResource() } }
      return place(url, in: dir)
    case let data as Data: return write(data, p.suggestedName, ext, in: dir)
    case let image as UIImage: return image.pngData().flatMap { write($0, p.suggestedName, "png", in: dir) }
    default: return nil
    }
  }

  /// A video as it is. Who asks Photos for the file of one in a newer format (HEVC) gets a small copy made for old devices; as an
  /// asset it is read where it lies, for as long as the asset is there.
  nonisolated private static func video(_ p: NSItemProvider, in dir: URL) async -> URL? {
    guard p.canLoadObject(ofClass: AVURLAsset.self) else { return nil }
    return await withCheckedContinuation { done in
      _ = p.loadObject(ofClass: AVURLAsset.self) { asset, _ in done.resume(returning: (asset as? AVURLAsset).flatMap { place($0.url, in: dir) }) }
    }
  }

  /// A copy of `file` in `dir` (on one volume it takes no space and no time). No folders: a package is nothing to keep here.
  nonisolated private static func place(_ file: URL, in dir: URL) -> URL? {
    let fm = FileManager.default
    var folder: ObjCBool = false
    guard fm.fileExists(atPath: file.path, isDirectory: &folder), !folder.boolValue else { return nil }
    let to = dir.appendingPathComponent(file.lastPathComponent)
    do {
      try fm.createDirectory(at: dir, withIntermediateDirectories: true, attributes: protection)
      try fm.copyItem(at: file, to: to)
      try fm.setAttributes(protection, ofItemAtPath: to.path)
      return to
    } catch {
      try? fm.removeItem(at: dir)
      return nil
    }
  }

  nonisolated private static func write(_ data: Data, _ name: String?, _ ext: String, in dir: URL) -> URL? {
    var name = (name ?? "").replacingOccurrences(of: "/", with: "-")
    if name.isEmpty { name = t("공유된 파일") }
    if !ext.isEmpty, (name as NSString).pathExtension.isEmpty { name += "." + ext }
    let to = dir.appendingPathComponent(name)
    do {
      try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true, attributes: protection)
      try data.write(to: to, options: .completeFileProtectionUntilFirstUserAuthentication)
      return to
    } catch {
      try? FileManager.default.removeItem(at: dir)
      return nil
    }
  }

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
