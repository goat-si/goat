import Foundation

/// Takes mark syntax out of parsed text and puts each mark into the style bits of the spans it covers.
enum InlineMarkSpans {
    static func applied(to spans: [RichMarkdownSpan]) -> [RichMarkdownSpan] {
        guard spans.contains(where: { InlineMarkScanner.mayContain(text($0.span)) || isMarkWord($0.span) }) else { return spans }
        // A label is one link to tap, so a mark inside it goes without its style.
        let spans = markingLinks(spans.map(cleaningLabel))
        // Code, formulas and links count as one blank byte: a mark can cover them but never starts or ends inside.
        var bytes: [UInt8] = []
        var starts: [Int] = []
        for span in spans {
            starts.append(bytes.count)
            if let prose = prose(span.span) { bytes.append(contentsOf: prose.utf8) } else { bytes.append(0) }
        }
        guard let pieces = InlineMarkScanner.pieces(String(decoding: bytes, as: UTF8.self)) else { return spans }

        var result: [RichMarkdownSpan] = []
        var next = 0
        for piece in pieces {
            while next < spans.count {
                let end = next + 1 < spans.count ? starts[next + 1] : bytes.count
                let low = max(piece.range.lowerBound, starts[next]), high = min(piece.range.upperBound, end)
                if low < high {
                    var part = spans[next]
                    if prose(part.span) != nil { part.span = replacing(part.span, with: String(decoding: bytes[low..<high], as: UTF8.self)) }
                    if let mark = piece.mark { part.style = (part.style & 0x0F) | mark.styleBits }
                    append(part, to: &result)
                }
                guard end <= piece.range.upperBound else { break }
                next += 1
            }
        }
        return result
    }

    private static func append(_ span: RichMarkdownSpan, to result: inout [RichMarkdownSpan]) {
        if case .text(let added) = span.span, let last = result.last, case .text(let before) = last.span, last.style == span.style {
            result[result.count - 1].span = .text(before + added)
        } else {
            result.append(span)
        }
    }

    private static func text(_ span: MarkdownInlineSpan) -> String {
        switch span {
        case .text(let value), .bold(let value), .italic(let value), .boldItalic(let value), .strikethrough(let value): value
        case .link(let label, _), .boldLink(let label, _), .threadReference(let label, _): label
        case .inlineMath(let tex): tex
        case .inlineCode: ""
        }
    }

    private static func prose(_ span: MarkdownInlineSpan) -> String? {
        switch span {
        case .text(let value), .bold(let value), .italic(let value), .boldItalic(let value), .strikethrough(let value): value
        case .inlineCode, .inlineMath, .link, .boldLink, .threadReference: nil
        }
    }

    private static func replacing(_ span: MarkdownInlineSpan, with value: String) -> MarkdownInlineSpan {
        switch span {
        case .bold: .bold(value)
        case .italic: .italic(value)
        case .boldItalic: .boldItalic(value)
        case .strikethrough: .strikethrough(value)
        default: .text(value)
        }
    }

    /// "Read :mark" before a link: the parser took `[label](url)` of a mark as a link.
    static func isMarkWord(_ span: MarkdownInlineSpan) -> Bool {
        guard let prose = prose(span) else { return false }
        return prose.hasSuffix(":mark") && !prose.hasSuffix("::mark")
    }

    /// Gives such a link its brackets back, so the mark covers it.
    private static func markingLinks(_ spans: [RichMarkdownSpan]) -> [RichMarkdownSpan] {
        var result: [RichMarkdownSpan] = []
        var isMarked = false
        for (index, span) in spans.enumerated() {
            let isLink = switch span.span {
            case .link, .boldLink, .threadReference: true
            default: false
            }
            if isMarked, !isLink { result.append(.text("]")); isMarked = false }
            result.append(span)
            if !isLink, isMarkWord(span.span), index + 1 < spans.count {
                switch spans[index + 1].span {
                case .link, .boldLink, .threadReference: result.append(.text("[")); isMarked = true
                default: break
                }
            }
        }
        if isMarked { result.append(.text("]")) }
        return result
    }

    /// Two dollar signs in two marks read as one formula with mark syntax inside. That one is text.
    private static func isMarkSyntax(_ tex: String) -> Bool {
        tex.contains(":mark[") || tex.contains("]{rank=") || tex.contains("]{tone=")
    }

    private static func cleaningLabel(_ span: RichMarkdownSpan) -> RichMarkdownSpan {
        var span = span
        switch span.span {
        case .inlineMath(let tex) where isMarkSyntax(tex): span.span = .text(InlineMarkScanner.guardingEscapes("$\(tex)$"))
        case .link(let label, let url): span.span = .link(label: InlineMarkScanner.strip(label), urlString: url)
        case .boldLink(let label, let url): span.span = .boldLink(label: InlineMarkScanner.strip(label), urlString: url)
        case .threadReference(let label, let url): span.span = .threadReference(label: InlineMarkScanner.strip(label), urlString: url)
        default: break
        }
        return span
    }
}

