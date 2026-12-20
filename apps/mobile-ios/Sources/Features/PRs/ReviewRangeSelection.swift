import Foundation

// Wave 12E-iOS: pure port of the thread diff range selection, labels and review comment markup
// (origin/goat2 apps/mobile/src/features/review). The PR diff comments on one line, so no PR control uses it yet.

// MARK: - Thread diff range selection (apps/mobile/src/features/review/reviewCommentSelection.ts)

/// RN 'ReviewCommentTarget' (reviewCommentSelection.ts:10-17). 'lines' are one file's line rows; hunk headers are
/// never selectable, so the indexes count line rows only.
public struct ReviewLineTarget: Sendable, Equatable {
    public let sectionID: String
    public let sectionTitle: String
    public let filePath: String
    public let lines: [DiffLineItem]
    public let startIndex: Int
    public let endIndex: Int

    public init(sectionID: String, sectionTitle: String, filePath: String, lines: [DiffLineItem], startIndex: Int, endIndex: Int) {
        self.sectionID = sectionID
        self.sectionTitle = sectionTitle
        self.filePath = filePath
        self.lines = lines
        self.startIndex = startIndex
        self.endIndex = endIndex
    }

    /// RN 'getSelectedReviewCommentLines' (reviewCommentSelection.ts:175-179).
    public var selectedLines: [DiffLineItem] {
        guard !lines.isEmpty else { return [] }
        let lower = max(0, min(startIndex, lines.count - 1))
        let upper = max(lower, min(endIndex, lines.count - 1))
        return Array(lines[lower...upper])
    }

    public var isRange: Bool { startIndex != endIndex }
}

/// RN 'PendingReviewCommentRange' (reviewCommentSelection.ts:44-50): the first line of a long-press range.
public struct ReviewPendingRange: Sendable, Equatable {
    public let sectionID: String
    public let sectionTitle: String
    public let filePath: String
    public let lines: [DiffLineItem]
    public let lineIndex: Int

    public init(sectionID: String, sectionTitle: String, filePath: String, lines: [DiffLineItem], lineIndex: Int) {
        self.sectionID = sectionID
        self.sectionTitle = sectionTitle
        self.filePath = filePath
        self.lines = lines
        self.lineIndex = lineIndex
    }
}

/// RN 'ReviewCommentSelection' minus the cross-sheet scope (a native view model owns one selection per sheet).
public struct ReviewLineSelection: Sendable, Equatable {
    public var target: ReviewLineTarget?
    public var pending: ReviewPendingRange?

    public init(target: ReviewLineTarget? = nil, pending: ReviewPendingRange? = nil) {
        self.target = target
        self.pending = pending
    }

    public static let empty = ReviewLineSelection()

    /// RN 'startReviewCommentRange' (reviewCommentSelection.ts:134-139): long press clears any target.
    public func longPress(_ start: ReviewPendingRange) -> ReviewLineSelection {
        guard start.lines.indices.contains(start.lineIndex), start.lines[start.lineIndex].kind != .noNewline else { return self }
        return ReviewLineSelection(target: nil, pending: start)
    }

    /// RN 'useReviewCommentSelectionController.onPressLine' tap branch (useReviewCommentSelectionController.ts:111-131).
    /// A tap in the pending file completes an inclusive range and keeps the pending start; any other tap sets a
    /// one-line target, drops the pending start and opens the comment sheet.
    public func tap(sectionID: String, sectionTitle: String, filePath: String, lines: [DiffLineItem], lineIndex: Int)
        -> (selection: ReviewLineSelection, opensComposer: Bool)
    {
        // Only line rows carry comment targets; a '\ No newline' row is not one (nativeReviewDiffAdapter.ts:421-442).
        guard lines.indices.contains(lineIndex), lines[lineIndex].kind != .noNewline else { return (self, false) }
        if let pending, pending.filePath == filePath {
            let target = ReviewLineTarget(
                sectionID: pending.sectionID,
                sectionTitle: pending.sectionTitle,
                filePath: pending.filePath,
                lines: pending.lines,
                startIndex: min(pending.lineIndex, lineIndex),
                endIndex: max(pending.lineIndex, lineIndex)
            )
            return (ReviewLineSelection(target: target, pending: pending), false)
        }
        let target = ReviewLineTarget(
            sectionID: sectionID,
            sectionTitle: sectionTitle,
            filePath: filePath,
            lines: lines,
            startIndex: lineIndex,
            endIndex: lineIndex
        )
        return (ReviewLineSelection(target: target, pending: nil), true)
    }

    /// RN selection action bar (useReviewCommentSelectionController.ts:72-80).
    public var actionTitle: String? {
        if let target, target.isRange {
            return "Comment on \(ReviewRangeFormatting.rangeLabel(target))"
        }
        return pending == nil ? nil : "Select range end"
    }
}

