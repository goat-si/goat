import Foundation

/// Exact Swift port of RN `packages/goat2-client/src/shared/proposedPlanText.ts` (`proposedPlanTitle` &
/// `stripDisplayedPlanMarkdown`) plus actionable proposed-plan detection (`S2-14`).
public enum ThreadProposedPlanText {
    /// Extracts the first Markdown heading outside fenced code blocks and HTML comments.
    public static func title(from planMarkdown: String) -> String? {
        var fenceChar: Character?
        var fenceLen = 0
        var inComment = false
        let normalized = stripLeadingBOM(planMarkdown)
        for line in splitLines(normalized) {
            if let opener = parseFenceOpener(line) {
                if let activeChar = fenceChar {
                    if opener.char == activeChar && opener.length >= fenceLen
                        && opener.info.trimmingCharacters(in: .whitespaces).isEmpty {
                        fenceChar = nil
                        fenceLen = 0
                    }
                    continue
                }
                if !inComment && (opener.char != "`" || !opener.info.contains("`")) {
                    fenceChar = opener.char
                    fenceLen = opener.length
                    continue
                }
            }
            if fenceChar != nil { continue }
            if inComment || startsWithCommentOpener(line) {
                inComment = !line.contains("-->")
                continue
            }
            if let heading = headingText(line), !heading.isEmpty {
                return heading
            }
        }
        return nil
    }

    /// Strips the leading title heading (and optional `## Summary` heading right after it) so
    /// `ProposedPlanCard` renders the title once in its header and the body cleanly below.
    public static func stripDisplayedMarkdown(_ planMarkdown: String) -> String {
        let trimmedEnd = trimTrailingWhitespaceAndNewlines(stripLeadingBOM(planMarkdown))
        let lines = splitLines(trimmedEnd)
        var start = 0
        var commentStart = -1
        var preambleBlocks: [(start: Int, end: Int)] = []

        for line in lines {
            if commentStart < 0 && startsWithCommentOpener(line) {
                commentStart = start
            }
            if commentStart < 0
                && !line.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                && headingText(line) != "" {
                break
            }
            if commentStart >= 0, let endRange = line.range(of: "-->") {
                let trailing = String(line[endRange.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !preambleBlocks.isEmpty || !trailing.isEmpty {
                    preambleBlocks.append((start: commentStart, end: start + 1))
                }
                commentStart = -1
            }
            start += 1
        }

        let firstPreamble = preambleBlocks.first
        if start < lines.count, let heading = headingText(lines[start]), !heading.isEmpty {
            start += 1
        } else if let firstPreamble {
            return lines[firstPreamble.start...].joined(separator: "\n")
        }

        while start < lines.count && lines[start].trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            start += 1
        }
        if start < lines.count, let nextHeading = headingText(lines[start]), nextHeading.lowercased() == "summary" {
            start += 1
            while start < lines.count && lines[start].trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                start += 1
            }
        }

        let body = start < lines.count ? lines[start...].joined(separator: "\n") : ""
        guard firstPreamble != nil else { return body }
        let preamble = preambleBlocks.map { lines[$0.start..<$0.end].joined(separator: "\n") }.joined(separator: "\n")
        return body.isEmpty ? preamble : "\(preamble)\n\n\(body)"
    }

    private static func stripLeadingBOM(_ text: String) -> String {
        text.hasPrefix("\u{FEFF}") ? String(text.dropFirst()) : text
    }

    private static func trimTrailingWhitespaceAndNewlines(_ text: String) -> String {
        var result = text
        while let last = result.last, last.isWhitespace || last.isNewline {
            result.removeLast()
        }
        return result
    }

    private static func splitLines(_ text: String) -> [String] {
        text.replacingOccurrences(of: "\r\n", with: "\n")
            .split(separator: "\n", omittingEmptySubsequences: false)
            .map(String.init)
    }

    private static func startsWithCommentOpener(_ line: String) -> Bool {
        var idx = line.startIndex
        var spaces = 0
        while idx < line.endIndex && line[idx] == " " && spaces < 3 {
            idx = line.index(after: idx)
            spaces += 1
        }
        return line[idx...].hasPrefix("<!--")
    }

    private static func parseFenceOpener(_ line: String) -> (char: Character, length: Int, info: String)? {
        var idx = line.startIndex
        var spaces = 0
        while idx < line.endIndex && line[idx] == " " && spaces < 3 {
            idx = line.index(after: idx)
            spaces += 1
        }
        guard idx < line.endIndex else { return nil }
        let ch = line[idx]
        guard ch == "`" || ch == "~" else { return nil }
        var count = 0
        while idx < line.endIndex && line[idx] == ch {
            count += 1
            idx = line.index(after: idx)
        }
        guard count >= 3 else { return nil }
        return (ch, count, String(line[idx...]))
    }

    private static func headingText(_ line: String) -> String? {
        var idx = line.startIndex
        var spaces = 0
        while idx < line.endIndex && line[idx] == " " && spaces < 3 {
            idx = line.index(after: idx)
            spaces += 1
        }
        var hashes = 0
        while idx < line.endIndex && line[idx] == "#" {
            hashes += 1
            idx = line.index(after: idx)
        }
        guard (1...6).contains(hashes) else { return nil }
        if idx < line.endIndex && line[idx] != " " && line[idx] != "\t" {
            return nil
        }
        var rest = String(line[idx...]).trimmingCharacters(in: CharacterSet(charactersIn: " \t"))
        while rest.hasSuffix("#") {
            let withoutTrailingHashes = rest.drop(while: { _ in false })
            var trimmed = String(withoutTrailingHashes)
            while trimmed.hasSuffix("#") { trimmed.removeLast() }
            if trimmed.isEmpty || trimmed.hasSuffix(" ") || trimmed.hasSuffix("\t") {
                rest = trimmed.trimmingCharacters(in: CharacterSet(charactersIn: " \t"))
            } else {
                break
            }
        }
        return rest
    }
}

/// Detects whether a thread currently has an actionable proposed plan awaiting approval or revision (`S2-14`).
public enum ThreadProposedPlanDetector {
    /// Returns the newest pending proposed plan that has not been superseded by a later user turn.
    public static func actionableProposedPlan(
        in messages: [ThreadMessageItem],
        isRunSettled: Bool = true
    ) -> ThreadProposedPlanCard? {
        guard isRunSettled else { return nil }
        for message in messages.reversed() {
            if message.role == .user, case .queued = message.localTime {
                continue
            }
            if message.role == .user {
                return nil
            }
            if let plan = message.proposedPlan {
                return plan.isPending ? plan : nil
            }
        }
        return nil
    }

    public static func hasActionableProposedPlan(
        in messages: [ThreadMessageItem],
        isRunSettled: Bool = true
    ) -> Bool {
        actionableProposedPlan(in: messages, isRunSettled: isRunSettled) != nil
    }
}
