import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

extension NSAttributedString.Key {
    /// Marks contiguous blockquote character ranges so `SelectableMarkdownTextView` can draw the
    /// RN 1:1 rounded surface and hairline border behind quotes while keeping cross-block selection.
    static let goatBlockquoteSurface = NSAttributedString.Key("GoatMobileiOS.BlockquoteSurface")
}

extension ThreadMarkdownProseGroupBuilder {
    /// Builds (or retrieves from the bounded LRU cache) a single unified `NSAttributedString`
    /// representing every prose entry in `entries`, along with per-link context menus and menu-only hrefs.
    /// With `live`, the text belongs to a reply that is still being written: the caches are read but not filled, and the
    /// blocks that did not change are taken from the last build.
    @MainActor
    static func buildProseResult(
        entries: [ThreadMarkdownProseEntry],
        rustDoc: RustRichMarkdownParsedDocument?,
        palette: GoatColorPalette,
        isMutedProse: Bool,
        insideBorderedSurface: Bool,
        fontSize: CGFloat = ThreadRNFeedStyle.bodyFontSize,
        maxWidth: CGFloat = 0,
        workspaceRoot: String? = nil,
        canOpenFeedFile: Bool = true,
        canOpenFeedMedia: Bool = false,
        live: ThreadMarkdownLiveProse? = nil
    ) -> ThreadMarkdownProseRenderResult {
        let paletteKey = ThreadMarkdownPaletteKey(palette: palette, insideBorderedSurface: insideBorderedSurface)
        let segmentHash = computeSegmentHash(entries: entries)
        let precomputedDigest = computePrecomputedDigest(entries: entries, rustDoc: rustDoc)
        let widthBucket = (maxWidth.isFinite && maxWidth > 0) ? Int(maxWidth.rounded()) : 0
        let cacheKey = ThreadMarkdownProseCacheKey(
            segmentHash: segmentHash,
            entries: entries,
            precomputedDigest: precomputedDigest,
            paletteKey: paletteKey,
            fontSize: fontSize,
            maxWidthBucket: widthBucket,
            isMutedProse: isMutedProse,
            insideBorderedSurface: insideBorderedSurface,
            canOpenFeedFile: canOpenFeedFile,
            canOpenFeedMedia: canOpenFeedMedia,
            workspaceRoot: workspaceRoot
        )
        live?.forgetIfMathChanged()
        if let last = live?.result, last.cacheKey == cacheKey { return last }
        if let cached = cache.get(cacheKey) {
            return cached
        }

        let context = AttributedBuildContext(
            palette: palette,
            isMutedProse: isMutedProse,
            insideBorderedSurface: insideBorderedSurface,
            bodyFontSize: fontSize,
            workspaceRoot: workspaceRoot,
            canOpenFeedFile: canOpenFeedFile,
            canOpenFeedMedia: canOpenFeedMedia,
            live: live
        )

        let shared = live?.sharedBlockCount(with: cacheKey) ?? 0
        var stops = Array(live?.stops.prefix(shared) ?? [])
        let output = NSMutableAttributedString()
        if let stop = stops.last, let last = live?.result {
            output.append(last.attributedString.attributedSubstring(from: NSRange(location: 0, length: stop.length)))
        }
        var menusByKey = stops.last?.menusByKey ?? [:]
        var menuOnlyLinks = stops.last?.menuOnlyLinks ?? []

        for (entryIndex, entry) in entries.enumerated().dropFirst(shared) {
            let isFirstEntry = entryIndex == 0
            let isLastEntry = entryIndex == entries.count - 1
            let previousWasQuote: Bool = if entryIndex > 0, case .block(.blockquote) = entries[entryIndex - 1] {
                true
            } else {
                false
            }
            appendEntry(
                entry,
                isFirstEntry: isFirstEntry,
                isLastEntry: isLastEntry,
                previousWasQuote: previousWasQuote,
                rustDoc: rustDoc,
                context: context,
                to: output,
                menusByKey: &menusByKey,
                menuOnlyLinks: &menuOnlyLinks
            )
            // Before the length is kept: the last block is built again with the next piece, so nothing is lost.
            if live != nil, isLastEntry { output.dropPartialMarkOpener() }
            if live != nil { stops.append(.init(length: output.length, menusByKey: menusByKey, menuOnlyLinks: menuOnlyLinks)) }
        }

        let immutable = NSAttributedString(attributedString: output)
        let result = ThreadMarkdownProseRenderResult(
            attributedString: immutable,
            menusByKey: menusByKey,
            menuOnlyLinks: menuOnlyLinks,
            cacheKey: cacheKey
        )
        if let live { live.keep(result, stops: stops) } else { cache.set(cacheKey, value: result) }
        return result
    }