public enum ReviewRangeFormatting {
    /// RN 'getReviewUnifiedLineNumber' (reviewCommentSelection.ts:181-183).
    public static func unifiedLineNumber(_ line: DiffLineItem) -> Int? {
        line.newLine ?? line.oldLine
    }

    /// RN 'getReviewChangeMarker' (reviewCommentSelection.ts:185-189).
    public static func changeMarker(_ kind: DiffLineKind) -> String {
        switch kind {
        case .addition: return "+"
        case .deletion: return "-"
        case .context, .noNewline: return " "
        }
    }

    /// RN 'formatReviewSelectedRangeLabel' (reviewCommentSelection.ts:206-228).
    public static func rangeLabel(_ target: ReviewLineTarget) -> String {
        let lines = target.selectedLines
        guard let first = lines.first, let last = lines.last else { return "line" }
        guard let firstNumber = unifiedLineNumber(first), let lastNumber = unifiedLineNumber(last), firstNumber <= lastNumber else {
            return lines.count == 1 ? "line" : "\(lines.count) lines"
        }
        let firstMarker = changeMarker(first.kind).trimmingCharacters(in: .whitespaces)
        let consistent = !firstMarker.isEmpty && lines.allSatisfy { $0.kind == first.kind } ? changeMarker(first.kind) : ""
        if firstNumber == lastNumber { return "\(consistent)\(firstNumber)" }
        return "\(consistent)\(firstNumber) to \(consistent)\(lastNumber)"
    }

    /// RN 'ReviewCommentComposerSheet' selection label (ReviewCommentComposerSheet.tsx:150-157).
    public static func composerLabel(_ target: ReviewLineTarget) -> String {
        let lines = target.selectedLines
        if lines.count == 1 {
            if let number = unifiedLineNumber(lines[0]) { return "Line \(number)" }
            return "File comment"
        }
        if let first = lines.first, let last = lines.last,
           let start = unifiedLineNumber(first), let end = unifiedLineNumber(last), start < end
        {
            return "Lines \(start)-\(end)"
        }
        return "\(lines.count) lines selected"
    }

    /// RN 'formatReviewSelectedDiff' (reviewCommentSelection.ts:230-259): one hunk over the selection.
    public static func selectedDiff(_ target: ReviewLineTarget) -> String {
        let lines = target.selectedLines
        let old = lines.compactMap(\.oldLine)
        let new = lines.compactMap(\.newLine)
        let body = lines.map { "\(changeMarker($0.kind))\($0.content)" }.joined(separator: "\n")
        return [
            "@@ -\(old.first ?? 0),\(old.count) +\(new.first ?? 0),\(new.count) @@",
            body.isEmpty ? " " : body,
        ].joined(separator: "\n")
    }

    /// RN 'reviewCommentDiffText' (reviewCommentPatch.ts:3-5): strips leading and trailing newlines only.
    public static func diffText(_ diff: String) -> String {
        var text = Substring(diff)
        while text.first == "\n" { text = text.dropFirst() }
        while text.last == "\n" { text = text.dropLast() }
        return String(text)
    }

    /// RN 'buildReviewCommentPatch' (reviewCommentPatch.ts:7-27).
    public static func patch(filePath: String, diff: String, fenceLanguage: String? = nil) -> String {
        guard (fenceLanguage ?? "diff") == "diff" else { return "" }
        guard !diff.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return "" }
        let text = diffText(diff)
        if text.hasPrefix("diff --git ") { return text }
        let path = filePath.replacingOccurrences(of: "\\", with: "/")
        return ["diff --git a/\(path) b/\(path)", "--- a/\(path)", "+++ b/\(path)", text].joined(separator: "\n")
    }
}

/// RN 'ReviewInlineComment' (reviewCommentSelection.ts:19-30).
public struct ReviewInlineComment: Sendable, Equatable, Identifiable {
    public let id: String
    public let sectionID: String
    public let sectionTitle: String
    public let filePath: String
    public let startIndex: Int
    public let endIndex: Int
    public let rangeLabel: String
    public let text: String
    public let diff: String
    public let fenceLanguage: String
}

/// The '<review_comment>' block a thread review comment adds to the composer draft
/// (reviewCommentSelection.ts:337-361, 290-335, 363-419).
public enum ReviewCommentMarkup {
    static func escape(_ value: String) -> String {
        value
            .replacingOccurrences(of: "&", with: "&amp;")
            .replacingOccurrences(of: "\"", with: "&quot;")
            .replacingOccurrences(of: "<", with: "&lt;")
            .replacingOccurrences(of: ">", with: "&gt;")
    }

