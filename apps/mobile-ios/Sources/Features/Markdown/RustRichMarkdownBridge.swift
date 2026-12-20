import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

private final class RustMarkdownLRUCache<Key: Hashable & Sendable, Value: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private let capacity: Int
    private var storage: [Key: (value: Value, stamp: UInt64)] = [:]
    private var clock: UInt64 = 0

    init(capacity: Int) {
        self.capacity = max(16, capacity)
    }

    func get(_ key: Key) -> Value? {
        lock.withLock {
            guard let entry = storage[key] else { return nil }
            clock &+= 1
            storage[key] = (entry.value, clock)
            return entry.value
        }
    }

    func set(_ key: Key, value: Value) {
        lock.withLock {
            clock &+= 1
            storage[key] = (value, clock)
            if storage.count > capacity, let victim = storage.min(by: { $0.value.stamp < $1.value.stamp })?.key {
                storage.removeValue(forKey: victim)
            }
        }
    }

    func clear() {
        lock.withLock {
            storage.removeAll()
            clock = 0
        }
    }
}

/// Canonical bridge to Rust `markdown_ffi` (`LANE-RS-7`: `parse_rich_markdown_with_options`,
/// `default_rich_markdown_options`, and `StreamingMarkdownSession`).
public enum RustRichMarkdownBridge {
    private struct DocCacheKey: Hashable, Sendable {
        let markdown: String
        let preserveSoftBreaks: Bool
    }

    private struct InlineCacheKey: Hashable, Sendable {
        let source: String
        let preserveSoftBreaks: Bool
    }

    private static let documentCache = RustMarkdownLRUCache<DocCacheKey, RustRichMarkdownParsedDocument>(capacity: 96)
    private static let inlineCache = RustMarkdownLRUCache<InlineCacheKey, [MarkdownInlineSpan]>(capacity: 256)

    public static func trimMemory() {
        documentCache.clear()
        inlineCache.clear()
    }

    public static func parseDocumentCached(
        _ markdown: String,
        preserveSoftBreaks: Bool = true
    ) -> RustRichMarkdownParsedDocument {
        guard !markdown.isEmpty else { return .empty }
        let key = DocCacheKey(markdown: markdown, preserveSoftBreaks: preserveSoftBreaks)
        if let cached = documentCache.get(key) {
            return cached
        }
        let parsed = parseDocumentUncached(markdown, preserveSoftBreaks: preserveSoftBreaks)
        documentCache.set(key, value: parsed)
        return parsed
    }

    public static func parseInlineSpansCached(
        _ source: String,
        preserveSoftBreaks: Bool = true
    ) -> [MarkdownInlineSpan] {
        guard !source.isEmpty else { return [] }
        let key = InlineCacheKey(source: source, preserveSoftBreaks: preserveSoftBreaks)
        if let cached = inlineCache.get(key) {
            return cached
        }
        let spans = parseInlineSpansUncached(source, preserveSoftBreaks: preserveSoftBreaks)
        inlineCache.set(key, value: spans)
        return spans
    }

    private static func parseDocumentUncached(
        _ markdown: String,
        preserveSoftBreaks: Bool
    ) -> RustRichMarkdownParsedDocument {
        #if canImport(GoatClientCore)
        let options = GoatClientCore.defaultRichMarkdownOptions()
        if let ffiDoc = try? GoatClientCore.parseRichMarkdownWithOptions(text: markdown, options: options) {
            let dto = mapFFIDocument(ffiDoc, sourceMarkdown: markdown)
            return project(document: dto, preserveSoftBreaks: preserveSoftBreaks)
        }
        #endif
        let withAlignments = MarkdownBlockParser.parseWithTableAlignments(
            markdown,
            preserveSoftBreaks: preserveSoftBreaks
        )
        return RustRichMarkdownParsedDocument(
            blocks: withAlignments.blocks,
            tableAlignmentsByBlockID: withAlignments.alignmentsByBlockID,
            inlineSpansByBlockID: [:],
            listItemSpansByBlockID: [:],
            listItemMarkersByBlockID: [:],
            tableCellSpansByBlockID: [:],
            detailsChildBlocksByBlockID: [:],
            blockquoteAlertByBlockID: [:],
            trailingFenceOpen: ThreadRichFenceRoute.endsInsideOpenFence(markdown)
        )
    }