    // MARK: - Block Appenders

    private struct AttributedBuildContext {
        let palette: GoatColorPalette
        let isMutedProse: Bool
        let insideBorderedSurface: Bool
        let bodyFontSize: CGFloat
        let workspaceRoot: String?
        let canOpenFeedFile: Bool
        let canOpenFeedMedia: Bool
        let live: ThreadMarkdownLiveProse?

        @MainActor
        func spans(for source: String) -> [MarkdownInlineSpan] {
            live?.spans(for: source) ?? RustRichMarkdownBridge.parseInlineSpansCached(source)
        }

        /// The styles that belong to `spans(for:)`.
        @MainActor
        func styles(for source: String) -> MarkdownSpanStyles {
            guard InlineMarkScanner.mayContain(source) else { return [:] }
            return RustRichMarkdownBridge.parseInlineTextCached(source, transient: live != nil).styles
        }

        /// A block's spans with their styles, both from the parsed document or both read here.
        @MainActor
        func inline(_ id: Int, _ source: String, in document: RustRichMarkdownParsedDocument?) -> (spans: [MarkdownInlineSpan], styles: MarkdownSpanStyles) {
            if let spans = document?.inlineSpansByBlockID[id] { return (spans, document?.inlineStylesByBlockID[id] ?? [:]) }
            return (spans(for: source), styles(for: source))
        }

        var baseColor: ThreadMarkdownPlatformColor {
            platformColor(isMutedProse ? palette.foregroundMuted.color : palette.foreground.color)
        }

        var mutedColor: ThreadMarkdownPlatformColor { platformColor(palette.foregroundMuted.color) }
        var focusColor: ThreadMarkdownPlatformColor { platformColor(palette.focus.color) }
        var foregroundColor: ThreadMarkdownPlatformColor { platformColor(palette.foreground.color) }
        var iconMutedColor: ThreadMarkdownPlatformColor { platformColor(palette.iconMuted.color) }

        var inlineCodeBackground: ThreadMarkdownPlatformColor {
            let hex = insideBorderedSurface
                ? ThreadRNFeedStyle.userBubbleInlineCodeBg(for: palette)
                : ThreadRNFeedStyle.mdCodeBg(for: palette)
            return platformColor(hex.color)
        }

        var chipBackground: ThreadMarkdownPlatformColor {
            platformColor(insideBorderedSurface ? palette.card.color : palette.groupedCard.color)
        }

        var bodyFont: ThreadMarkdownPlatformFont { .systemFont(ofSize: bodyFontSize, weight: .regular) }
        var bodyBoldFont: ThreadMarkdownPlatformFont { .systemFont(ofSize: bodyFontSize, weight: .semibold) }
        var inlineCodeFont: ThreadMarkdownPlatformFont { .monospacedSystemFont(ofSize: max(12, bodyFontSize - 1.5), weight: .regular) }
        var boldInlineCodeFont: ThreadMarkdownPlatformFont { .monospacedSystemFont(ofSize: max(12, bodyFontSize - 1.5), weight: .semibold) }
        var alertFont: ThreadMarkdownPlatformFont {
            .systemFont(ofSize: max(12, bodyFontSize * 12 / ThreadRNFeedStyle.bodyDesignSize), weight: .semibold)
        }
        var markerFont: ThreadMarkdownPlatformFont { .monospacedDigitSystemFont(ofSize: bodyFontSize, weight: .regular) }
        var chipFont: ThreadMarkdownPlatformFont { .systemFont(ofSize: max(12, bodyFontSize * 13 / 16), weight: .medium) }

        func headingFont(level: Int) -> ThreadMarkdownPlatformFont {
            let scale = bodyFontSize / ThreadRNFeedStyle.bodyFontSize
            let size = max(12, ThreadInlineMarkdownRenderer.headingFontSize(for: level) * scale)
            return .systemFont(ofSize: size, weight: .bold)
        }
    }

