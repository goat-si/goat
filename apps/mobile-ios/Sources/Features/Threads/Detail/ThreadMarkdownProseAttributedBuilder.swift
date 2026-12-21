import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

extension ThreadMarkdownProseGroupBuilder {
    /// Builds (or retrieves from the bounded LRU cache) a single unified `NSAttributedString`
    /// representing every prose entry in `entries`, along with per-link context menus and menu-only hrefs.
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
        canOpenFeedMedia: Bool = false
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
            canOpenFeedMedia: canOpenFeedMedia
        )

        let output = NSMutableAttributedString()
        var menusByKey: [String: ThreadFeedLinkMenu] = [:]
        var menuOnlyLinks = Set<String>()

        for (entryIndex, entry) in entries.enumerated() {
            let isFirstEntry = entryIndex == 0
            let isLastEntry = entryIndex == entries.count - 1
            appendEntry(
                entry,
                isFirstEntry: isFirstEntry,
                isLastEntry: isLastEntry,
                rustDoc: rustDoc,
                context: context,
                to: output,
                menusByKey: &menusByKey,
                menuOnlyLinks: &menuOnlyLinks
            )
        }

        let immutable = NSAttributedString(attributedString: output)
        let result = ThreadMarkdownProseRenderResult(
            attributedString: immutable,
            menusByKey: menusByKey,
            menuOnlyLinks: menuOnlyLinks,
            cacheKey: cacheKey
        )
        cache.set(cacheKey, value: result)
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
        var markerFont: ThreadMarkdownPlatformFont { .monospacedDigitSystemFont(ofSize: bodyFontSize, weight: .regular) }

        func headingFont(level: Int) -> ThreadMarkdownPlatformFont {
            let scale = bodyFontSize / ThreadRNFeedStyle.bodyFontSize
            let size = max(12, ThreadInlineMarkdownRenderer.headingFontSize(for: level) * scale)
            return .systemFont(ofSize: size, weight: .semibold)
        }
    }

    @MainActor
    private static func appendEntry(
        _ entry: ThreadMarkdownProseEntry,
        isFirstEntry: Bool,
        isLastEntry: Bool,
        rustDoc: RustRichMarkdownParsedDocument?,
        context: AttributedBuildContext,
        to output: NSMutableAttributedString,
        menusByKey: inout [String: ThreadFeedLinkMenu],
        menuOnlyLinks: inout Set<String>
    ) {
        let blockGap: CGFloat = isLastEntry ? 0 : 8
        switch entry {
        case .syntheticParagraph(_, let text):
            let spans = RustRichMarkdownBridge.parseInlineSpansCached(text)
            let style = makeProseParagraphStyle(lineSpacing: ThreadRNFeedStyle.bodyLineSpacing, spacingAfter: blockGap)
            appendInlineSpans(
                spans, baseFont: context.bodyFont, boldFont: context.bodyBoldFont, baseColor: context.baseColor,
                forceItalic: false, paragraphStyle: style, continuationStyle: nil, context: context,
                to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
            )
            if !isLastEntry {
                appendStyledNewline(font: context.bodyFont, paragraphStyle: style, to: output)
            }

        case .block(let block):
            switch block {
            case .heading(let id, let level, let text):
                let spans = rustDoc?.inlineSpansByBlockID[id] ?? RustRichMarkdownBridge.parseInlineSpansCached(text)
                let font = context.headingFont(level: level)
                let style = makeProseParagraphStyle(
                    lineSpacing: 3, spacingBefore: isFirstEntry ? 0 : (level <= 2 ? 4 : 2), spacingAfter: blockGap
                )
                appendInlineSpans(
                    spans, baseFont: font, boldFont: font, baseColor: context.baseColor,
                    forceItalic: false, paragraphStyle: style, continuationStyle: nil, context: context,
                    to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
                )
                if !isLastEntry {
                    appendStyledNewline(font: font, paragraphStyle: style, to: output)
                }

            case .paragraph(let id, let text):
                let spans = rustDoc?.inlineSpansByBlockID[id] ?? RustRichMarkdownBridge.parseInlineSpansCached(text)
                let style = makeProseParagraphStyle(lineSpacing: ThreadRNFeedStyle.bodyLineSpacing, spacingAfter: blockGap)
                appendInlineSpans(
                    spans, baseFont: context.bodyFont, boldFont: context.bodyBoldFont, baseColor: context.baseColor,
                    forceItalic: false, paragraphStyle: style, continuationStyle: nil, context: context,
                    to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
                )
                if !isLastEntry {
                    appendStyledNewline(font: context.bodyFont, paragraphStyle: style, to: output)
                }

            case .bulletList(let id, let items):
                let itemSpans = rustDoc?.listItemSpansByBlockID[id]
                for (offset, itemText) in items.enumerated() {
                    let isLastItem = offset == items.count - 1
                    let spans = itemSpans.flatMap { offset < $0.count ? $0[offset] : nil }
                        ?? RustRichMarkdownBridge.parseInlineSpansCached(itemText)
                    appendListItem(
                        marker: "•", indentLevel: 0, spans: spans,
                        spacingAfter: isLastItem ? blockGap : 4,
                        appendTrailingNewline: !isLastItem || !isLastEntry,
                        context: context,
                        to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
                    )
                }

            case .nestedBulletList(let id, let items):
                let itemSpans = rustDoc?.listItemSpansByBlockID[id]
                let itemMarkers = rustDoc?.listItemMarkersByBlockID[id]
                for (offset, item) in items.enumerated() {
                    let isLastItem = offset == items.count - 1
                    let marker = itemMarkers.flatMap { offset < $0.count ? $0[offset] : nil }
                        ?? (item.indentLevel % 2 == 0 ? "•" : "◦")
                    let spans = itemSpans.flatMap { offset < $0.count ? $0[offset] : nil }
                        ?? RustRichMarkdownBridge.parseInlineSpansCached(item.text)
                    appendListItem(
                        marker: marker, indentLevel: item.indentLevel, spans: spans,
                        spacingAfter: isLastItem ? blockGap : 4,
                        appendTrailingNewline: !isLastItem || !isLastEntry,
                        context: context,
                        to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
                    )
                }

            case .orderedList(let id, let startIndex, let items):
                let itemSpans = rustDoc?.listItemSpansByBlockID[id]
                for (offset, itemText) in items.enumerated() {
                    let isLastItem = offset == items.count - 1
                    let spans = itemSpans.flatMap { offset < $0.count ? $0[offset] : nil }
                        ?? RustRichMarkdownBridge.parseInlineSpansCached(itemText)
                    appendListItem(
                        marker: "\(startIndex + offset).", indentLevel: 0, spans: spans,
                        spacingAfter: isLastItem ? blockGap : 4,
                        appendTrailingNewline: !isLastItem || !isLastEntry,
                        context: context,
                        to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
                    )
                }

            case .nestedOrderedList(let id, let items):
                let itemSpans = rustDoc?.listItemSpansByBlockID[id]
                let itemMarkers = rustDoc?.listItemMarkersByBlockID[id]
                for (offset, item) in items.enumerated() {
                    let isLastItem = offset == items.count - 1
                    let fallbackMarker = item.number > 0 ? "\(item.number)." : (item.indentLevel % 2 == 0 ? "•" : "◦")
                    let marker = itemMarkers.flatMap { offset < $0.count ? $0[offset] : nil } ?? fallbackMarker
                    let spans = itemSpans.flatMap { offset < $0.count ? $0[offset] : nil }
                        ?? RustRichMarkdownBridge.parseInlineSpansCached(item.text)
                    appendListItem(
                        marker: marker, indentLevel: item.indentLevel, spans: spans,
                        spacingAfter: isLastItem ? blockGap : 4,
                        appendTrailingNewline: !isLastItem || !isLastEntry,
                        context: context,
                        to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
                    )
                }

            case .blockquote(let id, let text):
                let alert = rustDoc?.blockquoteAlertByBlockID[id]
                if let alert {
                    let alertStyle = makeQuoteParagraphStyle(spacingBefore: isFirstEntry ? 0 : 2, spacingAfter: 2)
                    output.append(NSAttributedString(string: "\(alert.label)\n", attributes: [
                        .font: ThreadMarkdownPlatformFont.systemFont(ofSize: 12, weight: .semibold),
                        .foregroundColor: context.foregroundColor,
                        .paragraphStyle: alertStyle,
                    ]))
                }
                let spans = rustDoc?.inlineSpansByBlockID[id] ?? RustRichMarkdownBridge.parseInlineSpansCached(text)
                let quoteStyle = makeQuoteParagraphStyle(
                    spacingBefore: (isFirstEntry || alert != nil) ? 0 : 2, spacingAfter: blockGap
                )
                appendInlineSpans(
                    spans, baseFont: context.bodyFont, boldFont: context.bodyBoldFont, baseColor: context.mutedColor,
                    forceItalic: true, paragraphStyle: quoteStyle, continuationStyle: nil, context: context,
                    to: output, menusByKey: &menusByKey, menuOnlyLinks: &menuOnlyLinks
                )
                if !isLastEntry {
                    appendStyledNewline(font: context.bodyFont, paragraphStyle: quoteStyle, to: output)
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
        indentLevel: Int,
        spans: [MarkdownInlineSpan],
        spacingAfter: CGFloat,
        appendTrailingNewline: Bool,
        context: AttributedBuildContext,
        to output: NSMutableAttributedString,
        menusByKey: inout [String: ThreadFeedLinkMenu],
        menuOnlyLinks: inout Set<String>
    ) {
        let clampedIndent = min(max(indentLevel, 0), 4)
        let baseIndent = CGFloat(clampedIndent) * 14
        let markerColumn = markerColumnWidth(for: marker)
        let headIndent = baseIndent + markerColumn

        let style = NSMutableParagraphStyle()
        style.lineSpacing = ThreadRNFeedStyle.bodyLineSpacing
        style.paragraphSpacing = spacingAfter
        style.firstLineHeadIndent = baseIndent
        style.headIndent = headIndent
        style.tabStops = [NSTextTab(textAlignment: .left, location: headIndent)]
        style.defaultTabInterval = markerColumn
        style.lineBreakStrategy.insert(.hangulWordPriority)

        let continuation = NSMutableParagraphStyle()
        continuation.lineSpacing = ThreadRNFeedStyle.bodyLineSpacing
        continuation.paragraphSpacing = spacingAfter
        continuation.firstLineHeadIndent = headIndent
        continuation.headIndent = headIndent
        continuation.tabStops = style.tabStops
        continuation.defaultTabInterval = markerColumn
        continuation.lineBreakStrategy.insert(.hangulWordPriority)

        output.append(NSAttributedString(string: "\(marker)\t", attributes: [
            .font: context.markerFont,
            .foregroundColor: context.mutedColor,
            .paragraphStyle: style,
        ]))

        let finalStyle = appendInlineSpans(
            spans, baseFont: context.bodyFont, boldFont: context.bodyBoldFont, baseColor: context.baseColor,
            forceItalic: false, paragraphStyle: style, continuationStyle: continuation, context: context,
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
        baseFont: ThreadMarkdownPlatformFont,
        boldFont: ThreadMarkdownPlatformFont,
        baseColor: ThreadMarkdownPlatformColor,
        forceItalic: Bool,
        paragraphStyle: NSParagraphStyle,
        continuationStyle: NSParagraphStyle?,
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
            if let continuationStyle, string.contains("\n") {
                let parts = string.split(separator: "\n", omittingEmptySubsequences: false)
                for (index, part) in parts.enumerated() {
                    if index > 0 {
                        var breakAttrs = attributes
                        breakAttrs[.paragraphStyle] = activeParagraphStyle
                        output.append(NSAttributedString(string: "\n", attributes: breakAttrs))
                        activeParagraphStyle = continuationStyle
                    }
                    if !part.isEmpty {
                        var pieceAttrs = attributes
                        pieceAttrs[.paragraphStyle] = activeParagraphStyle
                        output.append(NSAttributedString(string: String(part), attributes: pieceAttrs))
                    }
                }
            } else {
                var all = attributes
                all[.paragraphStyle] = activeParagraphStyle
                output.append(NSAttributedString(string: string, attributes: all))
            }
        }

        func italicAttributes(for font: ThreadMarkdownPlatformFont, color: ThreadMarkdownPlatformColor) -> [NSAttributedString.Key: Any] {
            let (resolved, needsObliqueness) = italicize(font)
            var attrs: [NSAttributedString.Key: Any] = [.font: resolved, .foregroundColor: color]
            if needsObliqueness { attrs[.obliqueness] = 0.2 }
            return attrs
        }

        for span in spans {
            switch span {
            case .text(let value):
                appendRun(value, attributes: forceItalic
                    ? italicAttributes(for: baseFont, color: baseColor)
                    : [.font: baseFont, .foregroundColor: baseColor])
            case .bold(let value):
                appendRun(value, attributes: forceItalic
                    ? italicAttributes(for: boldFont, color: baseColor)
                    : [.font: boldFont, .foregroundColor: baseColor])
            case .italic(let value):
                appendRun(value, attributes: italicAttributes(for: baseFont, color: baseColor))
            case .boldItalic(let value):
                appendRun(value, attributes: italicAttributes(for: boldFont, color: baseColor))
            case .strikethrough(let value):
                var attrs: [NSAttributedString.Key: Any] = forceItalic
                    ? italicAttributes(for: baseFont, color: context.mutedColor)
                    : [.font: baseFont, .foregroundColor: context.mutedColor]
                attrs[.strikethroughStyle] = NSUnderlineStyle.single.rawValue
                appendRun(value, attributes: attrs)
            case .inlineCode(let value):
                appendRun(value, attributes: [
                    .font: context.inlineCodeFont,
                    .foregroundColor: context.foregroundColor,
                    .backgroundColor: context.inlineCodeBackground,
                ])
            case .inlineMath(let value):
                appendRun("\u{00A0}\(value)\u{00A0}", attributes: [
                    .font: context.inlineCodeFont,
                    .foregroundColor: context.foregroundColor,
                    .backgroundColor: context.inlineCodeBackground,
                ])
            case .link(let label, let href), .boldLink(let label, let href):
                let linkFont: ThreadMarkdownPlatformFont = if case .boldLink = span { boldFont } else { baseFont }
                let lookupKey = ThreadFeedLinkMenu.lookupKey(href)
                let hasMenu = spanMenuKeys.contains(lookupKey) || menusByKey[lookupKey] != nil
                switch ThreadInlineMarkdownRenderer.selectableLinkStyle(
                    href: href, hasMenu: hasMenu,
                    canOpenFeedFile: context.canOpenFeedFile, canOpenFeedMedia: context.canOpenFeedMedia
                ) {
                case .plain:
                    appendRun(label, attributes: forceItalic
                        ? italicAttributes(for: linkFont, color: baseColor)
                        : [.font: linkFont, .foregroundColor: baseColor])
                case .menuOnly:
                    var attrs: [NSAttributedString.Key: Any] = forceItalic
                        ? italicAttributes(for: linkFont, color: baseColor)
                        : [.font: linkFont, .foregroundColor: baseColor]
                    if let url = URL(string: href) { attrs[.link] = url }
                    appendRun(label, attributes: attrs)
                case .live:
                    var attrs: [NSAttributedString.Key: Any] = forceItalic
                        ? italicAttributes(for: linkFont, color: context.focusColor)
                        : [.font: linkFont, .foregroundColor: context.focusColor]
                    attrs[.underlineStyle] = NSUnderlineStyle.single.rawValue
                    if let url = URL(string: href) { attrs[.link] = url }
                    appendRun(label, attributes: attrs)
                }
            case .threadReference(let label, let href):
                let linkURL = URL(string: href)
                #if canImport(UIKit)
                if let symbolImage = UIImage(systemName: "text.bubble")?
                    .withConfiguration(UIImage.SymbolConfiguration(pointSize: 12, weight: .medium))
                    .withTintColor(context.iconMutedColor, renderingMode: .alwaysOriginal)
                {
                    let attachment = NSTextAttachment()
                    attachment.image = symbolImage
                    let size = symbolImage.size
                    let yOffset = round((baseFont.capHeight - size.height) / 2.0)
                    attachment.bounds = CGRect(x: 0, y: yOffset, width: size.width, height: size.height)
                    var iconAttrs: [NSAttributedString.Key: Any] = [
                        .backgroundColor: context.chipBackground,
                        .paragraphStyle: activeParagraphStyle,
                    ]
                    if let linkURL { iconAttrs[.link] = linkURL }
                    let iconPart = NSMutableAttributedString(attachment: attachment)
                    iconPart.addAttributes(iconAttrs, range: NSRange(location: 0, length: iconPart.length))
                    output.append(iconPart)
                }
                #endif
                var chipAttrs: [NSAttributedString.Key: Any] = [
                    .font: ThreadMarkdownPlatformFont.systemFont(ofSize: 13, weight: .medium),
                    .foregroundColor: context.foregroundColor,
                    .backgroundColor: context.chipBackground,
                ]
                if let linkURL { chipAttrs[.link] = linkURL }
                appendRun("\u{00A0}\(label)\u{00A0}", attributes: chipAttrs)
            }
        }
        return activeParagraphStyle
    }

    // MARK: - Paragraph Styles & Platform Typography Helpers

    private static func markerColumnWidth(for marker: String) -> CGFloat {
        if marker == "•" || marker == "◦" || marker == "-" { return 20 }
        let charCount = marker.count
        if charCount <= 2 { return 24 }
        if charCount == 3 { return 30 }
        return CGFloat(min(48, 22 + charCount * 7))
    }

    private static func makeProseParagraphStyle(
        lineSpacing: CGFloat,
        spacingBefore: CGFloat = 0,
        spacingAfter: CGFloat
    ) -> NSParagraphStyle {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = lineSpacing
        style.paragraphSpacingBefore = spacingBefore
        style.paragraphSpacing = spacingAfter
        style.lineBreakStrategy.insert(.hangulWordPriority)
        return style
    }

    private static func makeQuoteParagraphStyle(
        spacingBefore: CGFloat,
        spacingAfter: CGFloat
    ) -> NSParagraphStyle {
        let style = NSMutableParagraphStyle()
        style.lineSpacing = ThreadRNFeedStyle.bodyLineSpacing
        style.paragraphSpacingBefore = spacingBefore
        style.paragraphSpacing = spacingAfter
        style.firstLineHeadIndent = 14
        style.headIndent = 14
        style.tailIndent = -8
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
