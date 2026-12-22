import Foundation
import Observation

/// The unchanged lines git left out before, between or after a file's hunks.
struct ThreadReviewContextGap: Equatable, Identifiable {
    /// The hunk below the gap. The hunk count marks the gap after the last one.
    let id: Int
    /// Lines already shown, joined to the hunk above and to the hunk below.
    var above: [ReviewRenderableLineRow] = []
    var below: [ReviewRenderableLineRow] = []
    /// Lines still hidden. Nil after the last hunk until the file is read.
    var hidden: Int?
    let isFirst: Bool
    let isLast: Bool

    var isEmpty: Bool { above.isEmpty && below.isEmpty && hidden == 0 }
}

/// Shows more unchanged lines around hunks (WEB/lib/diffFileContents.ts). The rows stay outside the file's own
/// rows, because review comments point at those by index.
@MainActor
@Observable
final class ThreadReviewContextModel {
    enum Edge: Sendable { case top, bottom }

    static let step = 20
    /// git prints three unchanged lines after a change unless the file ends sooner.
    static let gitContextLines = 3

    struct Span: Equatable {
        let range: Range<Int>
        /// Old line number minus new line number for the lines in the gap.
        let oldOffset: Int
    }

    private struct Loaded {
        let lines: [String]
        var shownTop: [Int: Int] = [:]
        var shownBottom: [Int: Int] = [:]
    }

    let thread: GoatThreadRef
    private(set) var loadingGap: String?
    private(set) var errors: [String: String] = [:]
    private var loaded: [String: Loaded] = [:]
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private let client: (any GoatThreadReviewDiffClientProtocol)?

    init(thread: GoatThreadRef, client: any GoatCoreClientProtocol) {
        self.thread = thread
        self.client = client as? any GoatThreadReviewDiffClientProtocol
    }

    static func gapKey(_ fileID: String, _ gap: Int) -> String { "\(fileID)#\(gap)" }

    /// Drops everything read so far: the diff it belongs to was replaced.
    func reset() {
        generation += 1
        loaded = [:]
        errors = [:]
        loadingGap = nil
    }

    /// The gaps to draw around a file's hunks, in order. Empty when the file has nothing hidden to show.
    func gaps(for file: ReviewRenderableFile, raw: ThreadReviewRawFile?, section: ThreadReviewSectionPayload) -> [ThreadReviewContextGap] {
        guard client != nil, let raw, Self.canExpand(raw), Self.refs(of: section) != nil else { return [] }
        let state = loaded[file.id]
        let spans = Self.spans(hunks: raw.hunks, lineCount: state?.lines.count)
        return spans.enumerated().compactMap { index, span in
            var gap = ThreadReviewContextGap(id: index, isFirst: index == 0, isLast: index == raw.hunks.count)
            guard let span else {
                // The file's length is unknown until it is read. A short tail means the hunk reached the end.
                guard Self.trailingContext(raw.hunks[raw.hunks.count - 1]) >= Self.gitContextLines else { return nil }
                return gap
            }
            guard !span.range.isEmpty else { return nil }
            let top = state?.shownTop[index] ?? 0
            let bottom = state?.shownBottom[index] ?? 0
            gap.hidden = span.range.count - top - bottom
            if let lines = state?.lines {
                gap.above = Self.rows(span.range.prefix(top), lines: lines, span: span, fileID: file.id)
                gap.below = Self.rows(span.range.suffix(bottom), lines: lines, span: span, fileID: file.id)
            }
            return gap.isEmpty ? nil : gap
        }
    }