    @MainActor
    private static func appendEntry(
        _ entry: ThreadMarkdownProseEntry,
        isFirstEntry: Bool,
        isLastEntry: Bool,
        previousWasQuote: Bool,
        rustDoc: RustRichMarkdownParsedDocument?,
        context: AttributedBuildContext,
        to output: NSMutableAttributedString,
        menusByKey: inout [String: ThreadFeedLinkMenu],
        menuOnlyLinks: inout Set<String>
    ) {
        // Inter-block spacing lives strictly on `paragraphSpacingBefore` of each subsequent block's
        // first line (with `paragraphSpacing == 0` everywhere), so internal `\n` soft breaks inside a
        // paragraph, blockquote, or multi-line list item never pick up extra paragraph gaps.
        let leadingGap: CGFloat = isFirstEntry ? 0 : (previousWasQuote ? 14 : 8)

        /// The items with the markers of their numbers and levels; the parsed document knows better ones.
        func appendList(_ items: [(level: Int, marker: String, text: String)], id: Int) {
            let itemSpans = rustDoc?.listItemSpansByBlockID[id] ?? []
            let itemStyles = rustDoc?.listItemStylesByBlockID[id] ?? []
            let itemMarkers = rustDoc?.listItemMarkersByBlockID[id] ?? []
            let markers = items.indices.map { $0 < itemMarkers.count ? itemMarkers[$0] : items[$0].marker }
            let columns = rustDoc?.listItemColumnMarkersByBlockID[id]
                ?? MarkdownListColumns.widestMarkers(levels: items.map { max(0, $0.level) }, markers: markers)
            for (offset, item) in items.enumerated() {
                appendListItem(
                    marker: markers[offset],
                    columnMarker: offset < columns.count ? columns[offset] : markers[offset],
                    indentLevel: item.level,
                    spans: offset < itemSpans.count ? itemSpans[offset] : context.spans(for: item.text),
                    styles: offset < itemSpans.count ? (offset < itemStyles.count ? itemStyles[offset] : [:]) : context.styles(for: item.text),
                    spacingBefore: offset == 0 ? leadingGap : 4,
                    appendTrailingNewline: offset < items.count - 1 || !isLastEntry,
                    context: context,
                    to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
                )
            }
        }

        switch entry {
        case .syntheticParagraph(_, let text):
            let spans = context.spans(for: text)
            let firstStyle = makeProseParagraphStyle(lineSpacing: ThreadRNFeedStyle.bodyLineSpacing, spacingBefore: leadingGap)
            let contStyle = makeProseParagraphStyle(lineSpacing: ThreadRNFeedStyle.bodyLineSpacing, spacingBefore: 0)
            let lastStyle = appendInlineSpans(
                spans, styles: context.styles(for: text), baseFont: context.bodyFont, boldFont: context.bodyBoldFont, baseColor: context.baseColor,
                paragraphStyle: firstStyle, continuationStyle: contStyle, extraAttributes: [:], context: context,
                to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
            )
            if !isLastEntry {
                appendStyledNewline(font: context.bodyFont, paragraphStyle: lastStyle, to: output)
            }

        case .block(let block):
            switch block {
            case .heading(let id, let level, let text):
                let (spans, styles) = context.inline(id, text, in: rustDoc)
                let font = context.headingFont(level: level)
                let headingBump: CGFloat = isFirstEntry ? 0 : (level <= 2 ? 4 : 2)
                let firstStyle = makeProseParagraphStyle(lineSpacing: 3, spacingBefore: leadingGap + headingBump)
                let contStyle = makeProseParagraphStyle(lineSpacing: 3, spacingBefore: 0)
                let lastStyle = appendInlineSpans(
                    spans, styles: styles, baseFont: font, boldFont: font, baseColor: context.baseColor,
                    paragraphStyle: firstStyle, continuationStyle: contStyle, extraAttributes: [:], context: context,
                    to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
                )
                if !isLastEntry {
                    appendStyledNewline(font: font, paragraphStyle: lastStyle, to: output)
                }

            case .paragraph(let id, let text):
                let (spans, styles) = context.inline(id, text, in: rustDoc)
                let firstStyle = makeProseParagraphStyle(lineSpacing: ThreadRNFeedStyle.bodyLineSpacing, spacingBefore: leadingGap)
                let contStyle = makeProseParagraphStyle(lineSpacing: ThreadRNFeedStyle.bodyLineSpacing, spacingBefore: 0)
                let lastStyle = appendInlineSpans(
                    spans, styles: styles, baseFont: context.bodyFont, boldFont: context.bodyBoldFont, baseColor: context.baseColor,
                    paragraphStyle: firstStyle, continuationStyle: contStyle, extraAttributes: [:], context: context,
                    to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
                )
                if !isLastEntry {
                    appendStyledNewline(font: context.bodyFont, paragraphStyle: lastStyle, to: output)
                }

            case .bulletList(let id, let items):
                appendList(items.map { (0, "•", $0) }, id: id)

            case .nestedBulletList(let id, let items):
                appendList(items.map { ($0.indentLevel, $0.indentLevel % 2 == 0 ? "•" : "◦", $0.text) }, id: id)

            case .orderedList(let id, let startIndex, let items):
                appendList(items.enumerated().map { (0, "\($0 + startIndex).", $1) }, id: id)

            case .nestedOrderedList(let id, let items):
                appendList(items.map { item in
                    (item.indentLevel, item.number > 0 ? "\(item.number)." : (item.indentLevel % 2 == 0 ? "•" : "◦"), item.text)
                }, id: id)

            case .blockquote(let id, let text):
                let alert = rustDoc?.blockquoteAlertByBlockID[id]
                let (spans, styles) = context.inline(id, text, in: rustDoc)
                let quoteTag: [NSAttributedString.Key: Any] = [.goatBlockquoteSurface: true]
                let quoteLeadingGap: CGFloat = isFirstEntry ? 6 : 14
                var lastQuoteStyle = makeQuoteParagraphStyle(spacingBefore: quoteLeadingGap)

                if let alert {
                    var alertAttrs: [NSAttributedString.Key: Any] = [
                        .font: context.alertFont,
                        .foregroundColor: context.foregroundColor,
                        .paragraphStyle: lastQuoteStyle,
                        .goatBlockquoteSurface: true,
                    ]
                    output.append(NSAttributedString(string: alert.label, attributes: alertAttrs))
                    if !spans.isEmpty {
                        alertAttrs[.paragraphStyle] = makeQuoteParagraphStyle(spacingBefore: 0)
                        output.append(NSAttributedString(string: "\n", attributes: alertAttrs))
                    }
                }

                if !spans.isEmpty {
                    let firstStyle = makeQuoteParagraphStyle(spacingBefore: alert != nil ? 4 : quoteLeadingGap)
                    let contStyle = makeQuoteParagraphStyle(spacingBefore: 0)
                    lastQuoteStyle = appendInlineSpans(
                        spans, styles: styles, baseFont: context.bodyFont, boldFont: context.bodyBoldFont, baseColor: context.mutedColor,
                        paragraphStyle: firstStyle, continuationStyle: contStyle, extraAttributes: quoteTag, context: context,
                        to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
                    )
                }
                if !isLastEntry {
                    appendStyledNewline(font: context.bodyFont, paragraphStyle: lastQuoteStyle, to: output)
                }

            case .codeBlock, .table, .details, .mathBlock, .horizontalRule:
                break
            }
        }
    }

