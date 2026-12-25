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
    private static let inlineCache = ThreadMarkdownBoundedCache<InlineCacheKey, InlineText>(capacity: 512)

    /// Parsed inline text: its spans, and the style bits and marks they carry beyond their case.
    struct InlineText: Sendable {
        let spans: [MarkdownInlineSpan]
        let styles: MarkdownSpanStyles
    }

    /// Settings > Appearance > Render math. Off leaves formulas as the text they were written in, as RN does.
    static var rendersMath: Bool { GoatReadingPreferences.shared.rendersMath }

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

    static func inlineCacheStats() -> (hits: Int, misses: Int, count: Int) { inlineCache.stats() }

    /// A `transient` text belongs to a reply that is still being written, and does not push a settled one out of the cache.
    public static func parseInlineSpansCached(
        _ source: String,
        preserveSoftBreaks: Bool = true,
        transient: Bool = false
    ) -> [MarkdownInlineSpan] {
        parseInlineTextCached(source, preserveSoftBreaks: preserveSoftBreaks, transient: transient).spans
    }

    static func parseInlineTextCached(_ source: String, preserveSoftBreaks: Bool = true, transient: Bool = false) -> InlineText {
        guard !source.isEmpty else { return InlineText(spans: [], styles: [:]) }
        let key = InlineCacheKey(source: source, preserveSoftBreaks: preserveSoftBreaks)
        if let cached = inlineCache.get(key) { return cached }
        let parsed = parseInlineSpansUncached(source, preserveSoftBreaks: preserveSoftBreaks)
        let text = InlineText(spans: parsed.spans, styles: parsed.styles)
        if !transient { inlineCache.set(key, value: text) }
        return text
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
        guard let ffiDoc = try? GoatClientCore.parseRichMarkdownWithOptions(text: InlineMarkScanner.guardingEscapes(markdown), options: options) else {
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
        parseInlineSpansUncached(source, preserveSoftBreaks: preserveSoftBreaks).spans
    }
    #endif

    private static func parseDocumentUncached(
        _ markdown: String,
        preserveSoftBreaks: Bool
    ) -> RustRichMarkdownParsedDocument {
        #if canImport(GoatClientCore)
        var options = GoatClientCore.defaultRichMarkdownOptions()
        options.enableMath = rendersMath
        if let ffiDoc = try? GoatClientCore.parseRichMarkdownWithOptions(text: InlineMarkScanner.guardingEscapes(markdown), options: options) {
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
    ) -> [RichMarkdownSpan] {
        #if canImport(GoatClientCore)
        let options = FfiRichMarkdownOptions(
            maskFrontmatter: false,
            enableDetails: false,
            enableMath: rendersMath,
            enableGithubAlerts: false
        )
        guard let ffiDoc = try? GoatClientCore.parseRichMarkdownWithOptions(text: InlineMarkScanner.guardingEscapes(source), options: options),
              !ffiDoc.blocks.isEmpty
        else {
            return InlineMarkSpans.applied(to: [.text(InlineMarkScanner.guardingEscapes(source))])
        }
        var combined: [RichMarkdownSpan] = []
        var allParagraphs = true
        for block in ffiDoc.blocks {
            guard block.nodes.count == 1,
                  case .paragraph(text: let richText) = block.nodes[0].kind
            else {
                allParagraphs = false
                break
            }
            if !combined.isEmpty { combined.append(.text("\n\n")) }
            combined.append(contentsOf: richSpans(mapFFIText(richText), preserveSoftBreaks: preserveSoftBreaks))
        }
        if allParagraphs { return combined }
        let dto = mapFFIDocument(ffiDoc, sourceMarkdown: source)
        var flattened: [RichMarkdownSpan] = []
        for node in dto.blocks.flatMap(\.nodes) {
            let next = inlineFallback(for: node.kind, preserveSoftBreaks: preserveSoftBreaks)
            if !flattened.isEmpty, !next.isEmpty { flattened.append(.text("\n")) }
            flattened.append(contentsOf: next)
        }
        return flattened.isEmpty ? InlineMarkSpans.applied(to: [.text(InlineMarkScanner.guardingEscapes(source))]) : flattened
        #else
        let spans = InlineMarkdownParser.parseCached(InlineMarkScanner.guardingEscapes(source))
        let shown: [MarkdownInlineSpan] = rendersMath ? spans : spans.reduce(into: []) { result, span in
            if case .inlineMath(let tex) = span { appendMathSource("$\(tex)$", to: &result) }
            else if case .text(let text) = span { appendMathSource(text, to: &result) }
            else { result.append(span) }
        }
        return InlineMarkSpans.applied(to: shown.map { RichMarkdownSpan(span: $0) })
        #endif
    }

    /// A display formula as written. The streaming session always parses math, so its formulas are turned back here.
    static func mathSource(_ tex: String) -> String { "$$\n\(tex)\n$$" }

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
        RustRichMarkdownProjection(document, preserveSoftBreaks: preserveSoftBreaks).document
    }

    public static func convertInlineText(
        _ richText: RustRichMarkdownTextDTO,
        preserveSoftBreaks: Bool
    ) -> [MarkdownInlineSpan] {
        richSpans(richText, preserveSoftBreaks: preserveSoftBreaks).spans
    }

    static func richSpans(_ richText: RustRichMarkdownTextDTO, preserveSoftBreaks: Bool) -> [RichMarkdownSpan] {
        markedSpans(richText, preserveSoftBreaks: preserveSoftBreaks, keepsImages: false)
    }

    private static func markedSpans(_ richText: RustRichMarkdownTextDTO, preserveSoftBreaks: Bool, keepsImages: Bool) -> [RichMarkdownSpan] {
        let text = richText.restoringEscapesInCode().releasingMarkEndFromBareLinks()
        return InlineMarkSpans.applied(to: parsedSpans(text, preserveSoftBreaks: preserveSoftBreaks, keepsImages: keepsImages))
    }

    /// In front of the Markdown of an image that is kept as a span of code, which marks do not read. The parser lets no NUL through.
    private static let keptImage = "\0"

    /// The spans as parsed, with mark syntax still in their text.
    private static func parsedSpans(_ richText: RustRichMarkdownTextDTO, preserveSoftBreaks: Bool, keepsImages: Bool) -> [RichMarkdownSpan] {
        guard !richText.runs.isEmpty else {
            return richText.text.isEmpty ? [] : [.text(richText.text)]
        }
        var spans: [RichMarkdownSpan] = []
        spans.reserveCapacity(richText.runs.count)
        func mathSpan(_ tex: String) -> MarkdownInlineSpan { rendersMath ? .inlineMath(tex) : .text("$\(tex)$") }

        func appendSpan(_ span: MarkdownInlineSpan, style: UInt8 = 0) {
            if case .text(let next) = span {
                guard !next.isEmpty else { return }
                if case .text(let prev)? = spans.last?.span {
                    spans[spans.count - 1] = .text(prev + next)
                    return
                }
            }
            spans.append(RichMarkdownSpan(span: span, style: style))
        }

        /// A run that belongs to a link is the link's label, whatever its style; false when the link is blocked.
        func appendLink(_ run: RustRichMarkdownInlineRunDTO, label: String) -> Bool {
            guard let linkIdx = run.linkIndex, richText.links.indices.contains(linkIdx),
                  let link = resolveLinkSpan(label: label, link: richText.links[linkIdx], style: run.style) else { return false }
            let isCode = run.kind == .code ? RustRichMarkdownStyle.code : 0
            appendSpan(link, style: isCode | (run.style & ~RustRichMarkdownStyle.strong))
            return true
        }

        /// A blocked link is text. After ":mark" its brackets were those of a mark, so they come back.
        var markedLink: Int?
        for run in richText.runs {
            if markedLink != nil, run.linkIndex != markedLink {
                appendSpan(.text("]"))
                markedLink = nil
            }
            if markedLink == nil, let index = run.linkIndex, richText.links.indices.contains(index), case .blocked = richText.links[index].target,
               let last = spans.last?.span, InlineMarkSpans.isMarkWord(last) {
                appendSpan(.text("["))
                markedLink = index
            }
            switch run.kind {
            case .softBreak:
                appendSpan(.text(preserveSoftBreaks ? "\n" : " "))
            case .hardBreak:
                appendSpan(.text("\n"))
            case .displayMath:
                let tex = displayTeX(run, in: richText)
                if !tex.isEmpty { appendSpan(mathSpan(tex)) }
            case .inlineMath:
                if let mathIdx = run.mathIndex, richText.mathRanges.indices.contains(mathIdx) {
                    appendSpan(mathSpan(richText.mathRanges[mathIdx].tex))
                } else {
                    let raw = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                    if !raw.isEmpty { appendSpan(mathSpan(raw)) }
                }
            case .code:
                let slice = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                guard !slice.isEmpty, !appendLink(run, label: slice) else { continue }
                appendSpan(.inlineCode(slice), style: run.style & RustRichMarkdownStyle.strikethrough)
            case .image:
                if keepsImages, let image = imageMarkdown(for: run, in: richText), ThreadMarkdownImage.imagesOnly(in: image) != nil {
                    appendSpan(.inlineCode(keptImage + image))
                    continue
                }
                let slice = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                if !slice.isEmpty { appendSpan(.text(slice)) }
            case .text:
                let slice = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
                guard !slice.isEmpty else { continue }
                guard !appendLink(run, label: slice) else { continue }
                let span = styledTextSpan(slice, style: run.style)
                // Struck text can be bold or italic as well, which its case does not say.
                let isStruck = if case .strikethrough = span { true } else { false }
                appendSpan(span, style: isStruck ? run.style & ~RustRichMarkdownStyle.strikethrough : 0)
            }
        }
        if markedLink != nil { appendSpan(.text("]")) }
        return spans
    }

    /// The formula of a display math run. In a quote the parser's TeX keeps the `>` of every line, and only the
    /// paragraph's text is free of them.
    static func displayTeX(_ run: RustRichMarkdownInlineRunDTO, in richText: RustRichMarkdownTextDTO) -> String {
        let raw = sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        for (open, close) in [("$$", "$$"), ("\\[", "\\]")] where raw.count >= 4 && raw.hasPrefix(open) && raw.hasSuffix(close) {
            return raw.dropFirst(2).dropLast(2).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard let index = run.mathIndex, richText.mathRanges.indices.contains(index) else { return raw }
        return richText.mathRanges[index].tex
    }

    /// The feed's own link to a thread. The id is encoded, so that reading the link gives the same id back.
    static func threadReferenceURL(_ threadID: String) -> String {
        "goat-thread://v1/" + (threadID.addingPercentEncoding(withAllowedCharacters: threadIDCharacters) ?? threadID)
    }

    private static let threadIDCharacters = CharacterSet.urlPathAllowed.union(CharacterSet(charactersIn: ":")).subtracting(CharacterSet(charactersIn: "/"))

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
            let urlString = link.href.lowercased().hasPrefix("goat-thread://") ? link.href : threadReferenceURL(threadID)
            return .threadReference(label: label, urlString: urlString)
        case .web(let url):
            return makeLink(url)
        case .email(let address):
            return makeLink(address.lowercased().hasPrefix("mailto:") ? address : "mailto:\(address)")
        case .file(let path, let line):
            if case .file = ThreadFeedLink.classify(link.href) { return makeLink(link.href) }
            return makeLink(line.map { "\(path):\($0)" } ?? path)
        case .context(let href) where GoatArtifactLink(href) != nil:
            return .threadReference(label: GoatArtifactLink.chipLabel(label, href: href), urlString: href)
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
    static func splitMixedImageParagraph(
        _ richText: RustRichMarkdownTextDTO,
        blockID: Int,
        preserveSoftBreaks: Bool,
        document: inout RustRichMarkdownParsedDocument
    ) -> [MarkdownBlock]? {
        guard richText.runs.contains(where: { $0.kind == .image }), !richText.text.contains("::artifact-template") else { return nil }
        enum Piece { case text([RichMarkdownSpan]), images([String]) }
        var pieces: [Piece] = []
        var pending: [RichMarkdownSpan] = []
        func flushText() {
            let spans = trimmingOuterWhitespace(pending)
            if !spans.isEmpty { pieces.append(.text(spans)) }
            pending = []
        }
        // Marks are read before the cut: one can start before an image and end behind it.
        for span in markedSpans(richText, preserveSoftBreaks: preserveSoftBreaks, keepsImages: true) {
            guard case .inlineCode(let code) = span.span, code.hasPrefix(keptImage) else {
                pending.append(span)
                continue
            }
            let image = String(code.dropFirst(keptImage.count))
            flushText()
            if case .images(let earlier)? = pieces.last {
                pieces[pieces.count - 1] = .images(earlier + [image])
            } else {
                pieces.append(.images([image]))
            }
        }
        flushText()
        // A mark around nothing but an image leaves only the image.
        let isImage = if case .images? = pieces.first { InlineMarkScanner.mayContain(richText.text) } else { false }
        guard pieces.count > 1 || isImage else { return nil }
        return pieces.enumerated().map { index, piece in
            // The first piece keeps the block's ID. The others get negative IDs made from it, so they stay the same while
            // a reply streams and never equal the ID of another block.
            let id = index == 0 ? blockID : -(blockID * 100_000 + index)
            switch piece {
            case .text(let spans):
                document.inlineSpansByBlockID[id] = spans.spans
                if !spans.styles.isEmpty { document.inlineStylesByBlockID[id] = spans.styles }
                return .paragraph(id: id, text: flattenedText(from: spans.spans, fallback: ""))
            case .images(let images):
                return .paragraph(id: id, text: images.joined(separator: "\n"))
            }
        }
    }

    private static func trimmingOuterWhitespace(_ spans: [RichMarkdownSpan]) -> [RichMarkdownSpan] {
        var spans = spans
        while case .text(let text)? = spans.first?.span {
            let trimmed = String(text.drop(while: \.isWhitespace))
            if !trimmed.isEmpty { spans[0].span = .text(trimmed); break }
            spans.removeFirst()
        }
        while case .text(let text)? = spans.last?.span {
            var trimmed = text
            while trimmed.last?.isWhitespace == true { trimmed.removeLast() }
            if !trimmed.isEmpty { spans[spans.count - 1].span = .text(trimmed); break }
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
        return "![\(InlineMarkScanner.strip(sliceUTF8(richText.text, byteStart: run.byteStart, byteEnd: run.byteEnd)))](\(safeHref))"
    }

    static func reconstructedImagesOnlyMarkdown(from richText: RustRichMarkdownTextDTO) -> String? {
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

    /// A node's own content as inline text, for callers that show a block's text only.
    static func inlineFallback(for kind: RustRichMarkdownNodeKindDTO, preserveSoftBreaks: Bool) -> [RichMarkdownSpan] {
        switch kind {
        case .paragraph(let text), .heading(_, let text):
            return richSpans(text, preserveSoftBreaks: preserveSoftBreaks)
        case .codeBlock(_, let code, _):
            let trimmed = code.trimmingCharacters(in: .newlines)
            return trimmed.isEmpty ? [] : [RichMarkdownSpan(span: .inlineCode(trimmed))]
        case .mathBlock(let tex):
            let trimmed = tex.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { return [] }
            return [RichMarkdownSpan(span: rendersMath ? .inlineMath(trimmed) : .text(mathSource(trimmed)))]
        case .table(_, let header, let rows):
            let lines = ([header] + rows).map { $0.map { InlineMarkScanner.strip($0.text) }.joined(separator: " | ") }.filter { !$0.isEmpty }
            return lines.isEmpty ? [] : [.text(lines.joined(separator: "\n"))]
        case .details(let summary, let summaryText, _):
            if let summaryText { return richSpans(summaryText, preserveSoftBreaks: preserveSoftBreaks) }
            return summary.isEmpty ? [] : [RichMarkdownSpan(span: .bold(InlineMarkScanner.strip(summary)))]
        case .thematicBreak:
            return [.text("───")]
        case .blockQuote, .listBlock, .listItem:
            return []
        }
    }

    /// Everything below a quote as text, its blocks a blank line apart.
    static func quotedSpans(
        nodes: [RustRichMarkdownBlockNodeDTO], ancestorIndex: Int, preserveSoftBreaks: Bool
    ) -> [RichMarkdownSpan] {
        var spans: [RichMarkdownSpan] = []
        for idx in (ancestorIndex + 1)..<nodes.count where isDescendant(idx, of: ancestorIndex, in: nodes) {
            let next = inlineFallback(for: nodes[idx].kind, preserveSoftBreaks: preserveSoftBreaks)
            if !spans.isEmpty, !next.isEmpty { spans.append(.text("\n\n")) }
            spans.append(contentsOf: next)
        }
        return spans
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
