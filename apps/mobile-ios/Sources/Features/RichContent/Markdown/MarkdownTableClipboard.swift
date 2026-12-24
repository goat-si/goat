import Foundation

/// A table's text for the clipboard, in the forms the web app copies (`apps/web/src/markdown-clipboard.ts`).
enum MarkdownTableClipboard {
    /// A pipe table. Cells without parsed spans are Markdown already and keep their markup.
    static func markdown(
        headers: [String], alignments: [MarkdownTableAlignment], rows: [[String]], spans: RustRichTableCellSpans?
    ) -> String {
        func line(_ cells: [String]) -> String { "| " + cells.joined(separator: " | ") + " |" }
        let header = headers.indices.map { column in
            markdownCell(headers[column], spans: spans?.headerSpans[safe: column], styles: spans?.headerStyles[safe: column])
        }
        let rule = headers.indices.map { column in
            switch alignments[safe: column] {
            case .center: ":---:"
            case .trailing: "---:"
            case .leading, nil: "---"
            }
        }
        let body = rows.enumerated().map { row, cells in
            line(headers.indices.map { column in
                markdownCell(
                    cells[safe: column] ?? "", spans: spans?.rowSpans[safe: row]?[safe: column],
                    styles: spans?.rowStyles[safe: row]?[safe: column]
                )
            })
        }
        return ([line(header), line(rule)] + body).joined(separator: "\n")
    }

    /// Comma-separated text as the cells read, one line per row.
    static func csv(headers: [String], rows: [[String]], spans: RustRichTableCellSpans?) -> String {
        func cell(_ source: String, _ parsed: [MarkdownInlineSpan]?) -> String {
            // A cell holds inline text only: "> 90%" is not a quote in it.
            let spans = MarkdownTableCellLineBreaks.normalized(parsed ?? RustRichMarkdownBridge.parseInlineSpansCached(source))
            return csvCell(RustRichMarkdownBridge.flattenedText(from: spans, fallback: ""))
        }
        let header = headers.indices.map { cell(headers[$0], spans?.headerSpans[safe: $0]) }
        let body = rows.enumerated().map { row, cells in
            headers.indices.map { column in
                cell(cells[safe: column] ?? "", spans?.rowSpans[safe: row]?[safe: column])
            }
        }
        return ([header] + body).map { $0.joined(separator: ",") }.joined(separator: "\n")
    }

    private static func csvCell(_ text: String) -> String {
        let value = text.split(whereSeparator: \.isWhitespace).joined(separator: " ")
        guard value.contains(where: { $0 == "\"" || $0 == "," }) else { return value }
        return "\"" + value.replacingOccurrences(of: "\"", with: "\"\"") + "\""
    }

    // MARK: - Markdown cells

    private static func markdownCell(_ source: String, spans: [MarkdownInlineSpan]?, styles: MarkdownSpanStyles?) -> String {
        let cell = spans.map { spans in
            spans.enumerated().map { markup(for: $1, style: styles?[$0] ?? 0) }.joined()
        } ?? InlineMarkScanner.strip(source)
        return escapingPipes(cell).replacingOccurrences(of: "\n", with: "<br>").trimmingCharacters(in: .whitespaces)
    }

    private static func markup(for span: MarkdownInlineSpan, style: UInt8) -> String {
        let isStruck = style & RustRichMarkdownStyle.strikethrough != 0
        func wrapped(_ text: String, bold: Bool = false, italic: Bool = false, struck: Bool = false) -> String {
            let mark = (struck ? "~~" : "") + (bold ? "**" : "") + (italic ? "*" : "")
            // Markers only count next to the text, so spaces at its ends go outside.
            let core = text.trimmingCharacters(in: .whitespaces)
            guard !mark.isEmpty, !core.isEmpty, let range = text.range(of: core) else { return text }
            return text[..<range.lowerBound] + mark + core + String(mark.reversed()) + text[range.upperBound...]
        }
        func link(_ label: String, _ url: String, bold: Bool = false) -> String {
            let text = style & RustRichMarkdownStyle.code != 0 ? code(label) : escaped(label)
            let target = url.contains(where: { $0 == "(" || $0 == ")" || $0 == " " }) ? "<\(url)>" : url
            return wrapped(
                "[\(text)](\(target))", bold: bold, italic: style & RustRichMarkdownStyle.emphasis != 0, struck: isStruck
            )
        }
        switch span {
        case .text(let text): return escaped(text)
        case .bold(let text): return wrapped(escaped(text), bold: true)
        case .italic(let text): return wrapped(escaped(text), italic: true)
        case .boldItalic(let text): return wrapped(escaped(text), bold: true, italic: true)
        case .strikethrough(let text):
            return wrapped(
                escaped(text), bold: style & RustRichMarkdownStyle.strong != 0,
                italic: style & RustRichMarkdownStyle.emphasis != 0, struck: true
            )
        case .inlineCode(let text): return wrapped(code(text), struck: isStruck)
        case .inlineMath(let tex): return "$\(tex)$"
        case .link(let label, let url), .threadReference(let label, let url): return link(label, url)
        case .boldLink(let label, let url): return link(label, url, bold: true)
        }
    }

    /// Code in one more backtick than its longest run of them.
    private static func code(_ text: String) -> String {
        var longest = 0, run = 0
        for character in text {
            run = character == "`" ? run + 1 : 0
            longest = max(longest, run)
        }
        let fence = String(repeating: "`", count: longest + 1)
        let pad = text.hasPrefix("`") || text.hasSuffix("`") ? " " : ""
        return fence + pad + text + pad + fence
    }

    /// Text whose characters would otherwise read as emphasis or code. An underscore inside a word never does.
    private static func escaped(_ text: String) -> String {
        guard text.contains(where: { "\\*_`".contains($0) }) else { return text }
        let characters = Array(text)
        var result = ""
        for (index, character) in characters.enumerated() {
            func isWord(_ position: Int) -> Bool {
                characters.indices.contains(position) && (characters[position].isLetter || characters[position].isNumber)
            }
            switch character {
            case "\\", "*", "`": result += "\\"
            case "_" where !(isWord(index - 1) && isWord(index + 1)): result += "\\"
            default: break
            }
            result.append(character)
        }
        return result
    }

    /// A pipe ends a cell even in code, unless a backslash is before it.
    private static func escapingPipes(_ text: String) -> String {
        guard text.contains("|") else { return text }
        var result = "", backslashes = 0
        for character in text {
            if character == "|", backslashes.isMultiple(of: 2) { result += "\\" }
            backslashes = character == "\\" ? backslashes + 1 : 0
            result.append(character)
        }
        return result
    }
}