extension RustRichMarkdownTextDTO {
    /// Gives code and formulas the backslashes back that the parser did not get to see.
    func restoringEscapesInCode() -> RustRichMarkdownTextDTO {
        guard InlineMarkScanner.restoringEscapes(text) != text else { return self }
        var bytes = Array(text.utf8)
        for run in runs where run.kind == .code || run.kind == .inlineMath || run.kind == .displayMath {
            let range = min(max(0, run.byteStart), bytes.count)..<min(max(0, run.byteStart, run.byteEnd), bytes.count)
            bytes.replaceSubrange(range, with: InlineMarkScanner.restoringEscapes(String(decoding: bytes[range], as: UTF8.self)).utf8)
        }
        return .init(
            text: String(decoding: bytes, as: UTF8.self), runs: runs, links: links,
            mathRanges: mathRanges.map { .init(displayMode: $0.displayMode, tex: InlineMarkScanner.restoringEscapes($0.tex)) },
            sourceByteStart: sourceByteStart, sourceByteEnd: sourceByteEnd
        )
    }

    /// The Rust parser ends a bare URL at a space, so in `:mark[https://goat.si]{rank=1}` the link takes the end of the mark.
    /// This gives it back as text.
    func releasingMarkEndFromBareLinks() -> RustRichMarkdownTextDTO {
        guard text.contains(":mark["), runs.contains(where: { $0.linkIndex != nil }) else { return self }
        var links = links
        var changed: [RustRichMarkdownInlineRunDTO] = []
        for run in runs {
            guard run.kind == .text, let index = run.linkIndex, links.indices.contains(index) else { changed.append(run); continue }
            let label = RustRichMarkdownBridge.sliceUTF8(text, byteStart: run.byteStart, byteEnd: run.byteEnd)
            let href = links[index].href
            guard href == label || href == "http://" + label, let end = Self.unmatchedBracket(in: label), end > 0 else {
                changed.append(run)
                continue
            }
            let shorter = String(decoding: Array(href.utf8).dropLast(label.utf8.count - end), as: UTF8.self)
            links.append(.init(href: shorter, target: RustRichMarkdownBridge.classifyMarkdownLink(shorter)))
            changed.append(.init(
                kind: .text, style: run.style, linkIndex: links.count - 1, imageIndex: nil, mathIndex: nil,
                byteStart: run.byteStart, byteEnd: run.byteStart + end
            ))
            changed.append(.init(
                kind: .text, style: run.style, linkIndex: nil, imageIndex: nil, mathIndex: nil,
                byteStart: run.byteStart + end, byteEnd: run.byteEnd
            ))
        }
        return .init(
            text: text, runs: changed, links: links, mathRanges: mathRanges,
            sourceByteStart: sourceByteStart, sourceByteEnd: sourceByteEnd
        )
    }

    private static func unmatchedBracket(in label: String) -> Int? {
        var depth = 0
        for (offset, byte) in label.utf8.enumerated() {
            if byte == 0x5B { depth += 1 }
            if byte == 0x5D {
                if depth == 0 { return offset }
                depth -= 1
            }
        }
        return nil
    }
}

extension [MarkdownBlock] {
    /// The blocks of a reply that is still being written, without the start of a mark at its end (InlineMarkScanner.live). Only
    /// the last block of the reply can hold one: a colon before a table is there to stay. So is all of a block that has ended.
    func holdingBackMarks(in source: String) -> [MarkdownBlock] {
        func live(_ text: String) -> String { InlineMarkScanner.live(text) }
        let written = source.utf8.reversed().drop { $0 == 0x20 || (0x09...0x0D).contains($0) }
        let isAfterBlankLine = source.utf8.suffix(source.utf8.count - written.count).count { $0 == 0x0A } > 1
        guard let last, !isAfterBlankLine else { return self }
        let shown: MarkdownBlock
        switch last {
        case .heading(let id, let level, let text): shown = .heading(id: id, level: level, text: live(text))
        case .paragraph(let id, let text): shown = .paragraph(id: id, text: live(text))
        case .blockquote(let id, let text): shown = .blockquote(id: id, text: live(text))
        case .bulletList(let id, let items): shown = .bulletList(id: id, items: items.dropLast() + items.suffix(1).map(live))
        case .orderedList(let id, let start, let items):
            shown = .orderedList(id: id, startIndex: start, items: items.dropLast() + items.suffix(1).map(live))
        case .nestedBulletList(let id, let items):
            shown = .nestedBulletList(id: id, items: items.dropLast() + items.suffix(1).map { .init(indentLevel: $0.indentLevel, text: live($0.text)) })
        case .nestedOrderedList(let id, let items):
            shown = .nestedOrderedList(id: id, items: items.dropLast() + items.suffix(1).map { .init(indentLevel: $0.indentLevel, number: $0.number, text: live($0.text)) })
        case .table(let id, let headers, let rows):
            guard written.first != 0x7C, let row = rows.last, let cell = row.lastIndex(where: { !$0.isEmpty }) else { return self }
            var cells = row
            cells[cell] = live(cells[cell])
            shown = .table(id: id, headers: headers, rows: rows.dropLast() + [cells])
        case .details(let id, let summary, let body, let isOpen):
            if source.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().hasSuffix("</details>") { return self }
            shown = .details(id: id, summary: summary, body: live(body), initiallyOpen: isOpen)
        case .codeBlock, .mathBlock, .horizontalRule: return self
        }
        return dropLast() + [shown]
    }
}
