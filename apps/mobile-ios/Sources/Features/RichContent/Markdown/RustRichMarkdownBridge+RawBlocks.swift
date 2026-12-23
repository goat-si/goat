import Foundation

extension RustRichMarkdownBridge {
    /// Projects a Rust `RustRichMarkdownDocumentDTO` into standalone `[MarkdownBlock]` values that
    /// preserve raw inline Markdown syntax, `<details>` bodies, table cell markup, and soft/hard
    /// breaks for callers that render `blocks:` without `RustRichMarkdownParsedDocument` side-tables.
    public static func projectRawSourceBlocks(
        document: RustRichMarkdownDocumentDTO,
        startingBlockID: Int = 0,
        preserveSoftBreaks: Bool = true
    ) -> (blocks: [MarkdownBlock], alignmentsByBlockID: [Int: [MarkdownTableAlignment]]) {
        var blocks: [MarkdownBlock] = []
        var alignmentsByBlockID: [Int: [MarkdownTableAlignment]] = [:]
        var nextID = startingBlockID
        let source = document.sourceMarkdown

        for block in document.blocks where !block.nodes.isEmpty {
            let root = block.nodes[0]
            let blockID = nextID
            let rawNodeSlice: String? = source.flatMap { src in
                guard let s = root.sourceByteStart, let e = root.sourceByteEnd, s < e else { return nil }
                return sliceUTF8(src, byteStart: s, byteEnd: e)
            }

            switch root.kind {
            case .paragraph(let text):
                let raw = rawNodeSlice.map { $0.replacingOccurrences(of: "\r\n", with: "\n") } ?? text.text
                let trimmed = raw.trimmingCharacters(in: .newlines)
                blocks.append(.paragraph(id: blockID, text: joinRawParagraphSoftBreaks(trimmed, preserveSoftBreaks: preserveSoftBreaks)))
                nextID += 1

            case .heading(let level, let text):
                let content = rawNodeSlice.map(stripRawHeadingMarkers) ?? text.text
                blocks.append(.heading(id: blockID, level: max(1, min(6, level)), text: content))
                nextID += 1

            case .codeBlock(let language, let code, _):
                blocks.append(.codeBlock(id: blockID, language: language, code: code))
                nextID += 1

            case .blockQuote:
                let content = rawNodeSlice.map(stripRawBlockquoteMarkers)
                    ?? flattenedText(
                        from: quotedSpans(nodes: block.nodes, ancestorIndex: 0, preserveSoftBreaks: preserveSoftBreaks).spans,
                        fallback: ""
                    )
                blocks.append(.blockquote(id: blockID, text: content))
                nextID += 1

            case .listBlock(let ordered, let start):
                let items = collectRawListItems(
                    nodes: block.nodes, listIndex: 0, ordered: ordered, start: max(0, start),
                    indentLevel: 0, sourceMarkdown: source, preserveSoftBreaks: preserveSoftBreaks
                )
                guard !items.isEmpty else { continue }
                let hasNested = items.contains { $0.indentLevel > 0 }
                if ordered {
                    blocks.append(hasNested
                        ? .nestedOrderedList(id: blockID, items: items.map { MarkdownOrderedListItem(indentLevel: $0.indentLevel, number: $0.number, text: $0.text) })
                        : .orderedList(id: blockID, startIndex: max(0, start), items: items.map(\.text)))
                } else {
                    blocks.append(hasNested
                        ? .nestedBulletList(id: blockID, items: items.map { MarkdownListItem(indentLevel: $0.indentLevel, text: $0.text) })
                        : .bulletList(id: blockID, items: items.map(\.text)))
                }
                nextID += 1

            case .listItem:
                continue

            case .table(let alignments, let header, let rows):
                let headerStrings = header.map { rawTableCellText($0, sourceMarkdown: source) }
                let rowStrings = rows.map { row in row.map { rawTableCellText($0, sourceMarkdown: source) } }
                blocks.append(.table(id: blockID, headers: headerStrings, rows: rowStrings))
                alignmentsByBlockID[blockID] = alignments
                nextID += 1

            case .thematicBreak:
                blocks.append(.horizontalRule(id: blockID))
                nextID += 1

            case .mathBlock(let tex):
                blocks.append(.mathBlock(id: blockID, latex: tex))
                nextID += 1

            case .details(let summary, _, let open):
                let body = rawNodeSlice.map(extractRawDetailsBody) ?? ""
                blocks.append(.details(id: blockID, summary: summary, body: body, initiallyOpen: open))
                nextID += 1
            }
        }
        return (blocks, alignmentsByBlockID)
    }

