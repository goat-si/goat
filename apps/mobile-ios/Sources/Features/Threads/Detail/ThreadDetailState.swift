import Foundation

public enum ThreadDetailLoadState: Sendable, Equatable {
    case idle
    case loading
    case loaded(ThreadDetailSnapshot)
    case failed(String)
}

public struct ThreadScrollAnchorState: Sendable, Equatable {
    public var isPinnedToBottom: Bool
    public var unreadWhileDetachedCount: Int
    public var isUserDragging: Bool
    /// Counts the screen's jumps to the newest row (Latest, a send, the load), so the feed tells them from a find reveal.
    public var latestJumps: Int = 0
    /// Counts find-in-thread reveals, so the feed stops following the end even for a match among its last rows.
    public var findReveals: Int = 0
    /// The match of the last reveal, so the feed goes to its line and not to the end of its message.
    public var findMatch: ConversationFindMatch?

    public init(
        isPinnedToBottom: Bool = true,
        unreadWhileDetachedCount: Int = 0,
        isUserDragging: Bool = false
    ) {
        self.isPinnedToBottom = isPinnedToBottom
        self.unreadWhileDetachedCount = unreadWhileDetachedCount
        self.isUserDragging = isUserDragging
    }
}

/// Surface hierarchy tier per `DESIGN.md §2` & `PHIL-01`:
/// - `.l2UserBubble`: Trailing-aligned matte bubble (`14pt` radius, `1pt` hairline rim) for `.user`.
/// - `.l1FlatCanvas`: Open transparent canvas (zero outer card/border) for `.assistant`, `.system`, `.tool`.
public enum ThreadMessageSurfaceTier: Sendable, Equatable {
    case l1FlatCanvas
    case l2UserBubble

    public static func tier(for role: ThreadMessageRole) -> ThreadMessageSurfaceTier {
        switch role {
        case .user:
            return .l2UserBubble
        case .assistant, .system, .tool:
            return .l1FlatCanvas
        }
    }
}

/// Semantic line classification for unified diffs (`DESIGN.md §9`, Audit-N2 P0-6).
/// Distinguishes file headers (`+++ b/...`, `--- a/...`, `diff --git ...`) — including non-git
/// multi-file unified diffs — from content edits like `+++counter` or `---counter` inside diff hunks.
public enum ThreadDiffLineKind: Sendable, Equatable {
    case fileHeader
    case hunkHeader
    case addition
    case deletion
    case context

    public static func classify(_ line: String) -> ThreadDiffLineKind {
        classify(line, insideHunk: false)
    }

    public static func classify(_ line: String, insideHunk: Bool) -> ThreadDiffLineKind {
        if line.hasPrefix("@@") {
            return .hunkHeader
        }
        if !insideHunk {
            if isFileHeaderPlus(line)
                || isFileHeaderMinus(line)
                || line.hasPrefix("diff --git ")
                || line.hasPrefix("index ")
            {
                return .fileHeader
            }
        }
        if line.hasPrefix("+") {
            return .addition
        }
        if line.hasPrefix("-") {
            return .deletion
        }
        return .context
    }

    /// Context-aware unified diff line classification accepting a raw unified diff string,
    /// normalizing CRLF (`\r\n`) and CR (`\r`) line endings so blank lines are never injected
    /// between lines to corrupt hunk counts (C-Gate R4 P2).
    public static func classifyUnifiedDiff(_ unifiedDiff: String) -> [(line: String, kind: ThreadDiffLineKind)] {
        let normalized = unifiedDiff
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        return classifyLines(normalized.components(separatedBy: "\n"))
    }

    /// Context-aware unified diff line classification tracking hunk line counts (`@@ -a,b +c,d @@`)
    /// and git/non-git multi-file boundaries so in-hunk `--- before` / `+++ after` / `---counter` /
    /// `+++counter` stay deletions/additions while subsequent file headers classify as `.fileHeader`.
    public static func classifyLines(_ lines: [String]) -> [(line: String, kind: ThreadDiffLineKind)] {
        var insideHunk = false
        var remainingOldLines = 0
        var remainingNewLines = 0
        var hasTrackedHunkCounts = false

        var results: [(line: String, kind: ThreadDiffLineKind)] = []
        results.reserveCapacity(lines.count)
        for index in lines.indices {
            let line = lines[index]
            if line.hasPrefix("diff --git ") {
                insideHunk = false
                remainingOldLines = 0
                remainingNewLines = 0
                hasTrackedHunkCounts = false
            } else if insideHunk,
                      !hasTrackedHunkCounts,
                      isFileHeaderMinus(line),
                      index + 1 < lines.count,
                      isFileHeaderPlus(lines[index + 1])
            {
                // Fallback for malformed hunk headers lacking valid counts
                insideHunk = false
            }

            let kind = classify(line, insideHunk: insideHunk)
            results.append((line, kind))

            if kind == .hunkHeader {
                insideHunk = true
                if let counts = parseHunkLineCounts(line) {
                    remainingOldLines = counts.oldCount
                    remainingNewLines = counts.newCount
                    hasTrackedHunkCounts = true
                    if remainingOldLines == 0 && remainingNewLines == 0 {
                        insideHunk = false
                        hasTrackedHunkCounts = false
                    }
                } else {
                    remainingOldLines = 0
                    remainingNewLines = 0
                    hasTrackedHunkCounts = false
                }
            } else if insideHunk && hasTrackedHunkCounts {
                switch kind {
                case .deletion:
                    if remainingOldLines > 0 { remainingOldLines -= 1 }
                case .addition:
                    if remainingNewLines > 0 { remainingNewLines -= 1 }
                case .context:
                    if !line.hasPrefix("\\ No newline") {
                        if remainingOldLines > 0 { remainingOldLines -= 1 }
                        if remainingNewLines > 0 { remainingNewLines -= 1 }
                    }
                case .fileHeader, .hunkHeader:
                    break
                }
                if remainingOldLines == 0 && remainingNewLines == 0 {
                    insideHunk = false
                    hasTrackedHunkCounts = false
                }
            }
        }
        return results
    }