    private static func parseInlineSpansUncached(
        _ source: String,
        preserveSoftBreaks: Bool
    ) -> [MarkdownInlineSpan] {
        #if canImport(GoatClientCore)
        let options = FfiRichMarkdownOptions(
            maskFrontmatter: false,
            enableDetails: false,
            enableMath: true,
            enableGithubAlerts: false
        )
        if let ffiDoc = try? GoatClientCore.parseRichMarkdownWithOptions(text: source, options: options),
           !ffiDoc.blocks.isEmpty
        {
            var combined: [MarkdownInlineSpan] = []
            var allParagraphs = true
            for block in ffiDoc.blocks {
                guard block.nodes.count == 1,
                      case .paragraph(text: let richText) = block.nodes[0].kind
                else {
                    allParagraphs = false
                    break
                }
                if !combined.isEmpty {
                    combined.append(.text("\n\n"))
                }
                combined.append(contentsOf: convertInlineText(mapFFIText(richText), preserveSoftBreaks: preserveSoftBreaks))
            }
            if allParagraphs {
                return combined
            }
        }
        #endif
        return InlineMarkdownParser.parseCached(source)
    }

    // MARK: - Pure DTO -> Swift AST Projection (Shared by iOS & macOS Tests)

    public static func project(
        document: RustRichMarkdownDocumentDTO,
        preserveSoftBreaks: Bool
    ) -> RustRichMarkdownParsedDocument {
        var nextSyntheticID = max(1, (document.blocks.map(\.id).max() ?? 0) + 1)
        var blocks: [MarkdownBlock] = []
        var tableAlignmentsByBlockID: [Int: [MarkdownTableAlignment]] = [:]
        var inlineSpansByBlockID: [Int: [MarkdownInlineSpan]] = [:]
        var listItemSpansByBlockID: [Int: [[MarkdownInlineSpan]]] = [:]
        var listItemMarkersByBlockID: [Int: [String]] = [:]
        var tableCellSpansByBlockID: [Int: RustRichTableCellSpans] = [:]
        var detailsChildBlocksByBlockID: [Int: [MarkdownBlock]] = [:]
        var blockquoteAlertByBlockID: [Int: RustGithubAlertKind] = [:]
        var trailingFenceOpen = false

        for (blockIdx, block) in document.blocks.enumerated() {
            guard !block.nodes.isEmpty else { continue }
            let isLast = blockIdx == document.blocks.count - 1
            if let projected = projectSubtree(
                nodes: block.nodes,
                rootIndex: 0,
                blockID: block.id,
                sourceMarkdown: document.sourceMarkdown,
                preserveSoftBreaks: preserveSoftBreaks,
                nextSyntheticID: &nextSyntheticID,
                tableAlignmentsByBlockID: &tableAlignmentsByBlockID,
                inlineSpansByBlockID: &inlineSpansByBlockID,
                listItemSpansByBlockID: &listItemSpansByBlockID,
                listItemMarkersByBlockID: &listItemMarkersByBlockID,
                tableCellSpansByBlockID: &tableCellSpansByBlockID,
                detailsChildBlocksByBlockID: &detailsChildBlocksByBlockID,
                blockquoteAlertByBlockID: &blockquoteAlertByBlockID,
                isLastTopLevelBlock: isLast,
                trailingFenceOpen: &trailingFenceOpen
            ) {
                blocks.append(projected)
            }
        }

        return RustRichMarkdownParsedDocument(
            blocks: blocks,
            tableAlignmentsByBlockID: tableAlignmentsByBlockID,
            inlineSpansByBlockID: inlineSpansByBlockID,
            listItemSpansByBlockID: listItemSpansByBlockID,
            listItemMarkersByBlockID: listItemMarkersByBlockID,
            tableCellSpansByBlockID: tableCellSpansByBlockID,
            detailsChildBlocksByBlockID: detailsChildBlocksByBlockID,
            blockquoteAlertByBlockID: blockquoteAlertByBlockID,
            trailingFenceOpen: trailingFenceOpen
        )
    }