    private static func appendStyledNewline(
        font: ThreadMarkdownPlatformFont,
        paragraphStyle: NSParagraphStyle,
        to output: NSMutableAttributedString
    ) {
        output.append(NSAttributedString(string: "\n", attributes: [
            .font: font,
            .paragraphStyle: paragraphStyle,
        ]))
    }

    @MainActor
    private static func appendListItem(
        marker: String,
        columnMarker: String,
        indentLevel: Int,
        spans: [MarkdownInlineSpan],
        styles: MarkdownSpanStyles,
        spacingBefore: CGFloat,
        appendTrailingNewline: Bool,
        context: AttributedBuildContext,
        to output: NSMutableAttributedString,
        menusByKey: inout [String: ThreadFeedLinkMenu],
        menuOnlyLinks: inout Set<String>
    ) {
        let baseIndent = levelIndent(indentLevel)
        let markerColumn = markerColumnWidth(for: columnMarker, bodyFontSize: context.bodyFontSize)
        let headIndent = baseIndent + markerColumn

        let style = NSMutableParagraphStyle()
        style.lineSpacing = ThreadRNFeedStyle.bodyLineSpacing
        style.paragraphSpacingBefore = spacingBefore
        style.paragraphSpacing = 0
        // An item that goes on after a block has no marker, and its text starts where the item's text does.
        style.firstLineHeadIndent = marker.isEmpty ? headIndent : baseIndent
        style.headIndent = headIndent
        style.tabStops = [NSTextTab(textAlignment: .left, location: headIndent)]
        style.defaultTabInterval = markerColumn
        style.lineBreakStrategy.insert(.hangulWordPriority)

        let continuation = NSMutableParagraphStyle()
        continuation.lineSpacing = ThreadRNFeedStyle.bodyLineSpacing
        continuation.paragraphSpacingBefore = 0
        continuation.paragraphSpacing = 0
        continuation.firstLineHeadIndent = headIndent
        continuation.headIndent = headIndent
        continuation.tabStops = style.tabStops
        continuation.defaultTabInterval = markerColumn
        continuation.lineBreakStrategy.insert(.hangulWordPriority)

        if !marker.isEmpty {
            output.append(NSAttributedString(string: "\(marker)\t", attributes: [
                .font: context.markerFont,
                .foregroundColor: context.mutedColor,
                .paragraphStyle: style,
            ]))
        }

        let finalStyle = appendInlineSpans(
            spans, styles: styles, baseFont: context.bodyFont, boldFont: context.bodyBoldFont, baseColor: context.baseColor,
            paragraphStyle: style, continuationStyle: continuation, extraAttributes: [:], context: context,
            to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
        )
        if appendTrailingNewline {
            appendStyledNewline(font: context.bodyFont, paragraphStyle: finalStyle, to: output)
        }
    }