    private static func parseHunkLineCounts(_ header: String) -> (oldCount: Int, newCount: Int)? {
        // Parse `@@ -oldStart[,oldCount] +newStart[,newCount] @@` with strict non-negative digit validation
        guard header.hasPrefix("@@ ") else { return nil }
        let afterOpen = header.dropFirst(3)
        guard let closeRange = afterOpen.range(of: " @@") else { return nil }
        let body = afterOpen[..<closeRange.lowerBound]
        let parts = body.split(separator: " ")
        guard parts.count >= 2, parts[0].hasPrefix("-"), parts[1].hasPrefix("+") else {
            return nil
        }
        func parseNonNegativeDigits(_ slice: Substring) -> Int? {
            guard !slice.isEmpty, slice.allSatisfy({ $0.isASCII && $0.isNumber }) else {
                return nil
            }
            return Int(slice)
        }
        func parseCount(_ token: Substring) -> Int? {
            let rangeStr = token.dropFirst()
            if let comma = rangeStr.firstIndex(of: ",") {
                let startPart = rangeStr[..<comma]
                let countPart = rangeStr[rangeStr.index(after: comma)...]
                guard parseNonNegativeDigits(startPart) != nil else { return nil }
                return parseNonNegativeDigits(countPart)
            }
            return parseNonNegativeDigits(rangeStr) != nil ? 1 : nil
        }
        guard let oldCount = parseCount(parts[0]),
              let newCount = parseCount(parts[1]),
              oldCount >= 0,
              newCount >= 0
        else {
            return nil
        }
        return (oldCount, newCount)
    }

    private static func isFileHeaderPlus(_ line: String) -> Bool {
        line.hasPrefix("+++ ") || line.hasPrefix("+++\t") || line == "+++"
    }

    private static func isFileHeaderMinus(_ line: String) -> Bool {
        line.hasPrefix("--- ") || line.hasPrefix("---\t") || line == "---"
    }
}

/// Monochrome/danger resolution classification for inline approval cards (`PHIL-02`, `PHIL-03`, Audit-N2 P1-1).
/// Approved/resolved states stay calm neutral ink; denied states use danger tint (never green).
public enum ThreadApprovalResolutionTone: Sendable, Equatable {
    case neutralResolved
    case dangerDenied

    public static func classify(resolutionLabel: String) -> ThreadApprovalResolutionTone {
        let lower = resolutionLabel.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if lower.contains("den")
            || lower.contains("reject")
            || lower.contains("declin")
            || lower.contains("cancel")
        {
            return .dangerDenied
        }
        return .neutralResolved
    }
}

/// Indented markdown bullet list item preserving nesting depth (`indentLevel == 0` is top-level).
public struct MarkdownListItem: Sendable, Equatable, Hashable {
    public let indentLevel: Int
    public let text: String

    public init(indentLevel: Int, text: String) {
        self.indentLevel = max(0, indentLevel)
        self.text = text
    }
}

/// Indented markdown ordered list item preserving both nesting depth and item number.
public struct MarkdownOrderedListItem: Sendable, Equatable, Hashable {
    public let indentLevel: Int
    public let number: Int
    public let text: String

    public init(indentLevel: Int, number: Int, text: String) {
        self.indentLevel = max(0, indentLevel)
        self.number = number
        self.text = text
    }
}

/// GFM table column alignment (`:---`, `:---:`, `---:`).
public enum MarkdownTableAlignment: Sendable, Equatable, Hashable {
    case leading
    case center
    case trailing
}

public enum MarkdownBlock: Identifiable, Sendable, Equatable {
    case heading(id: Int, level: Int, text: String)
    case paragraph(id: Int, text: String)
    case codeBlock(id: Int, language: String?, code: String)
    case bulletList(id: Int, items: [String])
    case blockquote(id: Int, text: String)
    case orderedList(id: Int, startIndex: Int, items: [String])
    case nestedBulletList(id: Int, items: [MarkdownListItem])
    case nestedOrderedList(id: Int, items: [MarkdownOrderedListItem])
    case table(id: Int, headers: [String], rows: [[String]])
    case details(id: Int, summary: String, body: String, initiallyOpen: Bool)
    case mathBlock(id: Int, latex: String)
    case horizontalRule(id: Int)

    public var id: Int {
        switch self {
        case .heading(let id, _, _),
             .paragraph(let id, _),
             .codeBlock(let id, _, _),
             .bulletList(let id, _),
             .blockquote(let id, _),
             .orderedList(let id, _, _),
             .nestedBulletList(let id, _),
             .nestedOrderedList(let id, _),
             .table(let id, _, _),
             .details(let id, _, _, _),
             .mathBlock(let id, _),
             .horizontalRule(let id):
            return id
        }
    }
}

/// Deterministic inline markdown token spans (`DESIGN.md §9`, Audit-N2 P0-2).
public enum MarkdownInlineSpan: Sendable, Equatable {
    case text(String)
    case bold(String)
    case italic(String)
    case boldItalic(String)
    case strikethrough(String)
    case inlineCode(String)
    case inlineMath(String)
    case link(label: String, urlString: String)
    case boldLink(label: String, urlString: String)
    case threadReference(label: String, urlString: String)
}