    private static func projectSubtree(
        nodes: [RustRichMarkdownBlockNodeDTO],
        rootIndex: Int,
        blockID: Int,
        sourceMarkdown: String?,
        preserveSoftBreaks: Bool,
        nextSyntheticID: inout Int,
        tableAlignmentsByBlockID: inout [Int: [MarkdownTableAlignment]],
        inlineSpansByBlockID: inout [Int: [MarkdownInlineSpan]],
        listItemSpansByBlockID: inout [Int: [[MarkdownInlineSpan]]],
        listItemMarkersByBlockID: inout [Int: [String]],
        tableCellSpansByBlockID: inout [Int: RustRichTableCellSpans],
        detailsChildBlocksByBlockID: inout [Int: [MarkdownBlock]],
        blockquoteAlertByBlockID: inout [Int: RustGithubAlertKind],
        isLastTopLevelBlock: Bool,
        trailingFenceOpen: inout Bool
    ) -> MarkdownBlock? {
        guard nodes.indices.contains(rootIndex) else { return nil }
        let root = nodes[rootIndex]
        switch root.kind {
        case .paragraph(let text):
            if let imagesMarkdown = reconstructedImagesOnlyMarkdown(from: text) {
                return .paragraph(id: blockID, text: imagesMarkdown)
            }
            if text.text.contains("::artifact-template"),
               let sourceMarkdown,
               let start = root.sourceByteStart,
               let end = root.sourceByteEnd
            {
                let rawSlice = sliceUTF8(sourceMarkdown, byteStart: start, byteEnd: end)
                if !rawSlice.isEmpty {
                    return .paragraph(id: blockID, text: rawSlice)
                }
            }
            let spans = convertInlineText(text, preserveSoftBreaks: preserveSoftBreaks)
            inlineSpansByBlockID[blockID] = spans
            return .paragraph(id: blockID, text: flattenedText(from: spans, fallback: text.text))

        case .heading(let level, let text):
            let spans = convertInlineText(text, preserveSoftBreaks: preserveSoftBreaks)
            inlineSpansByBlockID[blockID] = spans
            return .heading(
                id: blockID,
                level: max(1, min(6, level)),
                text: flattenedText(from: spans, fallback: text.text)
            )

        case .codeBlock(let language, let code, let fenceClosed):
            if isLastTopLevelBlock && !fenceClosed {
                trailingFenceOpen = true
            }
            return .codeBlock(id: blockID, language: language, code: code)

        case .blockQuote(let alert):
            if let alert {
                blockquoteAlertByBlockID[blockID] = alert
            }
            let (joinedText, joinedSpans) = collectQuotedText(
                nodes: nodes,
                ancestorIndex: rootIndex,
                preserveSoftBreaks: preserveSoftBreaks
            )
            inlineSpansByBlockID[blockID] = joinedSpans
            return .blockquote(id: blockID, text: joinedText)

        case .listBlock(let ordered, let start):
            let collected = collectListItems(
                nodes: nodes,
                listIndex: rootIndex,
                ordered: ordered,
                start: max(1, start),
                indentLevel: 0,
                preserveSoftBreaks: preserveSoftBreaks
            )
            guard !collected.isEmpty else { return nil }
            let hasNested = collected.contains { $0.indentLevel > 0 }
            listItemSpansByBlockID[blockID] = collected.map(\.spans)
            listItemMarkersByBlockID[blockID] = collected.map(\.marker)
            if ordered {
                if hasNested {
                    return .nestedOrderedList(
                        id: blockID,
                        items: collected.map { MarkdownOrderedListItem(indentLevel: $0.indentLevel, number: $0.number, text: $0.text) }
                    )
                }
                return .orderedList(id: blockID, startIndex: max(1, start), items: collected.map(\.text))
            } else {
                if hasNested {
                    return .nestedBulletList(
                        id: blockID,
                        items: collected.map { MarkdownListItem(indentLevel: $0.indentLevel, text: $0.text) }
                    )
                }
                return .bulletList(id: blockID, items: collected.map(\.text))
            }

        case .listItem:
            return nil

        case .table(let alignments, let header, let rows):
            let headerSpans = header.map { convertInlineText($0, preserveSoftBreaks: preserveSoftBreaks) }
            let rowSpans = rows.map { row in
                row.map { convertInlineText($0, preserveSoftBreaks: preserveSoftBreaks) }
            }
            tableAlignmentsByBlockID[blockID] = alignments
            tableCellSpansByBlockID[blockID] = RustRichTableCellSpans(
                headerSpans: headerSpans,
                rowSpans: rowSpans
            )
            let headerStrings = zip(header, headerSpans).map { flattenedText(from: $1, fallback: $0.text) }
            let rowStrings = zip(rows, rowSpans).map { row, spansRow in
                zip(row, spansRow).map { flattenedText(from: $1, fallback: $0.text) }
            }
            return .table(id: blockID, headers: headerStrings, rows: rowStrings)

        case .thematicBreak:
            return .horizontalRule(id: blockID)

        case .mathBlock(let tex):
            return .mathBlock(id: blockID, latex: tex)

        case .details(let summary, let summaryText, let open):
            if let summaryText {
                inlineSpansByBlockID[blockID] = convertInlineText(
                    summaryText,
                    preserveSoftBreaks: preserveSoftBreaks
                )
            }
            var childBlocks: [MarkdownBlock] = []
            var dummyTrailingFence = false
            for idx in (rootIndex + 1)..<nodes.count where nodes[idx].parent == rootIndex {
                let childID = nextSyntheticID
                nextSyntheticID += 1
                if let child = projectSubtree(
                    nodes: nodes,
                    rootIndex: idx,
                    blockID: childID,
                    sourceMarkdown: sourceMarkdown,
                    preserveSoftBreaks: preserveSoftBreaks,
                    nextSyntheticID: &nextSyntheticID,
                    tableAlignmentsByBlockID: &tableAlignmentsByBlockID,
                    inlineSpansByBlockID: &inlineSpansByBlockID,
                    listItemSpansByBlockID: &listItemSpansByBlockID,
                    listItemMarkersByBlockID: &listItemMarkersByBlockID,
                    tableCellSpansByBlockID: &tableCellSpansByBlockID,
                    detailsChildBlocksByBlockID: &detailsChildBlocksByBlockID,
                    blockquoteAlertByBlockID: &blockquoteAlertByBlockID,
                    isLastTopLevelBlock: false,
                    trailingFenceOpen: &dummyTrailingFence
                ) {
                    childBlocks.append(child)
                }
            }
            detailsChildBlocksByBlockID[blockID] = childBlocks
            return .details(id: blockID, summary: summary, body: "", initiallyOpen: open)
        }
    }

