import Foundation

// The folder this extension and the app have in common, and what the app tells the extension there. The formats, and what the
// app does with a share, are in mobile-tauri/src/inbox.rs.

/// `share/` in the App Group's container (mobile-tauri/src/app.rs, `group_dir`).
enum Group {
  static let id = Bundle.main.object(forInfoDictionaryKey: "GleanashAppGroup") as? String ?? ""

  /// Nil when the app was signed without the App Group.
  static let dir: URL? = {
    guard var dir = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: id)?.appendingPathComponent("share", isDirectory: true) else { return nil }
    try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    // What is shared lies here as it is until the app has sealed it: not for the phone's backup.
    var keep = URLResourceValues()
    keep.isExcludedFromBackup = true
    try? dir.setResourceValues(keep)
    return dir
  }()

  /// Tell the app, should it run: another app beside it (iPad), or its own share sheet.
  static func tell() {
    CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(), CFNotificationName("\(id).inbox" as CFString), nil, nil, true)
  }
}

/// `names.json`: the scrapbook's name, the folders a share can go into (no locked ones) and the most used tags.
struct Names: Decodable {
  struct Folder: Decodable {
    let id: String
    let name: String
    let parent: String?
  }

  /// The language picked in the app; empty: the phone's.
  let lang: String?
  let name: String
  let folders: [Folder]
  let tags: [String]

  /// Nil when there is no scrapbook on this device.
  static func read() -> Names? {
    guard let file = Group.dir?.appendingPathComponent("names.json"), let data = try? Data(contentsOf: file) else { return nil }
    return try? JSONDecoder().decode(Names.self, from: data)
  }

  /// The folders as a list: each under its parent, by name.
  func tree() -> [Row] {
    let known = Set(folders.map(\.id))
    let below = Dictionary(grouping: folders) { f in f.parent.flatMap { known.contains($0) ? $0 : nil } ?? "" }
    var rows: [Row] = [], seen = Set<String>()
    func walk(_ parent: String, _ path: [String]) {
      for f in (below[parent] ?? []).sorted(by: { $0.name.localizedStandardCompare($1.name) == .orderedAscending }) where seen.insert(f.id).inserted {
        rows.append(Row(id: f.id, name: f.name, path: path))
        walk(f.id, path + [f.name])
      }
    }
    walk("", [])
    return rows
  }

  struct Row: Identifiable {
    let id: String
    let name: String
    /// The names of the folders it is in, the outermost first.
    let path: [String]
  }
}

// MARK: the texts

/// The app's own texts (`i18n/strings.json`, one of this bundle's resources), in the language picked in the app or the phone's.
enum Words {
  static var lang = phone()

  private static let table: [String: [String: String]] = {
    guard let file = Bundle.main.url(forResource: "strings", withExtension: "json"), let data = try? Data(contentsOf: file) else { return [:] }
    return (try? JSONDecoder().decode([String: [String: String]].self, from: data)) ?? [:]
  }()

  /// As `system_lang` in src/i18n.rs: the first of the phone's languages there are texts in.
  private static func phone() -> String {
    for l in Locale.preferredLanguages {
      if let known = ["ko", "en", "ja", "zh"].first(where: { l.lowercased().hasPrefix($0) }) { return known }
    }
    return "en"
  }

  static func text(_ ko: String) -> String {
    if lang == "ko" { return ko }
    let row = table[ko] ?? [:]
    return row[lang] ?? row["en"] ?? ko
  }
}

/// The text `ko` in the language in use, with `{0}`, `{1}`… filled in.
func t(_ ko: String, _ values: Any...) -> String {
  var s = Words.text(ko)
  for (i, v) in values.enumerated() { s = s.replacingOccurrences(of: "{\(i)}", with: "\(v)") }
  return s
}