    @MainActor
    @discardableResult
    private static func appendInlineSpans(
        _ spans: [MarkdownInlineSpan],
        styles: MarkdownSpanStyles = [:],
        baseFont: ThreadMarkdownPlatformFont,
        boldFont: ThreadMarkdownPlatformFont,
        baseColor: ThreadMarkdownPlatformColor,
        paragraphStyle: NSParagraphStyle,
        continuationStyle: NSParagraphStyle,
        extraAttributes: [NSAttributedString.Key: Any],
        context: AttributedBuildContext,
        to output: NSMutableAttributedString,
        menusByKey: inout [String: ThreadFeedLinkMenu],
        menuOnlyLinks: inout Set<String>
    ) -> NSParagraphStyle {
        let menus = ThreadFeedLinkMenu.menus(
            in: spans, workspaceRoot: context.workspaceRoot,
            canOpenFile: context.canOpenFeedFile, canLoadMedia: context.canOpenFeedMedia
        )
        var spanMenuKeys = Set<String>()
        for menu in menus {
            let key = ThreadFeedLinkMenu.lookupKey(menu.id)
            spanMenuKeys.insert(key)
            if menusByKey[key] == nil { menusByKey[key] = menu }
            if ThreadInlineMarkdownRenderer.selectableLinkStyle(
                href: menu.id, hasMenu: true,
                canOpenFeedFile: context.canOpenFeedFile, canOpenFeedMedia: context.canOpenFeedMedia
            ) == .menuOnly {
                menuOnlyLinks.insert(key)
            }
        }

        var activeParagraphStyle = paragraphStyle
        func appendRun(_ string: String, attributes: [NSAttributedString.Key: Any]) {
            guard !string.isEmpty else { return }
            var merged = extraAttributes
            for (k, v) in attributes { merged[k] = v }

            if string.contains("\n") {
                let parts = string.split(separator: "\n", omittingEmptySubsequences: false)
                for (index, part) in parts.enumerated() {
                    if index > 0 {
                        var breakAttrs = merged
                        breakAttrs[.paragraphStyle] = activeParagraphStyle
                        output.append(NSAttributedString(string: "\n", attributes: breakAttrs))
                        activeParagraphStyle = continuationStyle
                    }
                    if !part.isEmpty {
                        var pieceAttrs = merged
                        pieceAttrs[.paragraphStyle] = activeParagraphStyle
                        output.append(NSAttributedString(string: String(part), attributes: pieceAttrs))
                    }
                }
            } else {
                merged[.paragraphStyle] = activeParagraphStyle
                output.append(NSAttributedString(string: string, attributes: merged))
            }
        }

        func italicAttributes(for font: ThreadMarkdownPlatformFont, color: ThreadMarkdownPlatformColor) -> [NSAttributedString.Key: Any] {
            let (resolved, needsObliqueness) = italicize(font)
            var attrs: [NSAttributedString.Key: Any] = [.font: resolved, .foregroundColor: color]
            if needsObliqueness { attrs[.obliqueness] = 0.2 }
            return attrs
        }

        for (index, span) in spans.enumerated() {
            let style = styles[index] ?? 0
            let mark = InlineMark(styleBits: style)
            let baseFont = mark.flatMap(context.palette.look)?.isBold == true ? boldFont : baseFont
            let start = output.length
            defer { mark?.apply(to: output, range: NSRange(location: start, length: output.length - start), palette: context.palette) }
            let isStruck = style & RustRichMarkdownStyle.strikethrough != 0
            switch span {
            case .text(let value):
                appendRun(value, attributes: [.font: baseFont, .foregroundColor: baseColor])
            case .bold(let value):
                appendRun(value, attributes: [.font: boldFont, .foregroundColor: baseColor])
            case .italic(let value):
                appendRun(value, attributes: italicAttributes(for: baseFont, color: baseColor))
            case .boldItalic(let value):
                appendRun(value, attributes: italicAttributes(for: boldFont, color: baseColor))
            case .strikethrough(let value):
                let font = style & RustRichMarkdownStyle.strong != 0 ? boldFont : baseFont
                var attrs: [NSAttributedString.Key: Any] = style & RustRichMarkdownStyle.emphasis != 0
                    ? italicAttributes(for: font, color: context.mutedColor) : [.font: font, .foregroundColor: context.mutedColor]
                attrs[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
                appendRun(value, attributes: attrs)
            case .inlineCode(let value):
                var attrs: [NSAttributedString.Key: Any] = [
                    .font: context.inlineCodeFont,
                    .foregroundColor: context.foregroundColor,
                    .backgroundColor: context.inlineCodeBackground,
                ]
                if context.canOpenFeedFile { attrs[.link] = ThreadInlineCodePath.href(value).flatMap(URL.init(string:)) }
                if isStruck { attrs[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
                appendRun(value, attributes: attrs)
            case .inlineMath(let value):
                output.append(NativeInlineMathAttachment.attributedString(
                    for: value, font: baseFont, color: baseColor, sourceFont: context.inlineCodeFont,
                    sourceColor: context.foregroundColor, sourceBackground: context.inlineCodeBackground,
                    attributes: extraAttributes.merging([.paragraphStyle: activeParagraphStyle]) { $1 }
                ))
            case .link(let label, let href), .boldLink(let label, let href):
                let isBoldLink: Bool = if case .boldLink = span { true } else { false }
                let isCode = style & RustRichMarkdownStyle.code != 0
                let regularFont = isCode ? context.inlineCodeFont : baseFont
                let strongFont = isCode ? context.boldInlineCodeFont : boldFont
                let linkFont: ThreadMarkdownPlatformFont = isBoldLink ? strongFont : regularFont
                func appendLabel(_ string: String, _ attributes: [NSAttributedString.Key: Any]) {
                    var attributes = attributes
                    if isCode, attributes[.backgroundColor] == nil { attributes[.backgroundColor] = context.inlineCodeBackground }
                    if isStruck { attributes[.strikethroughStyle] = NSUnderlineStyle.single.rawValue }
                    if style & RustRichMarkdownStyle.emphasis != 0, let font = attributes[.font] as? ThreadMarkdownPlatformFont {
                        let (slanted, needsObliqueness) = italicize(font)
                        attributes[.font] = slanted
                        if needsObliqueness { attributes[.obliqueness] = 0.2 }
                    }
                    appendRun(string, attributes: attributes)
                }
                let lookupKey = ThreadFeedLinkMenu.lookupKey(href)
                let hasMenu = spanMenuKeys.contains(lookupKey) || menusByKey[lookupKey] != nil
                switch ThreadInlineMarkdownRenderer.selectableLinkStyle(
                    href: href, hasMenu: hasMenu,
                    canOpenFeedFile: context.canOpenFeedFile, canOpenFeedMedia: context.canOpenFeedMedia
                ) {
                case .plain:
                    appendLabel(label, [.font: linkFont, .foregroundColor: baseColor])
                case .menuOnly:
                    var attrs: [NSAttributedString.Key: Any] = [.font: linkFont, .foregroundColor: baseColor]
                    if let url = URL(string: href) { attrs[.link] = url }
                    appendLabel(label, attrs)
                case .live:
                    ThreadMarkdownInlineAttachments.appendLiveLink(
                        label: label,
                        href: href,
                        isBold: isBoldLink,
                        baseFont: regularFont,
                        boldFont: strongFont,
                        palette: context.palette,
                        focusColor: context.focusColor,
                        chipBackground: context.chipBackground,
                        paragraphStyle: activeParagraphStyle,
                        extraAttributes: extraAttributes,
                        appendRun: appendLabel,
                        to: output
                    )
                }
            case .threadReference(let label, let href):
                ThreadMarkdownInlineAttachments.appendThreadReference(
                    label: label,
                    href: href,
                    chipFont: context.chipFont,
                    foregroundColor: context.foregroundColor,
                    iconMutedColor: context.iconMutedColor,
                    chipBackground: context.chipBackground,
                    paragraphStyle: activeParagraphStyle,
                    extraAttributes: extraAttributes,
                    appendRun: { str, attrs in appendRun(str, attributes: attrs) },
                    to: output
                )
            }
        }
        return activeParagraphStyle
    }

    /// Where a block inside a list item starts, which is where the item's text does.
    static func contentIndent(_ indent: MarkdownContentIndent, fontSize: CGFloat) -> CGFloat {
        levelIndent(indent.level) + markerColumnWidth(for: indent.marker, bodyFontSize: fontSize)
    }

    // MARK: - Paragraph Styles & Platform Typography Helpers

    private static func levelIndent(_ level: Int) -> CGFloat { CGFloat(min(max(level, 0), 4)) * 14 }

    private static func markerColumnWidth(for marker: String, bodyFontSize: CGFloat) -> CGFloat {
        let scale = max(1, bodyFontSize / ThreadRNFeedStyle.bodyDesignSize)
        let font = ThreadMarkdownPlatformFont.monospacedDigitSystemFont(ofSize: bodyFontSize, weight: .regular)
        let measured = ceil((marker as NSString).size(withAttributes: [.font: font]).width) + 8
        let isNumber = marker.last == "."
        return max((isNumber ? 24 : 20) * scale, measured)
    }

    private static func makeProseParagraphStyle(
        lineSpacing: CGFloat,
        spacingBefore: CGFloat
    ) -> NSParagraphStyle {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = lineSpacing
        style.paragraphSpacingBefore = spacingBefore
        style.paragraphSpacing = 0
        style.lineBreakStrategy.insert(.hangulWordPriority)
        return style
    }

    private static func makeQuoteParagraphStyle(spacingBefore: CGFloat) -> NSParagraphStyle {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = ThreadRNFeedStyle.bodyLineSpacing
        style.paragraphSpacingBefore = spacingBefore
        style.paragraphSpacing = 0
        style.firstLineHeadIndent = ThreadRNFeedStyle.blockquoteHorizontalPadding
        style.headIndent = ThreadRNFeedStyle.blockquoteHorizontalPadding
        style.tailIndent = -ThreadRNFeedStyle.blockquoteHorizontalPadding
        style.lineBreakStrategy.insert(.hangulWordPriority)
        return style
    }

    private static func platformColor(_ color: Color) -> ThreadMarkdownPlatformColor {
        #if canImport(UIKit)
        UIColor(color)
        #else
        NSColor(color)
        #endif
    }

    private static func italicize(_ font: ThreadMarkdownPlatformFont) -> (ThreadMarkdownPlatformFont, Bool) {
        #if canImport(UIKit)
        let traits = font.fontDescriptor.symbolicTraits.union(.traitItalic)
        if let descriptor = font.fontDescriptor.withSymbolicTraits(traits) {
            let candidate = UIFont(descriptor: descriptor, size: font.pointSize)
            return (candidate, !candidate.fontDescriptor.symbolicTraits.contains(.traitItalic))
        }
        return (font, true)
        #else
        let candidate = NSFontManager.shared.convert(font, toHaveTrait: .italicFontMask)
        return (candidate, !candidate.fontDescriptor.symbolicTraits.contains(.italic))
        #endif
    }
}