    public static func convertInlineText(
        _ richText: RustRichMarkdownTextDTO,
        preserveSoftBreaks: Bool
    ) -> [MarkdownInlineSpan] {
        guard !richText.runs.isEmpty else {
            return richText.text.isEmpty ? [] : [.text(richText.text)]
        }
        var spans: [MarkdownInlineSpan] = []
        spans.reserveCapacity(richText.runs.count)

        func appendSpan(_ span: MarkdownInlineSpan) {
            if case .text(let next) = span {
                guard !next.isEmpty else { return }
                if case .text(let prev)? = spans.last {
                    spans[spans.count - 1] = .text(prev + next)
                    return
                }
            }
            spans.append(span)
        }

        for run in richText.runs {
            switch run.kind {
            case .softBreak:
                appendSpan(.text(preserveSoftBreaks ? "\n" : " "))

            case .hardBreak:
                appendSpan(.text("\n"))

            case .inlineMath, .displayMath:
                if let mathIdx = run.mathIndex, richText.mathRanges.indices.contains(mathIdx) {
                    appendSpan(.inlineMath(richText.mathRanges[mathIdx].tex))
                } else {
                    let raw = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                    if !raw.isEmpty {
                        appendSpan(.inlineMath(raw))
                    }
                }

            case .code:
                let slice = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                if !slice.isEmpty {
                    appendSpan(.inlineCode(slice))
                }

            case .image:
                let slice = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                if !slice.isEmpty {
                    appendSpan(.text(slice))
                }

            case .text:
                let slice = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                guard !slice.isEmpty else { continue }
                if let linkIdx = run.linkIndex, richText.links.indices.contains(linkIdx),
                   let linkSpan = resolveLinkSpan(
                       label: slice,
                       link: richText.links[linkIdx],
                       style: run.style
                   )
                {
                    appendSpan(linkSpan)
                    continue
                }
                appendSpan(styledTextSpan(slice, style: run.style))
            }
        }
        return spans
    }

    private static func resolveLinkSpan(
        label: String,
        link: RustRichMarkdownLinkDTO,
        style: UInt8
    ) -> MarkdownInlineSpan? {
        let isStrong = (style & RustRichMarkdownStyle.strong) != 0
        func makeLink(_ urlString: String) -> MarkdownInlineSpan {
            isStrong ? .boldLink(label: label, urlString: urlString) : .link(label: label, urlString: urlString)
        }
        switch link.target {
        case .blocked:
            return nil
        case .thread(let threadID):
            let urlString = link.href.lowercased().hasPrefix("goat-thread://")
                ? link.href
                : "goat-thread://v1/\(threadID)"
            return .threadReference(label: label, urlString: urlString)
        case .web(let url):
            return makeLink(url)
        case .email(let address):
            let urlString = address.lowercased().hasPrefix("mailto:") ? address : "mailto:\(address)"
            return makeLink(urlString)
        case .file(let path, let line):
            if case .file = ThreadFeedLink.classify(link.href) {
                return makeLink(link.href)
            }
            let urlString = line.map { "\(path):\($0)" } ?? path
            return makeLink(urlString)
        case .citation(let href), .context(let href), .relative(let href):
            return makeLink(href)
        case .anchor(let fragment):
            let urlString = fragment.hasPrefix("#") ? fragment : "#\(fragment)"
            return makeLink(urlString)
        }
    }

