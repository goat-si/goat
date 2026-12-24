import Observation
import SwiftUI

struct FileFindMatch: Equatable, Sendable {
    /// The line's number, from 1.
    let line: Int
    /// Character offsets in the line.
    let range: Range<Int>
}

/// Find in file: the matches of one query and the one being shown.
@Observable @MainActor
final class FileFindModel {
    nonisolated static let maxMatches = 2_000

    var query = ""
    private(set) var matches: [FileFindMatch] = []
    private(set) var index = 0
    @ObservationIgnored private(set) var lines: [String]
    @ObservationIgnored private var byLine: [Int: [FileFindMatch]] = [:]

    init(lines: [String]) { self.lines = lines }

    var current: FileFindMatch? { matches.indices.contains(index) ? matches[index] : nil }
    /// More matches exist than are counted.
    var isCut: Bool { matches.count == Self.maxMatches }

    func matches(onLine line: Int) -> [FileFindMatch] {
        // The dictionary is not observed, the matches are.
        matches.isEmpty ? [] : byLine[line] ?? []
    }

    nonisolated static func matches(of query: String, in lines: [String]) -> [FileFindMatch] {
        guard !query.isEmpty else { return [] }
        var found: [FileFindMatch] = []
        for (offset, line) in lines.enumerated() {
            var from = line.startIndex
            while from < line.endIndex, let range = line.range(of: query, options: .caseInsensitive, range: from..<line.endIndex) {
                let start = line.distance(from: line.startIndex, to: range.lowerBound)
                let length = max(1, line.distance(from: range.lowerBound, to: range.upperBound))
                found.append(FileFindMatch(line: offset + 1, range: start..<(start + length)))
                guard found.count < maxMatches else { return found }
                from = range.upperBound > range.lowerBound ? range.upperBound : line.index(after: range.lowerBound)
            }
            if Task.isCancelled { return [] }
        }
        return found
    }

    /// Searches off the main thread. The match nearest below the last shown one becomes the current one.
    func search() async {
        let (asked, lines) = (query, lines)
        let search = Task.detached(priority: .userInitiated) { Self.matches(of: asked, in: lines) }
        let found = await withTaskCancellationHandler { await search.value } onCancel: { search.cancel() }
        guard !Task.isCancelled, asked == query else { return }
        show(found)
    }

    private func show(_ found: [FileFindMatch]) {
        let line = current?.line ?? 1
        byLine = Dictionary(grouping: found, by: \.line)
        matches = found
        index = found.firstIndex { $0.line >= line } ?? 0
    }

    func update(lines: [String]) {
        self.lines = lines
        show(Self.matches(of: query, in: lines))
    }

    func step(_ offset: Int) {
        guard !matches.isEmpty else { return }
        index = (index + offset + matches.count) % matches.count
    }
}

extension FileScreenViewModel {
    func beginFind() {
        guard case .content = state else { return }
        selectingText = false
        mode = .source
        if find == nil { find = FileFindModel(lines: sourceLines) }
    }
}

struct FileFindBar: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: FileFindModel
    let locale: Locale
    let onClose: () -> Void
    @FocusState private var isFocused: Bool

    private var position: String {
        guard !model.query.isEmpty else { return "" }
        return model.matches.isEmpty ? "0" : "\(model.index + 1)/\(model.matches.count)\(model.isCut ? "+" : "")"
    }

    var body: some View {
        HStack(spacing: 4) {
            HStack(spacing: 8) {
                Image(systemName: "magnifyingglass").foregroundStyle(palette.iconMuted.color).accessibilityHidden(true)
                TextField(FilesL10n.text("Find in file", ko: "파일에서 찾기", locale), text: $model.query)
                    .autocorrectionDisabled()
                    #if os(iOS)
                    .textInputAutocapitalization(.never)
                    #endif
                    .submitLabel(.search)
                    .focused($isFocused)
                    .onSubmit { model.step(1); isFocused = true }
                Text(position)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .accessibilityLabel(FilesL10n.text("Match \(position)", ko: "일치 항목 \(position)", locale))
                    .accessibilityHidden(position.isEmpty)
            }
            .padding(.horizontal, 12)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.recessedTray.color, in: Capsule())
            step("chevron.up", -1, FilesL10n.text("Previous match", ko: "이전 일치 항목", locale))
            step("chevron.down", 1, FilesL10n.text("Next match", ko: "다음 일치 항목", locale))
            Button(action: onClose) { symbol("xmark") }
                .accessibilityLabel(FilesL10n.text("Close find", ko: "찾기 닫기", locale))
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .padding(.leading, 16)
        .padding(.trailing, 8)
        .padding(.vertical, 6)
        .onAppear { isFocused = true }
        .task(id: model.query) {
            do { try await Task.sleep(for: .milliseconds(150)) } catch { return }
            await model.search()
        }
    }

    private func step(_ name: String, _ offset: Int, _ label: String) -> some View {
        Button { model.step(offset) } label: { symbol(name) }
            .disabled(model.matches.isEmpty)
            .accessibilityLabel(label)
    }

    private func symbol(_ name: String) -> some View {
        Image(systemName: name)
            .font(.system(size: 15, weight: .medium))
            .foregroundStyle(palette.icon.color)
            .frame(width: 40, height: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
    }
}
