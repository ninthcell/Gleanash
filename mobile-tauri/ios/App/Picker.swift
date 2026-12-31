import PhotosUI
import UIKit

// "Choose photos and videos": the system's photo picker. It runs outside the app, which gets what was picked and sees nothing
// else, so no permission is asked. What was picked comes as it is in the library; a web page's own picker is given JPEGs, and
// small copies of videos.

/// What was picked and not fetched yet, by the number Rust knows the picking under: the next one may come while the page still
/// adds what the last one gave.
@MainActor private var picked: [UInt64: [Int: NSItemProvider]] = [:]
/// The picker on the screen tells this (and holds it weakly only).
@MainActor private var picking: Picking?

/// Show the picker. Answers the names of what was picked (none: cancelled, or one is on the screen already).
@_cdecl("gl_pick")
public func pick(_ token: UInt64) {
  DispatchQueue.main.async {
    guard picking == nil else { return answer(token, [String]()) }
    var want = PHPickerConfiguration()
    want.selectionLimit = 0
    want.selection = .ordered
    want.preferredAssetRepresentationMode = .current
    let picker = PHPickerViewController(configuration: want), mine = Picking(token)
    picker.delegate = mine
    picker.presentationController?.delegate = mine
    picking = mine
    show(picker) { mine.end([]) }
  }
}

@MainActor private final class Picking: NSObject, PHPickerViewControllerDelegate, UIAdaptivePresentationControllerDelegate {
  private let token: UInt64
  private var ended = false

  init(_ token: UInt64) { self.token = token }

  func picker(_ picker: PHPickerViewController, didFinishPicking results: [PHPickerResult]) {
    picker.dismiss(animated: true)
    end(results.map(\.itemProvider))
  }

  /// Swiped away.
  func presentationControllerDidDismiss(_ controller: UIPresentationController) { end([]) }

  func end(_ items: [NSItemProvider]) {
    guard !ended else { return }
    ended = true
    picking = nil
    if !items.isEmpty { picked[token] = Dictionary(uniqueKeysWithValues: items.enumerated().map { ($0.offset, $0.element) }) }
    answer(token, items.map { $0.suggestedName ?? "" })
  }
}

/// Fetch number `at` of what the picking `pick` gave into the folder `dir`: a photo that is only in iCloud is downloaded for it.
/// Answers the path of its file, or null when it did not come.
@_cdecl("gl_picked")
public func fetchPicked(_ pick: UInt64, _ at: Int, _ dir: UnsafePointer<CChar>, _ token: UInt64) {
  let dir = URL(fileURLWithPath: String(cString: dir), isDirectory: true)
  Task { @MainActor in
    var file: URL?
    if let item = picked[pick]?.removeValue(forKey: at), let type = Given.type(item) {
      if picked[pick]?.isEmpty == true { picked[pick] = nil }
      file = await Given.file(item, type, in: dir, nameless: "photo")
    }
    answer(token, file?.path)
  }
}