    private static func styledTextSpan(_ text: String, style: UInt8) -> MarkdownInlineSpan {
        if (style & RustRichMarkdownStyle.code) != 0 {
            return .inlineCode(text)
        }
        if (style & RustRichMarkdownStyle.strikethrough) != 0 {
            return .strikethrough(text)
        }
        let strong = (style & RustRichMarkdownStyle.strong) != 0
        let emphasis = (style & RustRichMarkdownStyle.emphasis) != 0
        if strong && emphasis { return .boldItalic(text) }
        if strong { return .bold(text) }
        if emphasis { return .italic(text) }
        return .text(text)
    }

    private static func reconstructedImagesOnlyMarkdown(from richText: RustRichMarkdownTextDTO) -> String? {
        var parts: [String] = []
        for run in richText.runs {
            switch run.kind {
            case .image:
                guard let idx = run.imageIndex, richText.links.indices.contains(idx) else { return nil }
                let link = richText.links[idx]
                let safeHref: String
                switch link.target {
                case .web(let url):
                    safeHref = url
                case .blocked(let isDangerous):
                    guard !isDangerous else { return nil }
                    if case .file = ThreadFeedLink.classify(link.href) {
                        safeHref = link.href
                    } else {
                        return nil
                    }
                case .file, .relative:
                    safeHref = link.href
                default:
                    return nil
                }
                let alt = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                parts.append("![\(alt)](\(safeHref))")
            case .softBreak, .hardBreak:
                continue
            case .text:
                let slice = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                guard slice.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            default:
                return nil
            }
        }
        return parts.isEmpty ? nil : parts.joined(separator: "\n")
    }

    private struct FlattenedListItem {
        let indentLevel: Int
        let number: Int
        let marker: String
        let text: String
        let spans: [MarkdownInlineSpan]
    }

    private static func appendInlineFallback(
        for kind: RustRichMarkdownNodeKindDTO,
        preserveSoftBreaks: Bool,
        separator: String,
        into spans: inout [MarkdownInlineSpan],
        hasContentPrefixOnly: Bool = false
    ) {
        func appendWithSeparator(_ next: [MarkdownInlineSpan]) {
            guard !next.isEmpty else { return }
            if !spans.isEmpty && !hasContentPrefixOnly {
                spans.append(.text(separator))
            }
            spans.append(contentsOf: next)
        }
        switch kind {
        case .paragraph(let text), .heading(_, let text):
            appendWithSeparator(convertInlineText(text, preserveSoftBreaks: preserveSoftBreaks))
        case .codeBlock(_, let code, _):
            let trimmed = code.trimmingCharacters(in: .newlines)
            if !trimmed.isEmpty {
                appendWithSeparator([.inlineCode(trimmed)])
            }
        case .mathBlock(let tex):
            let trimmed = tex.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty {
                appendWithSeparator([.inlineMath(trimmed)])
            }
        case .table(_, let header, let rows):
            let lines = ([header] + rows).map { row in
                row.map(\.text).joined(separator: " | ")
            }.filter { !$0.isEmpty }
            if !lines.isEmpty {
                appendWithSeparator([.text(lines.joined(separator: "\n"))])
            }
        case .details(let summary, let summaryText, _):
            if let summaryText {
                appendWithSeparator(convertInlineText(summaryText, preserveSoftBreaks: preserveSoftBreaks))
            } else if !summary.isEmpty {
                appendWithSeparator([.bold(summary)])
            }
        case .thematicBreak:
            appendWithSeparator([.text("───")])
        case .blockQuote, .listBlock, .listItem:
            break
        }
    }

