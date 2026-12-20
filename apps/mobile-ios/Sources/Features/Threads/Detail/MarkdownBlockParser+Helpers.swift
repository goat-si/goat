import Foundation

extension MarkdownBlockParser {
    /// A paragraph's lines: kept apart, or joined with a space except after a hard break (two trailing spaces or a backslash).
    static func joinParagraph(_ lines: [String], preserveSoftBreaks: Bool) -> String {
        guard !preserveSoftBreaks, lines.count > 1 else { return lines.joined(separator: "\n") }
        var text = ""
        for (index, line) in lines.enumerated() {
            if index == 0 { text = line; continue }
            let previous = lines[index - 1]
            let hardBreak = previous.hasSuffix("  ") || previous.hasSuffix("\\")
            text += (hardBreak ? "\n" : " ") + line.drop(while: { $0 == " " || $0 == "\t" })
        }
        return text
    }

    // MARK: - Block Line Classifiers

    internal static func parseOpeningFence(_ rawLine: String) -> (char: Character, length: Int, language: String?)? {
        guard let opener = FenceOpenerScan.parse(rawLine, indent: .threeSpaces, forbidden: "\n") else { return nil }
        let info = opener.info.trimmingCharacters(in: .whitespaces)
        if opener.hasInvalidBacktickInfo { return nil }
        return (opener.marker, opener.length, info.isEmpty ? nil : info)
    }

    internal static func isClosingFence(_ line: String, char: Character, minLength: Int) -> Bool {
        guard let fence = FenceOpenerScan.parse(line, indent: .threeSpaces) else { return false }
        return fence.closes(marker: char, length: minLength)
    }

    static func parseATXHeading(_ trimmed: String) -> (level: Int, text: String)? {
        guard trimmed.hasPrefix("#") else { return nil }
        let hashes = trimmed.prefix { $0 == "#" }
        guard hashes.count >= 1 && hashes.count <= 6 else { return nil }
        let rest = trimmed.dropFirst(hashes.count)
        guard rest.hasPrefix(" ") else { return nil }
        let text = String(rest.dropFirst()).trimmingCharacters(in: .whitespaces)
        return (hashes.count, text)
    }

    static func isHorizontalRule(_ trimmed: String) -> Bool {
        guard trimmed.count >= 3 else { return false }
        let nonSpace = trimmed.filter { $0 != " " && $0 != "\t" }
        guard nonSpace.count >= 3, let marker = nonSpace.first else { return false }
        guard marker == "-" || marker == "*" || marker == "_" else { return false }
        return nonSpace.allSatisfy { $0 == marker }
    }

    static func leadingIndentCount(_ rawLine: String) -> (spaces: Int, contentStart: String.Index) {
        var spaces = 0
        var idx = rawLine.startIndex
        while idx < rawLine.endIndex {
            let c = rawLine[idx]
            if c == " " {
                spaces += 1
                idx = rawLine.index(after: idx)
            } else if c == "\t" {
                spaces += 2
                idx = rawLine.index(after: idx)
            } else {
                break
            }
        }
        return (spaces, idx)
    }

    static func parseBulletListItem(_ rawLine: String) -> MarkdownListItem? {
        let (leadingSpaces, idx) = leadingIndentCount(rawLine)
        let rest = rawLine[idx...]
        guard rest.hasPrefix("- ") || rest.hasPrefix("* ") || rest.hasPrefix("+ ") else {
            return nil
        }
        let text = String(rest.dropFirst(2)).trimmingCharacters(in: .whitespaces)
        return MarkdownListItem(indentLevel: leadingSpaces / 2, text: text)
    }

    static func parseOrderedListItem(_ rawLine: String) -> MarkdownOrderedListItem? {
        let (leadingSpaces, idx) = leadingIndentCount(rawLine)
        let rest = rawLine[idx...]
        let digits = rest.prefix { $0.isNumber }
        guard !digits.isEmpty, digits.count <= 9, let num = Int(digits) else { return nil }
        let afterDigits = rest.dropFirst(digits.count)
        guard afterDigits.hasPrefix(". ") else { return nil }
        let text = String(afterDigits.dropFirst(2)).trimmingCharacters(in: .whitespaces)
        return MarkdownOrderedListItem(indentLevel: leadingSpaces / 2, number: num, text: text)
    }