    static func unescape(_ value: String) -> String {
        value
            .replacingOccurrences(of: "&lt;", with: "<")
            .replacingOccurrences(of: "&gt;", with: ">")
            .replacingOccurrences(of: "&quot;", with: "\"")
            .replacingOccurrences(of: "&amp;", with: "&")
    }

    /// RN 'formatReviewCommentContext': the fence is one backtick longer than the longest run in the diff (min 3).
    public static func format(target: ReviewLineTarget, comment: String) -> String {
        let diff = ReviewRangeFormatting.selectedDiff(target)
        var longest = 0
        var run = 0
        for character in diff {
            if character == "\u{60}" { run += 1; longest = max(longest, run) } else { run = 0 }
        }
        let fence = String(repeating: "\u{60}", count: max(3, longest + 1))
        let open = "<review_comment"
            + " sectionId=\"\(escape(target.sectionID))\""
            + " sectionTitle=\"\(escape(target.sectionTitle))\""
            + " filePath=\"\(escape(target.filePath))\""
            + " startIndex=\"\(target.startIndex)\""
            + " endIndex=\"\(target.endIndex)\""
            + " rangeLabel=\"\(escape(ReviewRangeFormatting.rangeLabel(target)))\""
            + ">"
        return [open, comment.trimmingCharacters(in: .whitespacesAndNewlines), "\(fence)diff", diff, fence, "</review_comment>"]
            .joined(separator: "\n")
    }

    /// RN 'parseReviewInlineComments' for the markup itself. Invalid blocks are skipped; the last fence is the diff.
    public static func parse(_ value: String) -> [ReviewInlineComment] {
        guard let block = try? NSRegularExpression(pattern: #"<review_comment\b([^>]*)>\s*([\s\S]*?)</review_comment>"#),
              let attribute = try? NSRegularExpression(pattern: #"([a-zA-Z][a-zA-Z0-9_-]*)="([^"]*)""#),
              let fencePattern = try? NSRegularExpression(pattern: "(\u{60}{3,})([^\\s\u{60}]*)[^\\n]*\\n([\\s\\S]*?)\\n\\1")
        else { return [] }
        let ns = value as NSString
        var comments: [ReviewInlineComment] = []
        for (index, match) in block.matches(in: value, range: NSRange(location: 0, length: ns.length)).enumerated() {
            let rawAttributes = ns.substring(with: match.range(at: 1))
            let rawBody = ns.substring(with: match.range(at: 2))
            var attributes: [String: String] = [:]
            let attrNS = rawAttributes as NSString
            for item in attribute.matches(in: rawAttributes, range: NSRange(location: 0, length: attrNS.length)) {
                attributes[attrNS.substring(with: item.range(at: 1))] = unescape(attrNS.substring(with: item.range(at: 2)))
            }
            func nonNegative(_ raw: String?) -> Int? {
                guard let raw, !raw.isEmpty, raw.allSatisfy({ $0.isASCII && $0.isNumber }) else { return nil }
                return Int(raw)
            }
            let filePath = attributes["filePath"]?.trimmingCharacters(in: .whitespaces) ?? ""
            let sectionID = attributes["sectionId"]?.trimmingCharacters(in: .whitespaces) ?? ""
            guard !filePath.isEmpty, !sectionID.isEmpty,
                  let start = nonNegative(attributes["startIndex"]), let end = nonNegative(attributes["endIndex"])
            else { continue }
            let bodyNS = rawBody as NSString
            let fences = fencePattern.matches(in: rawBody, range: NSRange(location: 0, length: bodyNS.length))
            let text: String
            var language = "diff"
            var contents = ""
            if let last = fences.last {
                text = bodyNS.substring(to: last.range.location).trimmingCharacters(in: .whitespacesAndNewlines)
                let tag = bodyNS.substring(with: last.range(at: 2)).trimmingCharacters(in: .whitespaces)
                language = tag.isEmpty ? "diff" : tag
                contents = bodyNS.substring(with: last.range(at: 3))
            } else {
                text = rawBody.trimmingCharacters(in: .whitespacesAndNewlines)
            }
            let title = attributes["sectionTitle"]?.trimmingCharacters(in: .whitespaces) ?? ""
            let label = attributes["rangeLabel"]?.trimmingCharacters(in: .whitespaces) ?? ""
            comments.append(
                ReviewInlineComment(
                    id: "review-comment:\(index):\(sectionID):\(filePath):\(start):\(end)",
                    sectionID: sectionID,
                    sectionTitle: title.isEmpty ? "Review" : title,
                    filePath: filePath,
                    startIndex: min(start, end),
                    endIndex: max(start, end),
                    rangeLabel: label.isEmpty ? "line" : label,
                    text: text,
                    diff: contents,
                    fenceLanguage: language
                )
            )
        }
        return comments
    }
}