    private static func collectListItems(
        nodes: [RustRichMarkdownBlockNodeDTO],
        listIndex: Int,
        ordered: Bool,
        start: Int,
        indentLevel: Int,
        preserveSoftBreaks: Bool
    ) -> [FlattenedListItem] {
        var result: [FlattenedListItem] = []
        var nextNumber = start
        for idx in (listIndex + 1)..<nodes.count where nodes[idx].parent == listIndex {
            guard case .listItem(let taskChecked) = nodes[idx].kind else { continue }
            var itemSpans: [MarkdownInlineSpan] = []
            if let taskChecked {
                itemSpans.append(.text(taskChecked ? "☑ " : "☐ "))
            }
            var nestedSublists: [(Int, Bool, Int)] = []
            for childIdx in (idx + 1)..<nodes.count where nodes[childIdx].parent == idx {
                switch nodes[childIdx].kind {
                case .listBlock(let childOrdered, let childStart):
                    nestedSublists.append((childIdx, childOrdered, max(1, childStart)))
                case .blockQuote:
                    let (_, quotedSpans) = collectQuotedText(
                        nodes: nodes,
                        ancestorIndex: childIdx,
                        preserveSoftBreaks: preserveSoftBreaks
                    )
                    if !quotedSpans.isEmpty {
                        if !itemSpans.isEmpty, !(itemSpans.count == 1 && taskChecked != nil) {
                            itemSpans.append(.text("\n"))
                        }
                        itemSpans.append(contentsOf: quotedSpans)
                    }
                default:
                    let prefixOnly = itemSpans.count == 1 && taskChecked != nil
                    appendInlineFallback(
                        for: nodes[childIdx].kind,
                        preserveSoftBreaks: preserveSoftBreaks,
                        separator: "\n",
                        into: &itemSpans,
                        hasContentPrefixOnly: prefixOnly
                    )
                }
            }
            let currentNumber = ordered ? nextNumber : 0
            let marker = ordered ? "\(currentNumber)." : (indentLevel % 2 == 0 ? "•" : "◦")
            nextNumber += 1
            result.append(FlattenedListItem(
                indentLevel: indentLevel,
                number: currentNumber,
                marker: marker,
                text: flattenedText(from: itemSpans, fallback: ""),
                spans: itemSpans
            ))
            for (subIdx, subOrdered, subStart) in nestedSublists {
                result.append(contentsOf: collectListItems(
                    nodes: nodes,
                    listIndex: subIdx,
                    ordered: subOrdered,
                    start: subStart,
                    indentLevel: indentLevel + 1,
                    preserveSoftBreaks: preserveSoftBreaks
                ))
            }
        }
        return result
    }

    private static func collectQuotedText(
        nodes: [RustRichMarkdownBlockNodeDTO],
        ancestorIndex: Int,
        preserveSoftBreaks: Bool
    ) -> (String, [MarkdownInlineSpan]) {
        var spans: [MarkdownInlineSpan] = []
        for idx in (ancestorIndex + 1)..<nodes.count {
            guard isDescendant(idx, of: ancestorIndex, in: nodes) else { continue }
            appendInlineFallback(
                for: nodes[idx].kind,
                preserveSoftBreaks: preserveSoftBreaks,
                separator: "\n\n",
                into: &spans
            )
        }
        return (flattenedText(from: spans, fallback: ""), spans)
    }

    private static func isDescendant(
        _ index: Int,
        of ancestor: Int,
        in nodes: [RustRichMarkdownBlockNodeDTO]
    ) -> Bool {
        var cursor = nodes[index].parent
        var hops = 0
        while let parent = cursor, hops < nodes.count {
            if parent == ancestor { return true }
            cursor = nodes.indices.contains(parent) ? nodes[parent].parent : nil
            hops += 1
        }
        return false
    }

    private static func flattenedText(from spans: [MarkdownInlineSpan], fallback: String) -> String {
        guard !spans.isEmpty else { return fallback }
        var out = ""
        for span in spans {
            switch span {
            case .text(let s), .bold(let s), .italic(let s), .boldItalic(let s),
                 .strikethrough(let s), .inlineCode(let s), .inlineMath(let s):
                out += s
            case .link(let label, _), .boldLink(let label, _), .threadReference(let label, _):
                out += label
            }
        }
        return out
    }

    private static func sliceUTF8(_ text: String, byteStart: Int, byteEnd: Int) -> String {
        let utf8 = text.utf8
        let count = utf8.count
        let clampedStart = max(0, min(byteStart, count))
        let clampedEnd = max(clampedStart, min(byteEnd, count))
        guard clampedStart < clampedEnd else { return "" }
        let startIdx = utf8.index(utf8.startIndex, offsetBy: clampedStart)
        let endIdx = utf8.index(utf8.startIndex, offsetBy: clampedEnd)
        return String(decoding: utf8[startIdx..<endIdx], as: UTF8.self)
    }

    // MARK: - Exact UniFFI -> DTO Mappers (#if canImport(GoatClientCore))

    #if canImport(GoatClientCore)
    static func mapFFIDocument(_ doc: FfiRichMarkdownDocument, sourceMarkdown: String? = nil) -> RustRichMarkdownDocumentDTO {
        RustRichMarkdownDocumentDTO(
            blocks: doc.blocks.map { block in
                RustRichMarkdownBlockDTO(
                    id: Int(truncatingIfNeeded: block.id),
                    nodes: block.nodes.map(mapFFINode)
                )
            },
            sourceMarkdown: sourceMarkdown
        )
    }