    static func isDetailsOpenLine(_ trimmed: String) -> Bool {
        let lower = trimmed.lowercased()
        return lower.hasPrefix("<details>") || lower.hasPrefix("<details ")
    }

    static func isDisplayMathStartLine(_ trimmed: String) -> Bool {
        trimmed.hasPrefix("$$") || trimmed.hasPrefix("\\[")
    }

    static func parseDetailsBlock(
        lines: [String],
        startIndex: Int
    ) -> (summary: String, body: String, initiallyOpen: Bool, nextIndex: Int)? {
        let firstTrimmed = lines[startIndex].trimmingCharacters(in: .whitespaces)
        guard isDetailsOpenLine(firstTrimmed) else { return nil }
        guard let openTagEnd = firstTrimmed.firstIndex(of: ">") else { return nil }
        let openTag = String(firstTrimmed[...openTagEnd]).lowercased()
        let initiallyOpen = openTag.contains(" open")

        var collected: [String] = []
        let afterOpen = String(firstTrimmed[firstTrimmed.index(after: openTagEnd)...])
        if !afterOpen.isEmpty {
            collected.append(afterOpen)
        }

        var depth = 1
        var cursor = startIndex + 1
        // Handle single-line `<details><summary>...</summary>...</details>`
        if afterOpen.lowercased().contains("</details>") {
            depth = 0
        }
        while depth > 0, cursor < lines.count {
            let line = lines[cursor]
            let lower = line.lowercased()
            if lower.contains("<details>") || lower.contains("<details ") {
                depth += 1
            }
            if lower.contains("</details>") {
                depth -= 1
                if depth == 0 {
                    if let closeRange = line.range(of: "</details>", options: .caseInsensitive) {
                        let prefix = String(line[..<closeRange.lowerBound])
                        if !prefix.trimmingCharacters(in: .whitespaces).isEmpty {
                            collected.append(prefix)
                        }
                    }
                    cursor += 1
                    break
                }
            }
            collected.append(line)
            cursor += 1
        }
        guard depth == 0 else { return nil }

        var rawInner = collected.joined(separator: "\n")
        if let closeRange = rawInner.range(of: "</details>", options: .caseInsensitive) {
            rawInner = String(rawInner[..<closeRange.lowerBound])
        }

        var summary = "Details"
        if let sumOpen = rawInner.range(of: #"(?is)<summary\b[^>]*>"#, options: .regularExpression),
           let sumClose = rawInner.range(of: #"(?is)</summary>"#, options: .regularExpression, range: sumOpen.upperBound..<rawInner.endIndex)
        {
            let extracted = String(rawInner[sumOpen.upperBound..<sumClose.lowerBound])
                .trimmingCharacters(in: .whitespacesAndNewlines)
            if !extracted.isEmpty {
                summary = extracted
            }
            rawInner.removeSubrange(sumOpen.lowerBound..<sumClose.upperBound)
        }
        let body = rawInner.trimmingCharacters(in: .whitespacesAndNewlines)
        return (summary, body, initiallyOpen, cursor)
    }

    static func parseDisplayMathBlock(
        lines: [String],
        startIndex: Int
    ) -> (latex: String, nextIndex: Int)? {
        let trimmed = lines[startIndex].trimmingCharacters(in: .whitespaces)
        let (opener, closer): (String, String)
        if trimmed.hasPrefix("$$") {
            (opener, closer) = ("$$", "$$")
        } else if trimmed.hasPrefix("\\[") {
            (opener, closer) = ("\\[", "\\]")
        } else {
            return nil
        }

        let afterOpener = String(trimmed.dropFirst(opener.count))
        if let closeRange = afterOpener.range(of: closer), closeRange.lowerBound > afterOpener.startIndex {
            let latex = String(afterOpener[..<closeRange.lowerBound]).trimmingCharacters(in: .whitespacesAndNewlines)
            guard !latex.isEmpty else { return nil }
            return (latex, startIndex + 1)
        }

        var bodyLines: [String] = []
        let firstRemainder = afterOpener.trimmingCharacters(in: .whitespaces)
        if !firstRemainder.isEmpty {
            bodyLines.append(firstRemainder)
        }
        var cursor = startIndex + 1
        while cursor < lines.count {
            let line = lines[cursor]
            let lineTrimmed = line.trimmingCharacters(in: .whitespaces)
            if lineTrimmed.hasSuffix(closer) {
                let prefix = String(lineTrimmed.dropLast(closer.count)).trimmingCharacters(in: .whitespaces)
                if !prefix.isEmpty {
                    bodyLines.append(prefix)
                }
                let latex = bodyLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
                guard !latex.isEmpty else { return nil }
                return (latex, cursor + 1)
            }
            bodyLines.append(line)
            cursor += 1
        }
        return nil
    }

    /// Extracts GFM column alignments (`:---`, `:---:`, `---:`) for every valid emitted `.table` block in `source`,
    /// in document order, reusing `parseWithTableAlignments` so `<details>` bodies, fenced code blocks, and
    /// budget-exceeded tables never cause off-by-one alignment shifts (`C-Gate P1`).
    public static func parseTableAlignments(in source: String) -> [[MarkdownTableAlignment]] {
        guard source.contains("|") else { return [] }
        let parsed = parseWithTableAlignments(source)
        return parsed.blocks.compactMap { block in
            guard case .table(let id, _, _) = block else { return nil }
            return parsed.alignmentsByBlockID[id]
        }
    }

    static func parseTableHeader(headerLine: String, delimiterLine: String) -> [String]? {
        parseTableHeaderWithAlignments(headerLine: headerLine, delimiterLine: delimiterLine)?.headers
    }

    static func parseTableHeaderWithAlignments(
        headerLine: String,
        delimiterLine: String
    ) -> (headers: [String], alignments: [MarkdownTableAlignment])? {
        let headerTrimmed = headerLine.trimmingCharacters(in: .whitespaces)
        let delimTrimmed = delimiterLine.trimmingCharacters(in: .whitespaces)
        guard headerTrimmed.contains("|"), delimTrimmed.contains("|") else { return nil }
        let headers = splitTableRow(headerTrimmed)
        let delims = splitTableRow(delimTrimmed)
        guard !headers.isEmpty, headers.count == delims.count else { return nil }
        var alignments: [MarkdownTableAlignment] = []
        alignments.reserveCapacity(delims.count)
        for cell in delims {
            var s = cell.trimmingCharacters(in: .whitespaces)
            let hasLeadingColon = s.hasPrefix(":")
            let hasTrailingColon = s.hasSuffix(":")
            if hasLeadingColon { s = String(s.dropFirst()) }
            if hasTrailingColon { s = String(s.dropLast()) }
            guard s.count >= 1 && s.allSatisfy({ $0 == "-" }) else {
                return nil
            }
            if hasLeadingColon && hasTrailingColon {
                alignments.append(.center)
            } else if hasTrailingColon {
                alignments.append(.trailing)
            } else {
                alignments.append(.leading)
            }
        }
        return (headers, alignments)
    }

    /// Splits a GFM table row on unescaped `|` while preserving `\|` AND ignoring `|` inside
    /// inline backtick code spans such as `` `string | number` `` (`P0-05`).
    static func splitTableRow(_ trimmedLine: String) -> [String] {
        var chars = Array(trimmedLine)
        if chars.first == "|" {
            chars.removeFirst()
        }
        if chars.last == "|" {
            var backslashes = 0
            var k = chars.count - 2
            while k >= 0 && chars[k] == "\\" {
                backslashes += 1
                k -= 1
            }
            if backslashes % 2 == 0 {
                chars.removeLast()
            }
        }

        var cells: [String] = []
        var current = ""
        var i = 0
        var openBacktickRun = 0
        while i < chars.count {
            if chars[i] == "`" {
                var run = 0
                while i + run < chars.count, chars[i + run] == "`" {
                    run += 1
                }
                if openBacktickRun == 0 {
                    openBacktickRun = run
                } else if run == openBacktickRun {
                    openBacktickRun = 0
                }
                current.append(contentsOf: chars[i..<(i + run)])
                i += run
            } else if openBacktickRun == 0, chars[i] == "\\", i + 1 < chars.count, chars[i + 1] == "|" {
                current.append("|")
                i += 2
            } else if openBacktickRun == 0, chars[i] == "|" {
                cells.append(current.trimmingCharacters(in: .whitespaces))
                current.removeAll(keepingCapacity: true)
                i += 1
            } else {
                current.append(chars[i])
                i += 1
            }
        }
        cells.append(current.trimmingCharacters(in: .whitespaces))
        return cells
    }
}