    private static func joinRawParagraphSoftBreaks(_ text: String, preserveSoftBreaks: Bool) -> String {
        guard !preserveSoftBreaks, text.contains("\n") else { return text }
        let lines = text.components(separatedBy: "\n")
        guard lines.count > 1 else { return text }
        var out = lines[0]
        for i in 1..<lines.count {
            let hardBreak = lines[i - 1].hasSuffix("  ") || lines[i - 1].hasSuffix("\\")
            out += (hardBreak ? "\n" : " ") + lines[i].drop(while: { $0 == " " || $0 == "\t" })
        }
        return out
    }

    private static func stripRawHeadingMarkers(_ raw: String) -> String {
        let firstLine = raw.replacingOccurrences(of: "\r\n", with: "\n")
            .components(separatedBy: "\n").first?.trimmingCharacters(in: .whitespaces) ?? ""
        if firstLine.hasPrefix("#") {
            let hashes = firstLine.prefix { $0 == "#" }
            let rest = firstLine.dropFirst(hashes.count)
            if rest.isEmpty || rest.hasPrefix(" ") || rest.hasPrefix("\t") {
                var body = String(rest).trimmingCharacters(in: .whitespaces)
                if body.hasSuffix("#") {
                    let withoutTrailing = body.reversed().drop(while: { $0 == "#" }).reversed()
                    if withoutTrailing.isEmpty || withoutTrailing.last == " " || withoutTrailing.last == "\t" {
                        body = String(withoutTrailing).trimmingCharacters(in: .whitespaces)
                    }
                }
                return body
            }
        }
        return firstLine
    }

    private static func stripRawBlockquoteMarkers(_ raw: String) -> String {
        raw.replacingOccurrences(of: "\r\n", with: "\n")
            .trimmingCharacters(in: .newlines)
            .components(separatedBy: "\n")
            .map { line -> String in
                let trimmed = line.trimmingCharacters(in: .whitespaces)
                guard trimmed.hasPrefix(">") else { return line }
                let after = trimmed.dropFirst()
                return String(after.hasPrefix(" ") ? after.dropFirst() : after)
            }
            .joined(separator: "\n")
    }

    private static func rawTableCellText(_ cell: RustRichMarkdownTextDTO, sourceMarkdown: String?) -> String {
        guard let src = sourceMarkdown, let s = cell.sourceByteStart, let e = cell.sourceByteEnd, s < e else {
            return cell.text
        }
        let raw = sliceUTF8(src, byteStart: s, byteEnd: e).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty else { return cell.text }
        return unescapePipesOutsideBackticks(raw)
    }

    private static func unescapePipesOutsideBackticks(_ text: String) -> String {
        guard text.contains("\\|") else { return text }
        let chars = Array(text)
        var out = ""
        out.reserveCapacity(chars.count)
        var i = 0, openTicks = 0
        while i < chars.count {
            if chars[i] == "`" {
                var run = 0; while i + run < chars.count, chars[i + run] == "`" { run += 1 }
                openTicks = openTicks == 0 ? run : (run == openTicks ? 0 : openTicks)
                out.append(contentsOf: chars[i..<(i + run)]); i += run
            } else if openTicks == 0, chars[i] == "\\", i + 1 < chars.count, chars[i + 1] == "|" {
                out.append("|"); i += 2
            } else {
                out.append(chars[i]); i += 1
            }
        }
        return out
    }