    private static func mapFFINode(_ node: FfiRichMarkdownBlockNode) -> RustRichMarkdownBlockNodeDTO {
        let kind: RustRichMarkdownNodeKindDTO
        switch node.kind {
        case .paragraph(text: let text):
            kind = .paragraph(text: mapFFIText(text))
        case .heading(level: let level, setext: _, text: let text):
            kind = .heading(level: Int(level), text: mapFFIText(text))
        case .codeBlock(fenced: let fenced, fenceClosed: let fenceClosed, info: let info, language: let language, code: let code):
            let trimmedInfo = info.trimmingCharacters(in: .whitespacesAndNewlines)
            kind = .codeBlock(
                language: trimmedInfo.isEmpty ? language : trimmedInfo,
                code: code,
                fenceClosed: !fenced || fenceClosed
            )
        case .blockQuote(alert: let alert):
            kind = .blockQuote(alert: alert.map(mapFFIAlert))
        case .listBlock(ordered: let ordered, start: let start, tight: _, marker: _):
            kind = .listBlock(ordered: ordered, start: Int(truncatingIfNeeded: start))
        case .listItem(task: let task):
            kind = .listItem(taskChecked: task?.checked)
        case .table(alignments: let alignments, header: let header, rows: let rows):
            kind = .table(
                alignments: alignments.map(mapFFIAlignment),
                header: header.map { mapFFIText($0.text) },
                rows: rows.map { row in row.cells.map { mapFFIText($0.text) } }
            )
        case .thematicBreak:
            kind = .thematicBreak
        case .mathBlock(tex: let tex, raw: _, closed: _):
            kind = .mathBlock(tex: tex)
        case .details(summary: let summary, summaryText: let summaryText, open: let open, closed: _):
            let mappedSummaryText = summaryText.map(mapFFIText)
            let resolvedSummary = mappedSummaryText?.text ?? summary ?? "Details"
            kind = .details(summary: resolvedSummary, summaryText: mappedSummaryText, open: open)
        }
        return RustRichMarkdownBlockNodeDTO(
            parent: node.parent.map(Int.init),
            depth: Int(node.depth),
            kind: kind,
            sourceByteStart: Int(truncatingIfNeeded: node.span.byteStart),
            sourceByteEnd: Int(truncatingIfNeeded: node.span.byteEnd)
        )
    }

    private static func mapFFIText(_ text: FfiRichMarkdownText) -> RustRichMarkdownTextDTO {
        RustRichMarkdownTextDTO(
            text: text.text,
            runs: text.runs.map { run in
                RustRichMarkdownInlineRunDTO(
                    kind: mapFFIRunKind(run.kind),
                    style: run.style,
                    linkIndex: run.linkIndex.map(Int.init),
                    imageIndex: run.imageIndex.map(Int.init),
                    mathIndex: run.mathIndex.map(Int.init),
                    byteStart: Int(truncatingIfNeeded: run.display.byteStart),
                    byteEnd: Int(truncatingIfNeeded: run.display.byteEnd)
                )
            },
            links: text.links.map { link in
                RustRichMarkdownLinkDTO(
                    href: link.href,
                    target: mapFFILinkTarget(link.target)
                )
            },
            mathRanges: text.mathRanges.map { math in
                RustRichMarkdownMathRangeDTO(displayMode: math.displayMode, tex: math.tex)
            }
        )
    }

    private static func mapFFIRunKind(_ kind: FfiRichMarkdownRunKind) -> RustRichMarkdownRunKindDTO {
        switch kind {
        case .text: return .text
        case .code: return .code
        case .softBreak: return .softBreak
        case .hardBreak: return .hardBreak
        case .image: return .image
        case .inlineMath: return .inlineMath
        case .displayMath: return .displayMath
        }
    }

    private static func mapFFILinkTarget(_ target: FfiMarkdownLinkTarget) -> RustRichMarkdownLinkTargetDTO {
        switch target {
        case .web(url: let url):
            return .web(url: url)
        case .email(address: let address):
            return .email(address: address)
        case .thread(threadId: let threadID):
            return .thread(threadID: threadID)
        case .citation(href: let href):
            return .citation(href: href)
        case .context(href: let href):
            return .context(href: href)
        case .file(path: let path, line: let line, column: _, endLine: _, network: _):
            return .file(path: path, line: line.map(Int.init))
        case .anchor(fragment: let fragment):
            return .anchor(fragment: fragment)
        case .relative(href: let href):
            return .relative(href: href)
        case .blocked(reason: let reason):
            return .blocked(isDangerous: reason == .dangerousScheme)
        }
    }

    private static func mapFFIAlignment(_ alignment: FfiMarkdownAlignment) -> MarkdownTableAlignment {
        switch alignment {
        case .none, .left: return .leading
        case .center: return .center
        case .right: return .trailing
        }
    }

