import Observation
import SwiftUI

/// What the Files search looks through.
public enum FilesSearchMode: Hashable, Sendable, CaseIterable {
    case names, contents

    func title(_ locale: Locale) -> String {
        switch self {
        case .names: FilesL10n.text("Names", ko: "이름", locale)
        case .contents: FilesL10n.text("Contents", ko: "내용", locale)
        }
    }
}

/// Search inside the workspace's files.
@Observable @MainActor
public final class FilesContentSearchModel {
    static let limit = 100
    /// The host refuses a longer query.
    static let maxQueryUnits = 256

    private let scope: FilesScope
    private let client: any GoatCoreClientProtocol
    public private(set) var matches: [WorkspaceContentSearchMatch] = []
    public private(set) var truncated = false
    public private(set) var isSearching = false
    public private(set) var errorMessage: String?
    @ObservationIgnored private var generation = 0

    init(scope: FilesScope, client: any GoatCoreClientProtocol) {
        self.scope = scope
        self.client = client
    }

    public func clear() {
        generation += 1
        matches = []
        truncated = false
        isSearching = false
        errorMessage = nil
    }

    public func search(_ raw: String) async {
        clear()
        let query = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return }
        guard query.utf16.count <= Self.maxQueryUnits else {
            errorMessage = FilesL10n.text("This search is too long.", ko: "검색어가 너무 길어요.")
            return
        }
        let asked = generation
        isSearching = true
        do {
            guard let filesClient = client as? any GoatWorkspaceFilesClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "searching file contents")
            }
            let found = try await filesClient.searchFileContents(scope: scope, query: query, limit: Self.limit)
            guard asked == generation, !Task.isCancelled else { return }
            matches = found.matches
            truncated = found.truncated
        } catch {
            guard asked == generation, !Task.isCancelled else { return }
            errorMessage = error.localizedDescription
        }
        isSearching = false
    }
}

/// A matching line as a row: the text from its first word on, with the matches marked.
struct FilesContentMatchLine: Equatable {
    /// A minified file can be one line of a megabyte.
    static let maxLength = 240
    static let leading = 40

    let text: String
    /// Character offsets in text.
    let ranges: [Range<Int>]

    init(_ match: WorkspaceContentSearchMatch) {
        let line = match.lineContent
        let units = line.utf16
        func character(_ unit: Int) -> Int {
            let index = units.index(units.startIndex, offsetBy: max(0, unit), limitedBy: units.endIndex) ?? units.endIndex
            return line.distance(from: line.startIndex, to: index)
        }
        let marked = match.matchRanges.map { character($0.start)..<max(character($0.start), character($0.end)) }
        let indent = line.prefix { $0.isWhitespace }.count
        let first = marked.first?.lowerBound ?? indent
        // A match far into the line is brought into view.
        let start = first - indent > Self.maxLength / 2 ? first - Self.leading : min(indent, first)
        let shown = line.dropFirst(start).prefix(Self.maxLength)
        let prefix = start > indent ? "…" : ""
        text = prefix + String(shown).replacingOccurrences(of: "\t", with: " ")
        ranges = marked.compactMap { range in
            let clamped = range.clamped(to: start..<(start + shown.count))
            guard !clamped.isEmpty else { return nil }
            return (clamped.lowerBound - start + prefix.count)..<(clamped.upperBound - start + prefix.count)
        }
    }
}

struct FilesContentResults: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let model: FilesContentSearchModel
    let onOpen: (String, Int) -> Void

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if model.isSearching {
            ProgressView(FilesL10n.text("Searching file contents", ko: "파일 내용 검색 중", locale))
        } else if let error = model.errorMessage {
            message(FilesL10n.text("Search failed", ko: "검색하지 못했어요", locale), error)
        } else if model.matches.isEmpty {
            message(FilesL10n.text("No matches", ko: "일치하는 내용 없음", locale), FilesL10n.text("Try a different search.", ko: "다른 검색어를 입력해 보세요.", locale))
        } else {
            let matches = model.matches
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if model.truncated {
                        Text(FilesL10n.text(
                            "More matches available. Refine your search to see them.", ko: "일치하는 내용이 더 있어요. 검색어를 더 자세히 입력해 보세요.", locale
                        ))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 8)
                    }
                    // Two matches can share a path, line and column, so the place in the list is the identity.
                    ForEach(Array(matches.enumerated()), id: \.offset) { index, match in
                        if matches.startsGroup(at: index, by: { $0.path }) { header(match.path) }
                        row(match)
                    }
                }
                .padding(.top, 8)
                .padding(.bottom, 64)
            }
        }
    }

    private func header(_ path: String) -> some View {
        HStack(spacing: 10) {
            GoatFileEntryGlyph(path: path, kind: .file, size: 17, renderingMode: .brand)
            Text(path)
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .truncationMode(.middle)
        }
        .padding(.horizontal, 16)
        .padding(.top, 12)
        .padding(.bottom, 4)
        .accessibilityAddTraits(.isHeader)
    }

    private func row(_ match: WorkspaceContentSearchMatch) -> some View {
        Button { onOpen(match.path, match.lineNumber) } label: {
            HStack(alignment: .firstTextBaseline, spacing: 10) {
                Text("\(match.lineNumber)")
                    .font(.system(size: 12, design: .monospaced))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .frame(minWidth: 34, alignment: .trailing)
                Text(marked(FilesContentMatchLine(match)))
                    .font(.system(size: 13, design: .monospaced))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 8)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func marked(_ line: FilesContentMatchLine) -> AttributedString {
        var text = AttributedString(line.text)
        text.markCharacters(line.ranges, background: palette.primary.color.opacity(0.16))
        return text
    }

    private func message(_ title: String, _ detail: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(palette.foreground.color)
            Text(detail).font(.caption).foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(16)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}

extension AttributedString {
    /// Colors the background of character ranges. Parts past the end are left out.
    mutating func markCharacters(_ ranges: [Range<Int>], background: Color) {
        let count = characters.count
        for range in ranges {
            let range = range.clamped(to: 0..<count)
            guard !range.isEmpty else { continue }
            let start = index(startIndex, offsetByCharacters: range.lowerBound)
            self[start..<index(start, offsetByCharacters: range.count)].backgroundColor = background
        }
    }
}
