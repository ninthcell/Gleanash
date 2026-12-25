import QuickLookThumbnailing
import SwiftUI

struct ShareView: View {
  @ObservedObject var intake: Intake
  let names: Names
  /// Closes the extension; whether something was added.
  let close: (Bool) -> Void

  private enum Phase: Equatable { case picking, adding, added, failed(String) }
  @State private var phase = Phase.picking
  @State private var folder: Names.Row?
  @State private var tags: [String] = []
  @State private var note = ""
  @State private var noteTouched = false

  var body: some View {
    switch phase {
    case .added where intake.failed > 0:
      // Not all of it came: said until it was read, or the person believes that everything is safe.
      MessageView(icon: "exclamationmark.triangle", title: t("{0}개는 가져오지 못했습니다", intake.failed), text: t("나머지는 추가했습니다") + "\n" + again) { close(true) }
    case .added:
      MessageView(icon: "checkmark.circle.fill", title: t("추가했습니다"), text: t("Gleanash를 열면 스크랩북에 들어갑니다"), close: nil)
        .task {
          try? await Task.sleep(for: .seconds(1.3))
          close(true)
        }
    case .failed(let why):
      MessageView(icon: "exclamationmark.triangle", title: t("저장하지 못했습니다"), text: why) { close(false) }
    default:
      if intake.ready && intake.things == 0 && intake.failed > 0 {
        MessageView(icon: "exclamationmark.triangle", title: t("저장하지 못했습니다"), text: again) { close(false) }
      } else if intake.ready && intake.things == 0 {
        MessageView(icon: "tray", title: t("공유된 내용에 저장할 것이 없습니다"), text: nil) { close(false) }
      } else {
        form
      }
    }
  }

  /// What helps with what did not come.
  private var again: String { t("iCloud에만 있는 사진은 인터넷 연결을 확인하고 다시 공유해 주세요") }

  private var form: some View {
    NavigationStack {
      Form {
        Section {
          Shared(intake: intake)
        } footer: {
          if intake.failed > 0 { Text(t("{0}개는 가져오지 못했습니다", intake.failed)) }
        }
        Section {
          NavigationLink { FolderPicker(rows: names.tree(), picked: $folder) } label: {
            LabeledContent(t("폴더"), value: folder?.name ?? t("없음"))
          }
          .accessibilityIdentifier("folder")
          NavigationLink { TagPicker(known: names.tags, picked: $tags) } label: {
            LabeledContent(t("태그"), value: tags.isEmpty ? t("없음") : tags.joined(separator: ", "))
          }
          .accessibilityIdentifier("tags")
        }
        Section {
          TextField(t("메모를 남겨 보세요"), text: Binding(get: { note }, set: { note = $0; noteTouched = true }), axis: .vertical)
            .lineLimit(1...6)
            .accessibilityIdentifier("note")
        }
      }
      // (not the bar: who does not want to wait for a slow photo can still cancel)
      .disabled(phase == .adding)
      .navigationTitle(names.name)
      .navigationBarTitleDisplayMode(.inline)
      .toolbar {
        ToolbarItem(placement: .cancellationAction) { Button(t("취소")) { close(false) }.accessibilityIdentifier("cancel") }
        ToolbarItem(placement: .confirmationAction) {
          if phase == .adding {
            ProgressView()
          } else {
            Button(t("추가")) { phase = .adding }.disabled(intake.ready && intake.things == 0).accessibilityIdentifier("add")
          }
        }
      }
    }
    // A share's own text is its note, until the person writes one.
    .onChange(of: intake.note) { _, text in if !noteTouched { note = text } }
    // "Add" waits for the files that are still being copied.
    .onChange(of: phase == .adding && intake.ready) { _, now in if now { add() } }
  }

  private func add() {
    guard intake.things > 0 else { return }
    do {
      try intake.finish(folder: folder?.id, tags: tags, note: note)
      phase = .added
    } catch {
      phase = .failed(error.localizedDescription)
    }
  }
}

/// What is shared: the first few files in small, or the address.
private struct Shared: View {
  @ObservedObject var intake: Intake
  private let side: CGFloat = 64
  private let most = 4

  var body: some View {
    if intake.files.isEmpty, let link = intake.links.first {
      VStack(alignment: .leading, spacing: 2) {
        Text(link.host ?? link.absoluteString).lineLimit(1)
        Text(link.absoluteString).font(.footnote).foregroundStyle(.secondary).lineLimit(2)
      }
    } else {
      HStack(spacing: 8) {
        ForEach(intake.files.prefix(most)) { Thumb(url: $0.url, side: side) }
        if !intake.ready {
          ProgressView().frame(width: side, height: side)
        } else if intake.files.count > most {
          Text("+\(intake.files.count - most)").font(.headline).foregroundStyle(.secondary).frame(minWidth: 40)
        }
        Spacer(minLength: 0)
      }
      if intake.count > 1 {
        Text(intake.ready ? t("{0}개 항목", intake.things) : "\(intake.done)/\(intake.count)").font(.subheadline).foregroundStyle(.secondary)
      }
    }
  }
}