    private static func mapFFIAlert(_ alert: FfiMarkdownGithubAlertKind) -> RustGithubAlertKind {
        switch alert {
        case .note: return .note
        case .tip: return .tip
        case .important: return .important
        case .warning: return .warning
        case .caution: return .caution
        }
    }
    #endif
}

/// Incremental streaming Markdown session adapter wired to Rust `StreamingMarkdownSession`
/// (`LANE-RS-7`, `crates/goat2-client-ffi/src/markdown_ffi/session.rs`).
public final class RustStreamingMarkdownBridge: @unchecked Sendable {
    private let lock = NSLock()
    private var buffer: String = ""
    #if canImport(GoatClientCore)
    private var session = GoatClientCore.StreamingMarkdownSession()
    private var revision: UInt64 = 0
    #endif

    public init() {}

    public func reset(
        fullText: String,
        preserveSoftBreaks: Bool = true
    ) -> RustRichMarkdownParsedDocument {
        lock.withLock {
            buffer = fullText
            #if canImport(GoatClientCore)
            do {
                let snapshot = try session.reset(fullText: fullText)
                revision = snapshot.revision
                let rich = try session.richSnapshot(options: GoatClientCore.defaultRichMarkdownOptions())
                return RustRichMarkdownBridge.project(
                    document: RustRichMarkdownBridge.mapFFIDocument(rich, sourceMarkdown: buffer),
                    preserveSoftBreaks: preserveSoftBreaks
                )
            } catch {
                return rebuildSessionAndProject(finishAfterReset: false, preserveSoftBreaks: preserveSoftBreaks)
            }
            #else
            return RustRichMarkdownBridge.parseDocumentCached(buffer, preserveSoftBreaks: preserveSoftBreaks)
            #endif
        }
    }

    public func appendDelta(
        chunk: String,
        preserveSoftBreaks: Bool = true
    ) -> RustRichMarkdownParsedDocument {
        lock.withLock {
            buffer += chunk
            #if canImport(GoatClientCore)
            do {
                let delta = try session.appendDelta(base: revision, chunk: chunk)
                revision = delta.revision
                let rich = try session.richSnapshot(options: GoatClientCore.defaultRichMarkdownOptions())
                return RustRichMarkdownBridge.project(
                    document: RustRichMarkdownBridge.mapFFIDocument(rich, sourceMarkdown: buffer),
                    preserveSoftBreaks: preserveSoftBreaks
                )
            } catch {
                return rebuildSessionAndProject(finishAfterReset: false, preserveSoftBreaks: preserveSoftBreaks)
            }
            #else
            return RustRichMarkdownBridge.parseDocumentCached(buffer, preserveSoftBreaks: preserveSoftBreaks)
            #endif
        }
    }

    public func finish(
        preserveSoftBreaks: Bool = true
    ) -> RustRichMarkdownParsedDocument {
        lock.withLock {
            #if canImport(GoatClientCore)
            do {
                let delta = try session.finish(base: revision)
                revision = delta.revision
                let rich = try session.richSnapshot(options: GoatClientCore.defaultRichMarkdownOptions())
                return RustRichMarkdownBridge.project(
                    document: RustRichMarkdownBridge.mapFFIDocument(rich, sourceMarkdown: buffer),
                    preserveSoftBreaks: preserveSoftBreaks
                )
            } catch {
                return rebuildSessionAndProject(finishAfterReset: true, preserveSoftBreaks: preserveSoftBreaks)
            }
            #else
            return RustRichMarkdownBridge.parseDocumentCached(buffer, preserveSoftBreaks: preserveSoftBreaks)
            #endif
        }
    }

    #if canImport(GoatClientCore)
    private func rebuildSessionAndProject(
        finishAfterReset: Bool,
        preserveSoftBreaks: Bool
    ) -> RustRichMarkdownParsedDocument {
        let fresh = GoatClientCore.StreamingMarkdownSession()
        session = fresh
        revision = 0
        do {
            let snapshot = try fresh.reset(fullText: buffer)
            revision = snapshot.revision
            if finishAfterReset {
                let finished = try fresh.finish(base: revision)
                revision = finished.revision
            }
            let rich = try fresh.richSnapshot(options: GoatClientCore.defaultRichMarkdownOptions())
            return RustRichMarkdownBridge.project(
                document: RustRichMarkdownBridge.mapFFIDocument(rich, sourceMarkdown: buffer),
                preserveSoftBreaks: preserveSoftBreaks
            )
        } catch {
            return RustRichMarkdownBridge.parseDocumentCached(buffer, preserveSoftBreaks: preserveSoftBreaks)
        }
    }
    #endif
}
