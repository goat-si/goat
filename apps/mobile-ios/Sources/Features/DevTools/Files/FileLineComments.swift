import SwiftUI

/// Comments on lines of a file, in the shape Web gives them (buildFileReviewComment, reviewCommentContext.ts).
enum FileLineComment {
    static func sectionID(_ path: String) -> String { "file:\(path)" }

    /// The comment becomes part of a message, which is saved and sent, so it quotes no keys.
    static func target(path: String, lines: [String], selection: ClosedRange<Int>) -> ReviewCommentTarget? {
        guard selection.lowerBound >= 1, selection.upperBound <= lines.count else { return nil }
        let shown = FileSecrets.hidingKeys(in: lines, of: path)
        let rows = selection.map { number in
            ReviewRenderableLineRow(
                id: "\(sectionID(path)):\(number)", change: .context, oldLineNumber: number, newLineNumber: number, content: shown[number - 1]
            )
        }
        return ReviewCommentTarget(
            sectionId: sectionID(path), sectionTitle: "File comment", filePath: path, lines: rows, startIndex: 0, endIndex: rows.count - 1
        )
    }

    /// inferReviewCommentFenceLanguage in reviewCommentContext.ts.
    static func fenceLanguage(_ path: String) -> String {
        let name = path.replacingOccurrences(of: "\\", with: "/").split(separator: "/").last.map { $0.lowercased() } ?? ""
        guard let dot = name.lastIndex(of: "."), name.index(after: dot) < name.endIndex else { return "text" }
        return String(name[name.index(after: dot)...])
    }

    static func rangeLabel(_ range: ClosedRange<Int>) -> String {
        range.count == 1 ? "L\(range.lowerBound)" : "L\(range.lowerBound) to L\(range.upperBound)"
    }
}

extension FileScreenViewModel {
    /// The thread whose draft takes the comments.
    var commentThread: GoatThreadRef? {
        guard let threadId = scope.threadId?.trimmingCharacters(in: .whitespacesAndNewlines), !threadId.isEmpty else { return nil }
        return GoatThreadRef(environmentId: scope.environmentId, threadId: threadId)
    }

    /// Touch and hold starts the choice, as in thread review.
    func startLineSelection(_ line: Int) {
        guard commentThread != nil, (1...max(1, sourceLineCount)).contains(line) else { return }
        lineSelectionAnchor = line
        lineSelection = line...line
    }

    /// Another line ends the range there. Without a choice a tap does nothing.
    func extendLineSelection(to line: Int) {
        guard let anchor = lineSelectionAnchor, lineSelection != nil else { return }
        lineSelection = min(anchor, line)...max(anchor, line)
    }

    func clearLineSelection() {
        lineSelectionAnchor = nil
        lineSelection = nil
    }

    /// Hands the chosen lines to the comment sheet. False when there is nothing to comment on.
    func prepareLineComment(store: ThreadReviewCommentSelectionStore) -> Bool {
        guard let commentThread, let lineSelection,
              let target = FileLineComment.target(path: path, lines: sourceLines, selection: lineSelection) else { return false }
        store.setTarget(
            scope: ReviewCommentSelectionScope(
                sheetID: store.nextSheetID(), thread: commentThread, sectionID: target.sectionId, contentKey: loadedFile?.version
            ),
            target: target
        )
        clearLineSelection()
        return true
    }
}