    private static func extractRawDetailsBody(_ raw: String) -> String {
        var inner = raw.replacingOccurrences(of: "\r\n", with: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        if let openEnd = inner.range(of: #"(?is)^<details\b[^>]*>"#, options: .regularExpression) { inner.removeSubrange(openEnd) }
        if let closeRange = inner.range(of: #"(?is)</details>\s*$"#, options: .regularExpression) { inner.removeSubrange(closeRange) }
        // A summary after the first inner fold opens belongs to that fold.
        let innerFold = inner.range(of: #"(?is)<details\b[^>]*>"#, options: .regularExpression)
        if let sumOpen = inner.range(of: #"(?is)<summary\b[^>]*>"#, options: .regularExpression),
           sumOpen.lowerBound < (innerFold?.lowerBound ?? inner.endIndex),
           let sumClose = inner.range(of: #"(?is)</summary>"#, options: .regularExpression, range: sumOpen.upperBound..<inner.endIndex)
        {
            inner.removeSubrange(sumOpen.lowerBound..<sumClose.upperBound)
        }
        return inner.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func collectRawListItems(
        nodes: [RustRichMarkdownBlockNodeDTO],
        listIndex: Int,
        ordered: Bool,
        start: Int,
        indentLevel: Int,
        sourceMarkdown: String?,
        preserveSoftBreaks: Bool
    ) -> [(indentLevel: Int, number: Int, text: String)] {
        var result: [(indentLevel: Int, number: Int, text: String)] = []
        var nextNumber = start
        for idx in (listIndex + 1)..<nodes.count where nodes[idx].parent == listIndex {
            guard case .listItem(let taskChecked) = nodes[idx].kind else { continue }
            var nestedSublists: [(Int, Bool, Int)] = []
            var rawParts: [String] = []
            for childIdx in (idx + 1)..<nodes.count where nodes[childIdx].parent == idx {
                if case .listBlock(let childOrdered, let childStart) = nodes[childIdx].kind {
                    nestedSublists.append((childIdx, childOrdered, max(0, childStart)))
                } else if let src = sourceMarkdown, let s = nodes[childIdx].sourceByteStart, let e = nodes[childIdx].sourceByteEnd, s < e {
                    let raw = sliceUTF8(src, byteStart: s, byteEnd: e)
                        .replacingOccurrences(of: "\r\n", with: "\n")
                        .trimmingCharacters(in: .whitespacesAndNewlines)
                    if !raw.isEmpty { rawParts.append(joinRawParagraphSoftBreaks(raw, preserveSoftBreaks: preserveSoftBreaks)) }
                } else {
                    let spans = inlineFallback(for: nodes[childIdx].kind, preserveSoftBreaks: preserveSoftBreaks).spans
                    let text = flattenedText(from: spans, fallback: "")
                    if !text.isEmpty { rawParts.append(text) }
                }
            }
            var itemText = rawParts.joined(separator: "\n")
            if let taskChecked, !itemText.hasPrefix("☑ "), !itemText.hasPrefix("☐ "), !itemText.hasPrefix("[") {
                itemText = (taskChecked ? "☑ " : "☐ ") + itemText
            }
            let currentNumber = ordered ? nextNumber : 0
            nextNumber += 1
            result.append((indentLevel: indentLevel, number: currentNumber, text: itemText))
            for (subIdx, subOrdered, subStart) in nestedSublists {
                result.append(contentsOf: collectRawListItems(
                    nodes: nodes, listIndex: subIdx, ordered: subOrdered, start: subStart,
                    indentLevel: indentLevel + 1, sourceMarkdown: sourceMarkdown, preserveSoftBreaks: preserveSoftBreaks
                ))
            }
        }
        return result
    }
}
