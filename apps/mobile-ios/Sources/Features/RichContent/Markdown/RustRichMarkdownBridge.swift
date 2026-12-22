import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Canonical bridge to Rust `markdown_ffi` (`LANE-RS-7`: `parse_rich_markdown_with_options`,
/// `parse_rich_markdown`, `parse_markdown`, `mask_markdown_frontmatter`,
/// `toggle_markdown_task_checkbox`, `ffi_classify_markdown_link`,
/// `ffi_classify_markdown_image_src`, and `StreamingMarkdownSession`).
public enum RustRichMarkdownBridge {
    private struct DocCacheKey: Hashable, Sendable {
        let markdown: String
        let preserveSoftBreaks: Bool
        var rendersMath = RustRichMarkdownBridge.rendersMath
    }

    private struct InlineCacheKey: Hashable, Sendable {
        let source: String
        let preserveSoftBreaks: Bool
        var rendersMath = RustRichMarkdownBridge.rendersMath
    }

    private static let documentCache = ThreadMarkdownBoundedCache<DocCacheKey, RustRichMarkdownParsedDocument>(capacity: 384)
    private static let inlineCache = ThreadMarkdownBoundedCache<InlineCacheKey, [MarkdownInlineSpan]>(capacity: 512)

    /// Settings > Appearance > Render math. Off leaves formulas as the text they were written in, as RN does.
    private static var rendersMath: Bool { GoatReadingPreferences.shared.rendersMath }

    public static func trimMemory() {
        documentCache.trimMemory()
        inlineCache.trimMemory()
    }

    /// Primes the document LRU cache (e.g. from a finalized `RustStreamingMarkdownBridge` session)
    /// so settled message views hit the cached Rust AST immediately without reparsing.
    public static func storeCachedDocument(
        _ document: RustRichMarkdownParsedDocument,
        for markdown: String,
        preserveSoftBreaks: Bool = true
    ) {
        guard !markdown.isEmpty else { return }
        documentCache.set(DocCacheKey(markdown: markdown, preserveSoftBreaks: preserveSoftBreaks), value: document)
    }

    internal static func cachedDocumentForTesting(
        _ markdown: String,
        preserveSoftBreaks: Bool = true
    ) -> RustRichMarkdownParsedDocument? {
        guard !markdown.isEmpty else { return nil }
        return documentCache.get(DocCacheKey(markdown: markdown, preserveSoftBreaks: preserveSoftBreaks))
    }

    public static func parseDocumentCached(
        _ markdown: String,
        preserveSoftBreaks: Bool = true
    ) -> RustRichMarkdownParsedDocument {
        guard !markdown.isEmpty else { return .empty }
        let key = DocCacheKey(markdown: markdown, preserveSoftBreaks: preserveSoftBreaks)
        if let cached = documentCache.get(key) { return cached }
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
        if let cached = inlineCache.get(key) { return cached }
        let spans = parseInlineSpansUncached(source, preserveSoftBreaks: preserveSoftBreaks)
        inlineCache.set(key, value: spans)
        return spans
    }

    #if canImport(GoatClientCore)
    /// Direct non-recursive Rust FFI block+alignment entrypoint used by `MarkdownBlockParser` on iOS.
    /// Uses `projectRawSourceBlocks(...)` so standalone `[MarkdownBlock]` callers preserve raw inline
    /// Markdown syntax, `<details>` bodies, and soft/hard break semantics without losing side-tables.
    static func parseBlocksWithAlignmentsViaRustFFI(
        _ markdown: String,
        startingBlockID: Int,
        preserveSoftBreaks: Bool
    ) -> (blocks: [MarkdownBlock], alignmentsByBlockID: [Int: [MarkdownTableAlignment]]) {
        var options = GoatClientCore.defaultRichMarkdownOptions()
        options.enableMath = rendersMath
        guard let ffiDoc = try? GoatClientCore.parseRichMarkdownWithOptions(text: markdown, options: options) else {
            return ([.paragraph(id: startingBlockID, text: markdown)], [:])
        }
        let dto = mapFFIDocument(ffiDoc, sourceMarkdown: markdown)
        return projectRawSourceBlocks(
            document: dto,
            startingBlockID: startingBlockID,
            preserveSoftBreaks: preserveSoftBreaks
        )
    }

    /// Direct non-recursive Rust FFI inline entrypoint used by `InlineMarkdownParser` on iOS.
    static func parseInlineSpansViaRustFFI(
        _ source: String,
        preserveSoftBreaks: Bool = true
    ) -> [MarkdownInlineSpan] {
        parseInlineSpansUncached(source, preserveSoftBreaks: preserveSoftBreaks)
    }
    #endif

    private static func parseDocumentUncached(
        _ markdown: String,
        preserveSoftBreaks: Bool
    ) -> RustRichMarkdownParsedDocument {
        #if canImport(GoatClientCore)
        var options = GoatClientCore.defaultRichMarkdownOptions()
        options.enableMath = rendersMath
        if let ffiDoc = try? GoatClientCore.parseRichMarkdownWithOptions(text: markdown, options: options) {
            return project(document: mapFFIDocument(ffiDoc, sourceMarkdown: markdown), preserveSoftBreaks: preserveSoftBreaks)
        }
        return RustRichMarkdownParsedDocument(
            blocks: [.paragraph(id: 0, text: markdown)],
            tableAlignmentsByBlockID: [:],
            inlineSpansByBlockID: [0: [.text(markdown)]],
            listItemSpansByBlockID: [:],
            listItemMarkersByBlockID: [:],
            tableCellSpansByBlockID: [:],
            detailsChildBlocksByBlockID: [:],
            blockquoteAlertByBlockID: [:],
            trailingFenceOpen: ThreadRichFenceRoute.endsInsideOpenFence(markdown)
        )
        #else
        let withAlignments = MarkdownBlockParser.parseWithTableAlignments(
            markdown,
            preserveSoftBreaks: preserveSoftBreaks
        )
        let blocks = rendersMath ? withAlignments.blocks : withAlignments.blocks.map { block in
            if case .mathBlock(let id, let tex) = block { .paragraph(id: id, text: mathSource(tex)) } else { block }
        }
        return RustRichMarkdownParsedDocument(
            blocks: blocks,
            tableAlignmentsByBlockID: withAlignments.alignmentsByBlockID,
            inlineSpansByBlockID: [:],
            listItemSpansByBlockID: [:],
            listItemMarkersByBlockID: [:],
            tableCellSpansByBlockID: [:],
            detailsChildBlocksByBlockID: [:],
            blockquoteAlertByBlockID: [:],
            trailingFenceOpen: ThreadRichFenceRoute.endsInsideOpenFence(markdown)
        )
        #endif
    }

    private static func parseInlineSpansUncached(
        _ source: String,
        preserveSoftBreaks: Bool
    ) -> [MarkdownInlineSpan] {
        #if canImport(GoatClientCore)
        let options = FfiRichMarkdownOptions(
            maskFrontmatter: false,
            enableDetails: false,
            enableMath: rendersMath,
            enableGithubAlerts: false
        )
        guard let ffiDoc = try? GoatClientCore.parseRichMarkdownWithOptions(text: source, options: options),
              !ffiDoc.blocks.isEmpty
        else {
            return [.text(source)]
        }
        var combined: [MarkdownInlineSpan] = []
        var allParagraphs = true
        for block in ffiDoc.blocks {
            guard block.nodes.count == 1,
                  case .paragraph(text: let richText) = block.nodes[0].kind
            else {
                allParagraphs = false
                break
            }
            if !combined.isEmpty { combined.append(.text("\n\n")) }
            combined.append(contentsOf: convertInlineText(mapFFIText(richText), preserveSoftBreaks: preserveSoftBreaks))
        }
        if allParagraphs { return combined }
        let dto = mapFFIDocument(ffiDoc, sourceMarkdown: source)
        var flattened: [MarkdownInlineSpan] = []
        for block in dto.blocks {
            for node in block.nodes {
                appendInlineFallback(
                    for: node.kind,
                    preserveSoftBreaks: preserveSoftBreaks,
                    separator: "\n",
                    into: &flattened
                )
            }
        }
        return flattened.isEmpty ? [.text(source)] : flattened
        #else
        let spans = InlineMarkdownParser.parseCached(source)
        guard !rendersMath else { return spans }
        return spans.reduce(into: []) { result, span in
            if case .inlineMath(let tex) = span { appendMathSource("$\(tex)$", to: &result) }
            else if case .text(let text) = span { appendMathSource(text, to: &result) }
            else { result.append(span) }
        }
        #endif
    }

    /// A display formula as written. The streaming session always parses math, so its formulas are turned back here.
    private static func mathSource(_ tex: String) -> String { "$$\n\(tex)\n$$" }

    /// Appends plain text, joined to the text before it.
    private static func appendMathSource(_ text: String, to spans: inout [MarkdownInlineSpan]) {
        if case .text(let previous)? = spans.last { spans[spans.count - 1] = .text(previous + text) }
        else { spans.append(.text(text)) }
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

        for (blockIdx, block) in document.blocks.enumerated() where !block.nodes.isEmpty {
            if case .paragraph(let text) = block.nodes[0].kind,
               let pieces = splitMixedImageParagraph(
                   text, blockID: block.id, preserveSoftBreaks: preserveSoftBreaks, inlineSpansByBlockID: &inlineSpansByBlockID
               ) {
                blocks.append(contentsOf: pieces)
                continue
            }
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
                isLastTopLevelBlock: blockIdx == document.blocks.count - 1,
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
               let sourceMarkdown, let start = root.sourceByteStart, let end = root.sourceByteEnd
            {
                let rawSlice = sliceUTF8(sourceMarkdown, byteStart: start, byteEnd: end)
                if !rawSlice.isEmpty { return .paragraph(id: blockID, text: rawSlice) }
            }
            let spans = convertInlineText(text, preserveSoftBreaks: preserveSoftBreaks)
            inlineSpansByBlockID[blockID] = spans
            return .paragraph(id: blockID, text: flattenedText(from: spans, fallback: text.text))

        case .heading(let level, let text):
            let spans = convertInlineText(text, preserveSoftBreaks: preserveSoftBreaks)
            inlineSpansByBlockID[blockID] = spans
            return .heading(id: blockID, level: max(1, min(6, level)), text: flattenedText(from: spans, fallback: text.text))

        case .codeBlock(let language, let code, let fenceClosed):
            if isLastTopLevelBlock && !fenceClosed { trailingFenceOpen = true }
            return .codeBlock(id: blockID, language: language, code: code)

        case .blockQuote(let alert):
            if let alert { blockquoteAlertByBlockID[blockID] = alert }
            let (joinedText, joinedSpans) = collectQuotedText(nodes: nodes, ancestorIndex: rootIndex, preserveSoftBreaks: preserveSoftBreaks)
            inlineSpansByBlockID[blockID] = joinedSpans
            return .blockquote(id: blockID, text: joinedText)

        case .listBlock(let ordered, let start):
            let collected = collectListItems(
                nodes: nodes, listIndex: rootIndex, ordered: ordered,
                start: max(1, start), indentLevel: 0, preserveSoftBreaks: preserveSoftBreaks
            )
            guard !collected.isEmpty else { return nil }
            let hasNested = collected.contains { $0.indentLevel > 0 }
            listItemSpansByBlockID[blockID] = collected.map(\.spans)
            listItemMarkersByBlockID[blockID] = collected.map(\.marker)
            if ordered {
                return hasNested
                    ? .nestedOrderedList(id: blockID, items: collected.map { MarkdownOrderedListItem(indentLevel: $0.indentLevel, number: $0.number, text: $0.text) })
                    : .orderedList(id: blockID, startIndex: max(1, start), items: collected.map(\.text))
            }
            return hasNested
                ? .nestedBulletList(id: blockID, items: collected.map { MarkdownListItem(indentLevel: $0.indentLevel, text: $0.text) })
                : .bulletList(id: blockID, items: collected.map(\.text))

        case .listItem:
            return nil

        case .table(let alignments, let header, let rows):
            let headerSpans = header.map { convertInlineText($0, preserveSoftBreaks: preserveSoftBreaks) }
            let rowSpans = rows.map { row in row.map { convertInlineText($0, preserveSoftBreaks: preserveSoftBreaks) } }
            tableAlignmentsByBlockID[blockID] = alignments
            tableCellSpansByBlockID[blockID] = RustRichTableCellSpans(headerSpans: headerSpans, rowSpans: rowSpans)
            let headerStrings = zip(header, headerSpans).map { flattenedText(from: $1, fallback: $0.text) }
            let rowStrings = zip(rows, rowSpans).map { row, spansRow in
                zip(row, spansRow).map { flattenedText(from: $1, fallback: $0.text) }
            }
            return .table(id: blockID, headers: headerStrings, rows: rowStrings)

        case .thematicBreak:
            return .horizontalRule(id: blockID)

        case .mathBlock(let tex):
            guard rendersMath else {
                inlineSpansByBlockID[blockID] = [.text(mathSource(tex))]
                return .paragraph(id: blockID, text: mathSource(tex))
            }
            return .mathBlock(id: blockID, latex: tex)

        case .details(let summary, let summaryText, let open):
            if let summaryText {
                inlineSpansByBlockID[blockID] = convertInlineText(summaryText, preserveSoftBreaks: preserveSoftBreaks)
            }
            var childBlocks: [MarkdownBlock] = []
            var dummyTrailingFence = false
            for idx in (rootIndex + 1)..<nodes.count where nodes[idx].parent == rootIndex {
                let childID = nextSyntheticID
                nextSyntheticID += 1
                if case .paragraph(let text) = nodes[idx].kind,
                   let pieces = splitMixedImageParagraph(
                       text, blockID: childID, preserveSoftBreaks: preserveSoftBreaks, inlineSpansByBlockID: &inlineSpansByBlockID
                   ) {
                    childBlocks.append(contentsOf: pieces)
                    continue
                }
                if let child = projectSubtree(
                    nodes: nodes, rootIndex: idx, blockID: childID, sourceMarkdown: sourceMarkdown,
                    preserveSoftBreaks: preserveSoftBreaks, nextSyntheticID: &nextSyntheticID,
                    tableAlignmentsByBlockID: &tableAlignmentsByBlockID,
                    inlineSpansByBlockID: &inlineSpansByBlockID,
                    listItemSpansByBlockID: &listItemSpansByBlockID,
                    listItemMarkersByBlockID: &listItemMarkersByBlockID,
                    tableCellSpansByBlockID: &tableCellSpansByBlockID,
                    detailsChildBlocksByBlockID: &detailsChildBlocksByBlockID,
                    blockquoteAlertByBlockID: &blockquoteAlertByBlockID,
                    isLastTopLevelBlock: false, trailingFenceOpen: &dummyTrailingFence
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
        func mathSpan(_ tex: String) -> MarkdownInlineSpan { rendersMath ? .inlineMath(tex) : .text("$\(tex)$") }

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
                    appendSpan(mathSpan(richText.mathRanges[mathIdx].tex))
                } else {
                    let raw = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                    if !raw.isEmpty { appendSpan(mathSpan(raw)) }
                }
            case .code:
                let slice = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                if !slice.isEmpty { appendSpan(.inlineCode(slice)) }
            case .image:
                let slice = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                if !slice.isEmpty { appendSpan(.text(slice)) }
            case .text:
                let slice = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                guard !slice.isEmpty else { continue }
                if let linkIdx = run.linkIndex, richText.links.indices.contains(linkIdx),
                   let linkSpan = resolveLinkSpan(label: slice, link: richText.links[linkIdx], style: run.style)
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
            let urlString = link.href.lowercased().hasPrefix("goat-thread://") ? link.href : "goat-thread://v1/\(threadID)"
            return .threadReference(label: label, urlString: urlString)
        case .web(let url):
            return makeLink(url)
        case .email(let address):
            return makeLink(address.lowercased().hasPrefix("mailto:") ? address : "mailto:\(address)")
        case .file(let path, let line):
            if case .file = ThreadFeedLink.classify(link.href) { return makeLink(link.href) }
            return makeLink(line.map { "\(path):\($0)" } ?? path)
        case .citation(let href), .context(let href), .relative(let href):
            return makeLink(href)
        case .anchor(let fragment):
            return makeLink(fragment.hasPrefix("#") ? fragment : "#\(fragment)")
        }
    }

    private static func styledTextSpan(_ text: String, style: UInt8) -> MarkdownInlineSpan {
        if (style & RustRichMarkdownStyle.code) != 0 { return .inlineCode(text) }
        if (style & RustRichMarkdownStyle.strikethrough) != 0 { return .strikethrough(text) }
        let strong = (style & RustRichMarkdownStyle.strong) != 0
        let emphasis = (style & RustRichMarkdownStyle.emphasis) != 0
        if strong && emphasis { return .boldItalic(text) }
        if strong { return .bold(text) }
        if emphasis { return .italic(text) }
        return .text(text)
    }

    /// Splits a paragraph that mixes text and images into text and image paragraphs, in order. The feed draws the images
    /// of a paragraph only when it holds nothing else. Nil when there is no image it can draw or no text beside it.
    private static func splitMixedImageParagraph(
        _ richText: RustRichMarkdownTextDTO,
        blockID: Int,
        preserveSoftBreaks: Bool,
        inlineSpansByBlockID: inout [Int: [MarkdownInlineSpan]]
    ) -> [MarkdownBlock]? {
        guard richText.runs.contains(where: { $0.kind == .image }), !richText.text.contains("::artifact-template") else { return nil }
        enum Piece { case text([MarkdownInlineSpan]), images([String]) }
        var pieces: [Piece] = []
        var pendingRuns: [RustRichMarkdownInlineRunDTO] = []
        func flushText() {
            let part = RustRichMarkdownTextDTO(
                text: richText.text, runs: pendingRuns, links: richText.links, mathRanges: richText.mathRanges
            )
            let spans = pendingRuns.isEmpty ? [] : trimmingOuterWhitespace(convertInlineText(part, preserveSoftBreaks: preserveSoftBreaks))
            if !spans.isEmpty { pieces.append(.text(spans)) }
            pendingRuns = []
        }
        for run in richText.runs {
            guard run.kind == .image, let image = imageMarkdown(for: run, in: richText),
                  ThreadMarkdownImage.imagesOnly(in: image) != nil else {
                pendingRuns.append(run)
                continue
            }
            flushText()
            if case .images(let earlier)? = pieces.last {
                pieces[pieces.count - 1] = .images(earlier + [image])
            } else {
                pieces.append(.images([image]))
            }
        }
        flushText()
        guard pieces.count > 1 else { return nil }
        // Image paragraphs are recognised by their text, so code that spells an image must not stand alone.
        for case .text(let spans) in pieces where ThreadMarkdownImage.imagesOnly(in: flattenedText(from: spans, fallback: "")) != nil {
            return nil
        }
        return pieces.enumerated().map { index, piece in
            // The first piece keeps the block's ID. The others get negative IDs made from it, so they stay the same while
            // a reply streams and never equal the ID of another block.
            let id = index == 0 ? blockID : -(blockID * 100_000 + index)
            switch piece {
            case .text(let spans):
                inlineSpansByBlockID[id] = spans
                return .paragraph(id: id, text: flattenedText(from: spans, fallback: ""))
            case .images(let images):
                return .paragraph(id: id, text: images.joined(separator: "\n"))
            }
        }
    }

    private static func trimmingOuterWhitespace(_ spans: [MarkdownInlineSpan]) -> [MarkdownInlineSpan] {
        var spans = spans
        while case .text(let text)? = spans.first {
            let trimmed = String(text.drop(while: \.isWhitespace))
            if !trimmed.isEmpty { spans[0] = .text(trimmed); break }
            spans.removeFirst()
        }
        while case .text(let text)? = spans.last {
            var trimmed = text
            while trimmed.last?.isWhitespace == true { trimmed.removeLast() }
            if !trimmed.isEmpty { spans[spans.count - 1] = .text(trimmed); break }
            spans.removeLast()
        }
        return spans
    }

    /// `![alt](source)` for an image run whose source is safe to load.
    private static func imageMarkdown(for run: RustRichMarkdownInlineRunDTO, in richText: RustRichMarkdownTextDTO) -> String? {
        guard let idx = run.imageIndex, richText.links.indices.contains(idx) else { return nil }
        let link = richText.links[idx]
        let safeHref: String
        switch link.target {
        case .web(let url): safeHref = url
        case .blocked(let isDangerous):
            guard !isDangerous, case .file = ThreadFeedLink.classify(link.href) else { return nil }
            safeHref = link.href
        case .file, .relative: safeHref = link.href
        default: return nil
        }
        return "![\(sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd))](\(safeHref))"
    }

    private static func reconstructedImagesOnlyMarkdown(from richText: RustRichMarkdownTextDTO) -> String? {
        var parts: [String] = []
        for run in richText.runs {
            switch run.kind {
            case .image:
                guard let image = imageMarkdown(for: run, in: richText) else { return nil }
                parts.append(image)
            case .softBreak, .hardBreak: continue
            case .text:
                let slice = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                guard slice.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            default: return nil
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

    static func appendInlineFallback(
        for kind: RustRichMarkdownNodeKindDTO,
        preserveSoftBreaks: Bool,
        separator: String,
        into spans: inout [MarkdownInlineSpan],
        hasContentPrefixOnly: Bool = false
    ) {
        func appendWithSeparator(_ next: [MarkdownInlineSpan]) {
            guard !next.isEmpty else { return }
            if !spans.isEmpty && !hasContentPrefixOnly { spans.append(.text(separator)) }
            spans.append(contentsOf: next)
        }
        switch kind {
        case .paragraph(let text), .heading(_, let text):
            appendWithSeparator(convertInlineText(text, preserveSoftBreaks: preserveSoftBreaks))
        case .codeBlock(_, let code, _):
            let trimmed = code.trimmingCharacters(in: .newlines)
            if !trimmed.isEmpty { appendWithSeparator([.inlineCode(trimmed)]) }
        case .mathBlock(let tex):
            let trimmed = tex.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty { appendWithSeparator([rendersMath ? .inlineMath(trimmed) : .text(mathSource(trimmed))]) }
        case .table(_, let header, let rows):
            let lines = ([header] + rows).map { $0.map(\.text).joined(separator: " | ") }.filter { !$0.isEmpty }
            if !lines.isEmpty { appendWithSeparator([.text(lines.joined(separator: "\n"))]) }
        case .details(let summary, let summaryText, _):
            if let summaryText { appendWithSeparator(convertInlineText(summaryText, preserveSoftBreaks: preserveSoftBreaks)) }
            else if !summary.isEmpty { appendWithSeparator([.bold(summary)]) }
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
            if let taskChecked { itemSpans.append(.text(taskChecked ? "☑ " : "☐ ")) }
            var nestedSublists: [(Int, Bool, Int)] = []
            for childIdx in (idx + 1)..<nodes.count where nodes[childIdx].parent == idx {
                switch nodes[childIdx].kind {
                case .listBlock(let childOrdered, let childStart):
                    nestedSublists.append((childIdx, childOrdered, max(1, childStart)))
                case .blockQuote:
                    let (_, quotedSpans) = collectQuotedText(nodes: nodes, ancestorIndex: childIdx, preserveSoftBreaks: preserveSoftBreaks)
                    if !quotedSpans.isEmpty {
                        if !itemSpans.isEmpty, !(itemSpans.count == 1 && taskChecked != nil) { itemSpans.append(.text("\n")) }
                        itemSpans.append(contentsOf: quotedSpans)
                    }
                default:
                    let prefixOnly = itemSpans.count == 1 && taskChecked != nil
                    appendInlineFallback(
                        for: nodes[childIdx].kind, preserveSoftBreaks: preserveSoftBreaks,
                        separator: "\n", into: &itemSpans, hasContentPrefixOnly: prefixOnly
                    )
                }
            }
            let currentNumber = ordered ? nextNumber : 0
            let marker = ordered ? "\(currentNumber)." : (indentLevel % 2 == 0 ? "•" : "◦")
            nextNumber += 1
            result.append(FlattenedListItem(
                indentLevel: indentLevel, number: currentNumber, marker: marker,
                text: flattenedText(from: itemSpans, fallback: ""), spans: itemSpans
            ))
            for (subIdx, subOrdered, subStart) in nestedSublists {
                result.append(contentsOf: collectListItems(
                    nodes: nodes, listIndex: subIdx, ordered: subOrdered,
                    start: subStart, indentLevel: indentLevel + 1, preserveSoftBreaks: preserveSoftBreaks
                ))
            }
        }
        return result
    }

    static func collectQuotedText(
        nodes: [RustRichMarkdownBlockNodeDTO],
        ancestorIndex: Int,
        preserveSoftBreaks: Bool
    ) -> (String, [MarkdownInlineSpan]) {
        var spans: [MarkdownInlineSpan] = []
        for idx in (ancestorIndex + 1)..<nodes.count where isDescendant(idx, of: ancestorIndex, in: nodes) {
            appendInlineFallback(for: nodes[idx].kind, preserveSoftBreaks: preserveSoftBreaks, separator: "\n\n", into: &spans)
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

    static func flattenedText(from spans: [MarkdownInlineSpan], fallback: String) -> String {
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

    static func sliceUTF8(_ text: String, byteStart: Int, byteEnd: Int) -> String {
        let utf8 = text.utf8
        let count = utf8.count
        let clampedStart = max(0, min(byteStart, count))
        let clampedEnd = max(clampedStart, min(byteEnd, count))
        guard clampedStart < clampedEnd else { return "" }
        let startIdx = utf8.index(utf8.startIndex, offsetBy: clampedStart)
        let endIdx = utf8.index(utf8.startIndex, offsetBy: clampedEnd)
        return String(decoding: utf8[startIdx..<endIdx], as: UTF8.self)
    }
}
