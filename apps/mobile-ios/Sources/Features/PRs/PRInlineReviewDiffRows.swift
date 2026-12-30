import Foundation

/// One row of the pull request diff. The rows are the lazy stack's own items, so only those near the screen are built.
/// A row's id is its scroll anchor: a jump finds a row that was not built yet only by the id of its item.
struct PRInlineReviewDiffRow: Identifiable, Equatable {
    enum Content: Equatable {
        case fileHeader(DiffFileSummaryItem, isFirst: Bool)
        case annotation(ReviewInlineAnnotation)
        case hunkHeader(String)
        case line(path: String, index: Int, line: DiffLineItem, highlights: [Range<Int>] = [])
    }

    let id: String
    let content: Content
}

/// Everything the rows are made from. Selecting a line is not part of it, so a tap builds no rows again.
struct PRInlineReviewDiffInput: Equatable {
    let files: [DiffFileDetail]
    let threads: [ReviewThread]
    let drafts: [PendingReviewComment]
    let headSHA: String
    let collapsedPaths: Set<String>

    func rows() -> [PRInlineReviewDiffRow] {
        var rows: [PRInlineReviewDiffRow] = []
        var seenPaths: [String: Int] = [:]
        for (offset, file) in files.enumerated() {
            let path = file.summary.path
            // A path listed twice (a type change) keeps its anchors on the first entry.
            let copy = seenPaths[path, default: 0]
            seenPaths[path] = copy + 1
            let suffix = copy == 0 ? "" : "::copy\(copy)"
            let fileID = PRInlineReviewDiffContent.fileAnchorID(for: path) + suffix
            rows.append(.init(id: fileID, content: .fileHeader(file.summary, isFirst: offset == 0)))
            guard !collapsedPaths.contains(path) else { continue }

            let lines = file.hunks.flatMap(\.lines)
            let notes = ReviewAnnotationLayout.annotations(path: path, lines: lines, threads: threads, drafts: drafts, headSHA: headSHA)
            for (position, note) in notes.fileLevel.enumerated() {
                rows.append(.init(id: "\(fileID)::note\(position)", content: .annotation(note)))
            }
            // Line indexes match viewModel.lines(for:), which skips hunk headers.
            var index = 0
            for (hunkOffset, hunk) in file.hunks.enumerated() {
                let context = hunk.heading?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let header = context.isEmpty ? hunk.header : "\(hunk.header) \(context)"
                rows.append(.init(id: "\(fileID)::hunk\(hunkOffset)", content: .hunkHeader(header)))
                let hunkWordHighlights = ReviewWordDiff.hunkHighlights(lines: hunk.lines)
                for (lineOffset, line) in hunk.lines.enumerated() {
                    let lineID = PRInlineReviewDiffContent.lineAnchorID(path: path, lineIndex: index) + suffix
                    let highlights = hunkWordHighlights[lineOffset] ?? []
                    rows.append(.init(id: lineID, content: .line(path: path, index: index, line: line, highlights: highlights)))
                    for (position, note) in (notes.byLineIndex[index] ?? []).enumerated() {
                        rows.append(.init(id: "\(lineID)::note\(position)", content: .annotation(note)))
                    }
                    index += 1
                }
            }
        }
        return rows
    }
}

/// Keeps the rows of the last input.
@MainActor
final class PRInlineReviewDiffRowCache {
    private var last: (input: PRInlineReviewDiffInput, rows: [PRInlineReviewDiffRow])?
    private(set) var builds = 0

    func rows(for input: PRInlineReviewDiffInput) -> [PRInlineReviewDiffRow] {
        if let last, last.input == input { return last.rows }
        let rows = input.rows()
        last = (input, rows)
        builds += 1
        return rows
    }
}