private struct Thumb: View {
  let url: URL
  let side: CGFloat
  @State private var image: UIImage?
  @Environment(\.displayScale) private var scale

  var body: some View {
    ZStack {
      RoundedRectangle(cornerRadius: 8).fill(Color(uiColor: .tertiarySystemFill))
      if let image { Image(uiImage: image).resizable().scaledToFill().frame(width: side, height: side) }
    }
    .frame(width: side, height: side)
    .clipShape(RoundedRectangle(cornerRadius: 8))
    .accessibilityHidden(true)
    // The system draws it, in a process of its own: a large picture is never opened here.
    .task {
      let r = QLThumbnailGenerator.Request(fileAt: url, size: CGSize(width: side, height: side), scale: scale, representationTypes: .all)
      image = try? await QLThumbnailGenerator.shared.generateBestRepresentation(for: r).uiImage
    }
  }
}

private struct FolderPicker: View {
  let rows: [Names.Row]
  @Binding var picked: Names.Row?
  @State private var search = ""
  @Environment(\.dismiss) private var dismiss

  var body: some View {
    let word = search.trimmingCharacters(in: .whitespaces)
    let found = word.isEmpty ? rows : rows.filter { $0.name.localizedStandardContains(word) }
    List {
      if word.isEmpty { row(nil, t("없음"), nil, 0) }
      // A found folder stands alone and says where it is.
      ForEach(found) { f in row(f, f.name, word.isEmpty || f.path.isEmpty ? nil : f.path.joined(separator: " › "), word.isEmpty ? f.path.count : 0) }
    }
    .searchable(text: $search, placement: .navigationBarDrawer(displayMode: .always), prompt: t("검색"))
    .navigationTitle(t("폴더"))
    .navigationBarTitleDisplayMode(.inline)
  }

  private func row(_ f: Names.Row?, _ name: String, _ place: String?, _ depth: Int) -> some View {
    Button {
      picked = f
      dismiss()
    } label: {
      HStack {
        VStack(alignment: .leading) {
          Text(name).foregroundStyle(.primary)
          if let place { Text(place).font(.footnote).foregroundStyle(.secondary) }
        }
        .padding(.leading, CGFloat(min(depth, 6)) * 18)
        Spacer()
        if picked?.id == f?.id { Image(systemName: "checkmark").accessibilityHidden(true) }
      }
      .contentShape(Rectangle())
    }
    .buttonStyle(.plain)
    .accessibilityAddTraits(picked?.id == f?.id ? .isSelected : [])
  }
}

private struct TagPicker: View {
  let known: [String]
  @Binding var picked: [String]
  @State private var search = ""
  @State private var searching = false

  var body: some View {
    let word = search.trimmingCharacters(in: .whitespaces)
    // The picked ones first: a new one is in no other list.
    let all = picked + known.filter { !picked.contains($0) }
    let found = word.isEmpty ? all : all.filter { $0.localizedStandardContains(word) }
    List {
      if !word.isEmpty, !all.contains(where: { $0.caseInsensitiveCompare(word) == .orderedSame }) {
        Button {
          picked.append(word)
          search = ""
          searching = false
        } label: {
          Label(t("'{0}' 태그 만들기", word), systemImage: "plus")
        }
        .accessibilityIdentifier("new-tag")
      }
      ForEach(found, id: \.self) { tag in
        Button {
          if let i = picked.firstIndex(of: tag) { picked.remove(at: i) } else { picked.append(tag) }
        } label: {
          HStack {
            Text(tag).foregroundStyle(.primary)
            Spacer()
            if picked.contains(tag) { Image(systemName: "checkmark").accessibilityHidden(true) }
          }
          .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(picked.contains(tag) ? .isSelected : [])
      }
    }
    .searchable(text: $search, isPresented: $searching, placement: .navigationBarDrawer(displayMode: .always), prompt: t("태그 이름"))
    .textInputAutocapitalization(.never)
    .autocorrectionDisabled()
    .navigationTitle(t("태그"))
    .navigationBarTitleDisplayMode(.inline)
  }
}

/// One thing to say, and "Close" when it does not go by itself.
struct MessageView: View {
  let icon: String
  let title: String
  let text: String?
  let close: (() -> Void)?

  var body: some View {
    VStack(spacing: 12) {
      Image(systemName: icon).font(.system(size: 44)).foregroundStyle(.secondary)
      Text(title).font(.headline).multilineTextAlignment(.center)
      if let text { Text(text).font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center) }
      if let close { Button(t("닫기"), action: close).buttonStyle(.bordered).padding(.top, 8).accessibilityIdentifier("close") }
    }
    .padding(32)
    .frame(maxWidth: .infinity, maxHeight: .infinity)
    .background(Color(uiColor: .systemGroupedBackground))
    .accessibilityElement(children: .contain)
    .accessibilityIdentifier("message")
  }
}
