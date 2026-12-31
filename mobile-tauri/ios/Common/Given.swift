import AVFoundation
import UIKit
import UniformTypeIdentifiers

/// A file that another app gives, in the share sheet or the photo picker, as it is there: the photo itself, not a copy made for
/// old devices. Files only ever go from disk to disk: the share extension has little memory. (In the app and in the extension.)
enum Given {
  /// The app may read what is written here as soon as the phone was unlocked once since it started.
  static let protection: [FileAttributeKey: Any] = [.protectionKey: FileProtectionType.completeUntilFirstUserAuthentication]

  /// The type under which `p` gives a file: a picture, a video, a sound or a PDF; any other type only when it is no text or
  /// address, or comes from a file. An app lists its types from the best to the poorest, but Photos puts a JPEG it makes before
  /// the photo itself when that is a HEIC, a camera's raw file or the like.
  static func type(_ p: NSItemProvider) -> String? {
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

  /// The file of `p`, put into `dir` under its own name, or as `nameless`. The system copies it; an app that gives the picture
  /// itself, its bytes or only the place of a file has it written here.
  static func file(_ p: NSItemProvider, _ type: String, in dir: URL, nameless: String) async -> URL? {
    if let video = await video(p, in: dir) { return video }
    if type != UTType.fileURL.identifier {
      let copied: URL? = await withCheckedContinuation { done in
        // (the file is gone when the closure returns)
        _ = p.loadFileRepresentation(forTypeIdentifier: type) { url, _ in done.resume(returning: url.flatMap { place($0, in: dir) }) }
      }
      if let copied { return copied }
    }
    guard let item = try? await p.loadItem(forTypeIdentifier: type) else { return nil }
    let name = p.suggestedName.flatMap { $0.isEmpty ? nil : $0 } ?? nameless, ext = UTType(type)?.preferredFilenameExtension ?? ""
    switch item {
    case let url as URL where url.isFileURL:
      let scoped = url.startAccessingSecurityScopedResource()
      defer { if scoped { url.stopAccessingSecurityScopedResource() } }
      return place(url, in: dir)
    case let data as Data: return write(data, name, ext, in: dir)
    case let image as UIImage: return image.pngData().flatMap { write($0, name, "png", in: dir) }
    default: return nil
    }
  }

  /// A video as it is. Who asks Photos for the file of one in a newer format (HEVC) gets a small copy made for old devices; as an
  /// asset it is read where it lies, for as long as the asset is there.
  private static func video(_ p: NSItemProvider, in dir: URL) async -> URL? {
    guard p.canLoadObject(ofClass: AVURLAsset.self) else { return nil }
    let name = p.suggestedName ?? ""
    return await withCheckedContinuation { done in
      _ = p.loadObject(ofClass: AVURLAsset.self) { asset, _ in
        done.resume(returning: (asset as? AVURLAsset).flatMap { asset in
          // One that was edited lies under a name that all of them have.
          let edited = asset.url.deletingPathExtension().lastPathComponent == "FullSizeRender"
          return place(asset.url, in: dir, as: edited && !name.isEmpty ? (name as NSString).deletingPathExtension + "." + asset.url.pathExtension : nil)
        })
      }
    }
  }

  /// A copy of `file` in `dir` (on one volume it takes no space and no time), as `name` or under its own. No folders: a package
  /// is nothing to keep here.
  private static func place(_ file: URL, in dir: URL, as name: String? = nil) -> URL? {
    let fm = FileManager.default
    var folder: ObjCBool = false
    guard fm.fileExists(atPath: file.path, isDirectory: &folder), !folder.boolValue else { return nil }
    let to = dir.appendingPathComponent(name?.replacingOccurrences(of: "/", with: "-") ?? file.lastPathComponent)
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

  private static func write(_ data: Data, _ given: String, _ ext: String, in dir: URL) -> URL? {
    var name = given.replacingOccurrences(of: "/", with: "-")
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
}