    /// Reads the file once, then shows up to step more lines at one edge of the gap.
    func expand(
        _ gap: ThreadReviewContextGap, edge: Edge, file: ReviewRenderableFile, raw: ThreadReviewRawFile,
        section: ThreadReviewSectionPayload
    ) async {
        guard loadingGap == nil, let client, let refs = Self.refs(of: section),
              let path = raw.path, let oldPath = raw.oldPath else { return }
        errors[file.id] = nil
        if loaded[file.id] == nil {
            let started = generation
            loadingGap = Self.gapKey(file.id, gap.id)
            defer { if started == generation { loadingGap = nil } }
            do {
                let contents = try await client.loadThreadDiffFileContents(
                    thread: thread, from: refs.from, to: refs.to, oldPath: oldPath, newPath: path, changeType: raw.changeType
                )
                guard started == generation else { return }
                let lines = Self.lines(of: contents.newContents)
                guard Self.matches(file: file, lines: lines) else { throw ThreadDiffStaleError() }
                loaded[file.id] = Loaded(lines: lines)
            } catch is CancellationError {
                return
            } catch let error as ThreadDiffStaleError {
                guard started == generation else { return }
                errors[file.id] = error.localizedDescription
                return
            } catch {
                guard started == generation else { return }
                errors[file.id] = "\(ThreadReviewHunkL10n.contextFailed())\n\(error.localizedDescription)"
                return
            }
        }
        guard var state = loaded[file.id],
              let span = Self.spans(hunks: raw.hunks, lineCount: state.lines.count)[gap.id] else { return }
        let hidden = span.range.count - (state.shownTop[gap.id] ?? 0) - (state.shownBottom[gap.id] ?? 0)
        let amount = min(Self.step, max(0, hidden))
        switch edge {
        case .top: state.shownTop[gap.id, default: 0] += amount
        case .bottom: state.shownBottom[gap.id, default: 0] += amount
        }
        loaded[file.id] = state
    }

    // MARK: - Pure rules

    nonisolated static func canExpand(_ raw: ThreadReviewRawFile) -> Bool {
        (raw.changeType == .change || raw.changeType == .renameChanged)
            && !raw.isBinary && !raw.isSpecialMode && !raw.isMalformed && !raw.hunks.isEmpty
    }

    private static func refs(of section: ThreadReviewSectionPayload) -> (from: String, to: String)? {
        guard let from = section.baseRef, !from.isEmpty, let to = section.headRef, !to.isEmpty else { return nil }
        return (from, to)
    }

    /// New-side line ranges before each hunk and after the last one. The last is nil while the length is unknown.
    nonisolated static func spans(hunks: [ThreadReviewRawHunk], lineCount: Int?) -> [Span?] {
        var spans: [Span?] = []
        var nextNew = 1
        var offset = 0
        for hunk in hunks {
            spans.append(Span(range: nextNew..<max(nextNew, hunk.newFirst), oldOffset: offset))
            nextNew = hunk.newEnd
            offset = hunk.oldEnd - hunk.newEnd
        }
        spans.append(lineCount.map { Span(range: nextNew..<max(nextNew, $0 + 1), oldOffset: offset) })
        return spans
    }

    nonisolated static func trailingContext(_ hunk: ThreadReviewRawHunk) -> Int {
        var count = 0
        for line in hunk.body.split(separator: UInt8(ascii: "\n"), omittingEmptySubsequences: false).reversed() {
            guard line.first == UInt8(ascii: " ") else { break }
            count += 1
        }
        return count
    }

    nonisolated static func lines(of text: String) -> [String] {
        var lines = text.utf8.split(separator: UInt8(ascii: "\n"), omittingEmptySubsequences: false).map { line in
            String(decoding: line.last == UInt8(ascii: "\r") ? line.dropLast() : line, as: UTF8.self)
        }
        if lines.last?.isEmpty == true { lines.removeLast() }
        return lines
    }

    /// True when the file read now still holds the lines the diff shows.
    nonisolated static func matches(file: ReviewRenderableFile, lines: [String]) -> Bool {
        file.lineRows.allSatisfy { row in
            guard row.change != .delete, let number = row.newLineNumber else { return true }
            guard lines.indices.contains(number - 1) else { return false }
            let shown = row.content.hasSuffix("\r") ? String(row.content.dropLast()) : row.content
            return lines[number - 1] == shown
        }
    }

    private static func rows(
        _ numbers: Range<Int>.SubSequence, lines: [String], span: Span, fileID: String
    ) -> [ReviewRenderableLineRow] {
        numbers.compactMap { number in
            guard lines.indices.contains(number - 1) else { return nil }
            return ReviewRenderableLineRow(
                id: "\(fileID):context:\(number)", change: .context,
                oldLineNumber: number + span.oldOffset, newLineNumber: number, content: lines[number - 1]
            )
        }
    }
}
