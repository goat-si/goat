import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Shared RN-parity inline link & file icon attachment builders for both `NSAttributedString`
/// (`ThreadMarkdownProseAttributedBuilder`, `ThreadSelectableProseText`) and SwiftUI `Text`
/// (`ThreadInlineProseView` tables, details summaries, and headless `ImageRenderer` snapshots).
enum ThreadMarkdownInlineAttachments {
    static let narrowNoBreakSpace = "\u{202F}"

    static func iconPointSize(for font: ThreadMarkdownPlatformFont) -> CGFloat {
        max(12, min(18, (font.pointSize * 0.875).rounded()))
    }

    static func makeIconAttachment(
        image: ThreadMarkdownPlatformImage,
        aligningTo font: ThreadMarkdownPlatformFont,
        pointSize: CGFloat
    ) -> NSTextAttachment {
        let attachment = NSTextAttachment()
        attachment.image = image
        let yOffset = ((font.capHeight - pointSize) / 2.0).rounded()
        attachment.bounds = CGRect(x: 0, y: yOffset, width: pointSize, height: pointSize)
        return attachment
    }

    /// Appends a live `.link` / `.boldLink` span to an `NSMutableAttributedString`, prepending an inline
    /// `NSTextAttachment` icon for recognized source-control hosts (GitHub, GitLab, Bitbucket, Azure DevOps,
    /// GitCafe, Forgejo, Cursor Origin) and workspace/file links (`pierre_*.png`).
    static func appendLiveLink(
        label: String,
        href: String,
        isBold: Bool,
        baseFont: ThreadMarkdownPlatformFont,
        boldFont: ThreadMarkdownPlatformFont,
        palette: GoatColorPalette,
        focusColor: ThreadMarkdownPlatformColor,
        chipBackground: ThreadMarkdownPlatformColor,
        paragraphStyle: NSParagraphStyle,
        extraAttributes: [NSAttributedString.Key: Any],
        appendRun: (String, [NSAttributedString.Key: Any]) -> Void,
        to output: NSMutableAttributedString
    ) {
        let linkFont = isBold ? boldFont : baseFont

        switch ThreadFeedLink.classify(href) {
        case .file(let path, let line):
            let fileIcon = ThreadMarkdownLinkIcons.resolveFileIcon(for: path)
            let displayLabel = ThreadMarkdownLinkIcons.fileDisplayLabel(
                authoredLabel: label,
                path: path,
                line: line
            )
            let fileFont: ThreadMarkdownPlatformFont = .systemFont(
                ofSize: linkFont.pointSize,
                weight: isBold ? .semibold : .medium
            )
            let fileColor = platformColor(ThreadMarkdownLinkIcons.fileChipHexColor(for: palette).color)
            let linkURL = URL(string: href)
            let iconSize = iconPointSize(for: fileFont)

            var chipBaseAttrs: [NSAttributedString.Key: Any] = [
                .font: fileFont,
                .foregroundColor: fileColor,
                .backgroundColor: chipBackground,
            ]
            if let linkURL { chipBaseAttrs[.link] = linkURL }

            if let image = ThreadMarkdownLinkIcons.platformImage(for: fileIcon, pointSize: iconSize) {
                appendRun(narrowNoBreakSpace, chipBaseAttrs)
                let attachment = makeIconAttachment(image: image, aligningTo: fileFont, pointSize: iconSize)
                var iconAttrs = extraAttributes
                iconAttrs[.font] = fileFont
                iconAttrs[.backgroundColor] = chipBackground
                iconAttrs[.paragraphStyle] = paragraphStyle
                if let linkURL { iconAttrs[.link] = linkURL }
                let iconPart = NSMutableAttributedString(attachment: attachment)
                iconPart.addAttributes(iconAttrs, range: NSRange(location: 0, length: iconPart.length))
                output.append(iconPart)
                appendRun("\(narrowNoBreakSpace)\(displayLabel)\u{00A0}", chipBaseAttrs)
            } else {
                appendRun("\u{00A0}\(displayLabel)\u{00A0}", chipBaseAttrs)
            }

        case .web(let webURL):
            let linkURL = URL(string: href).flatMap { $0.scheme != nil ? $0 : nil } ?? webURL
            let iconSize = iconPointSize(for: linkFont)

            if let sourceControlIcon = ThreadMarkdownLinkIcons.resolveLinkIcon(for: webURL),
               let image = ThreadMarkdownLinkIcons.platformImage(
                   for: sourceControlIcon,
                   tintHex: palette.focus,
                   pointSize: iconSize
               )
            {
                let attachment = makeIconAttachment(image: image, aligningTo: linkFont, pointSize: iconSize)
                var iconAttrs = extraAttributes
                iconAttrs[.font] = linkFont
                iconAttrs[.paragraphStyle] = paragraphStyle
                iconAttrs[.link] = linkURL
                let iconPart = NSMutableAttributedString(attachment: attachment)
                iconPart.addAttributes(iconAttrs, range: NSRange(location: 0, length: iconPart.length))
                output.append(iconPart)
                appendRun(narrowNoBreakSpace, [
                    .font: linkFont,
                    .foregroundColor: focusColor,
                    .link: linkURL,
                ])
            }

            appendRun(label, [
                .font: linkFont,
                .foregroundColor: focusColor,
                .underlineStyle: NSUnderlineStyle.single.rawValue,
                .link: linkURL,
            ])

        case .unsupported:
            var attrs: [NSAttributedString.Key: Any] = [
                .font: linkFont,
                .foregroundColor: focusColor,
                .underlineStyle: NSUnderlineStyle.single.rawValue,
            ]
            if let url = URL(string: href) { attrs[.link] = url }
            appendRun(label, attrs)
        }
    }

    /// Appends a neutral monochrome `goat-thread://` inline chip with its `text.bubble` symbol icon.
    static func appendThreadReference(
        label: String,
        href: String,
        chipFont: ThreadMarkdownPlatformFont,
        foregroundColor: ThreadMarkdownPlatformColor,
        iconMutedColor: ThreadMarkdownPlatformColor,
        chipBackground: ThreadMarkdownPlatformColor,
        paragraphStyle: NSParagraphStyle,
        extraAttributes: [NSAttributedString.Key: Any],
        appendRun: (String, [NSAttributedString.Key: Any]) -> Void,
        to output: NSMutableAttributedString
    ) {
        let linkURL = URL(string: href)
        #if canImport(UIKit)
        if let symbolImage = UIImage(systemName: GoatArtifactLink.chipSymbol(href: href))?
            .withConfiguration(UIImage.SymbolConfiguration(pointSize: 12, weight: .medium))
            .withTintColor(iconMutedColor, renderingMode: .alwaysOriginal)
        {
            let attachment = NSTextAttachment()
            attachment.image = symbolImage
            let size = symbolImage.size
            let yOffset = ((chipFont.capHeight - size.height) / 2.0).rounded()
            attachment.bounds = CGRect(x: 0, y: yOffset, width: size.width, height: size.height)
            var iconAttrs = extraAttributes
            iconAttrs[.font] = chipFont
            iconAttrs[.backgroundColor] = chipBackground
            iconAttrs[.paragraphStyle] = paragraphStyle
            if let linkURL { iconAttrs[.link] = linkURL }
            let iconPart = NSMutableAttributedString(attachment: attachment)
            iconPart.addAttributes(iconAttrs, range: NSRange(location: 0, length: iconPart.length))
            output.append(iconPart)
        }
        #elseif canImport(AppKit)
        if let baseSymbol = NSImage(systemSymbolName: GoatArtifactLink.chipSymbol(href: href), accessibilityDescription: nil) {
            let config = NSImage.SymbolConfiguration(pointSize: 12, weight: .medium)
                .applying(.init(paletteColors: [iconMutedColor]))
            let symbolImage = baseSymbol.withSymbolConfiguration(config) ?? baseSymbol
            let attachment = NSTextAttachment()
            attachment.image = symbolImage
            let size = symbolImage.size
            let yOffset = ((chipFont.capHeight - size.height) / 2.0).rounded()
            attachment.bounds = CGRect(x: 0, y: yOffset, width: size.width, height: size.height)
            var iconAttrs = extraAttributes
            iconAttrs[.font] = chipFont
            iconAttrs[.backgroundColor] = chipBackground
            iconAttrs[.paragraphStyle] = paragraphStyle
            if let linkURL { iconAttrs[.link] = linkURL }
            let iconPart = NSMutableAttributedString(attachment: attachment)
            iconPart.addAttributes(iconAttrs, range: NSRange(location: 0, length: iconPart.length))
            output.append(iconPart)
        }
        #endif

        var chipAttrs: [NSAttributedString.Key: Any] = [
            .font: chipFont,
            .foregroundColor: foregroundColor,
            .backgroundColor: chipBackground,
        ]
        if let linkURL { chipAttrs[.link] = linkURL }
        appendRun("\u{00A0}\(label)\u{00A0}", chipAttrs)
    }

    /// Returns true if any span in `spans` needs an inline SwiftUI `Image` (formula, thread ref, source-control host, or live file link).
    static func spansRequireInlineSwiftUIIcons(
        _ spans: [MarkdownInlineSpan],
        canOpenFeedFile: Bool,
        canOpenFeedMedia: Bool
    ) -> Bool {
        for span in spans {
            switch span {
            case .threadReference, .inlineMath:
                return true
            case .link(_, let href), .boldLink(_, let href):
                guard !ThreadInlineMarkdownRenderer.linkIsInert(
                    href,
                    canOpenFeedFile: canOpenFeedFile,
                    canOpenFeedMedia: canOpenFeedMedia
                ) else {
                    continue
                }
                switch ThreadFeedLink.classify(href) {
                case .file:
                    return true
                case .web(let url):
                    if ThreadMarkdownLinkIcons.resolveLinkIcon(for: url) != nil {
                        return true
                    }
                case .unsupported:
                    continue
                }
            default:
                continue
            }
        }
        return false
    }

    /// Builds a flowing SwiftUI `Text` with set formulas and inline PNG icons for source-control links, file links,
    /// and `goat-thread://` references (used in tables, details summaries, and headless `ImageRenderer` snapshots).
    static func buildSwiftUIInlineTextWithIcons(
        from spans: [MarkdownInlineSpan],
        palette: GoatColorPalette,
        baseFont: Font,
        baseSize: CGFloat,
        baseColor: Color,
        inlineCodeBackground: Color,
        chipBackground: Color,
        canOpenFeedFile: Bool,
        canOpenFeedMedia: Bool
    ) -> Text {
        var combined = Text("")
        var buffer: [MarkdownInlineSpan] = []

        func flushBuffer() {
            guard !buffer.isEmpty else { return }
            let attr = ThreadInlineMarkdownRenderer.attributedString(
                from: buffer,
                palette: palette,
                baseFont: baseFont,
                baseColor: baseColor,
                inlineCodeBackground: inlineCodeBackground,
                canOpenFeedFile: canOpenFeedFile,
                canOpenFeedMedia: canOpenFeedMedia
            )
            combined = combined + Text(attr)
            buffer.removeAll(keepingCapacity: true)
        }

        let iconSize: CGFloat = 14

        for span in spans {
            switch span {
            case .inlineMath(let latex):
                if let formula = NativeInlineMath.text(latex, size: baseSize, color: baseColor) {
                    flushBuffer()
                    combined = combined + formula
                } else {
                    buffer.append(span)
                }

            case .threadReference(let label, let urlString):
                flushBuffer()
                let iconText = Text(Image(systemName: GoatArtifactLink.chipSymbol(href: urlString)))
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                var labelAttr = AttributedString("\u{00A0}\(label)\u{00A0}")
                labelAttr.font = GoatTokens.Typography.pill
                labelAttr.foregroundColor = palette.foreground.color
                labelAttr.backgroundColor = chipBackground
                if let url = URL(string: urlString) {
                    labelAttr.link = url
                }
                combined = combined + iconText + Text(labelAttr)

            case .link(let label, let href), .boldLink(let label, let href):
                let isBold: Bool = if case .boldLink = span { true } else { false }
                guard !ThreadInlineMarkdownRenderer.linkIsInert(
                    href,
                    canOpenFeedFile: canOpenFeedFile,
                    canOpenFeedMedia: canOpenFeedMedia
                ) else {
                    buffer.append(span)
                    continue
                }

                switch ThreadFeedLink.classify(href) {
                case .file(let path, let line):
                    flushBuffer()
                    let fileIcon = ThreadMarkdownLinkIcons.resolveFileIcon(for: path)
                    let displayLabel = ThreadMarkdownLinkIcons.fileDisplayLabel(
                        authoredLabel: label,
                        path: path,
                        line: line
                    )
                    let fileColor = ThreadMarkdownLinkIcons.fileChipHexColor(for: palette).color
                    if let img = ThreadMarkdownLinkIcons.platformImage(for: fileIcon, pointSize: iconSize) {
                        combined = combined + swiftUIIconText(img)
                    }
                    var labelAttr = AttributedString("\(narrowNoBreakSpace)\(displayLabel)\u{00A0}")
                    labelAttr.font = baseFont.weight(isBold ? .semibold : .medium)
                    labelAttr.foregroundColor = fileColor
                    labelAttr.backgroundColor = chipBackground
                    if let url = URL(string: href) {
                        labelAttr.link = url
                    }
                    combined = combined + Text(labelAttr)

                case .web(let webURL):
                    if let sourceControlIcon = ThreadMarkdownLinkIcons.resolveLinkIcon(for: webURL),
                       let img = ThreadMarkdownLinkIcons.platformImage(
                           for: sourceControlIcon,
                           tintHex: palette.focus,
                           pointSize: iconSize
                       )
                    {
                        flushBuffer()
                        let linkURL = URL(string: href).flatMap { $0.scheme != nil ? $0 : nil } ?? webURL
                        combined = combined + swiftUIIconText(img)
                        var spacerAttr = AttributedString(narrowNoBreakSpace)
                        spacerAttr.font = isBold ? baseFont.weight(.semibold) : baseFont
                        spacerAttr.foregroundColor = palette.focus.color
                        spacerAttr.link = linkURL
                        var labelAttr = AttributedString(label)
                        labelAttr.font = isBold ? baseFont.weight(.semibold) : baseFont
                        labelAttr.foregroundColor = palette.focus.color
                        labelAttr.underlineStyle = .single
                        labelAttr.link = linkURL
                        combined = combined + Text(spacerAttr) + Text(labelAttr)
                    } else {
                        buffer.append(span)
                    }

                case .unsupported:
                    buffer.append(span)
                }

            default:
                buffer.append(span)
            }
        }
        flushBuffer()
        return combined
    }

    #if canImport(UIKit)
    /// Single-paragraph UIKit `NSAttributedString` twin of `ThreadInlineMarkdownRenderer.uiAttributedString`
    /// with inline source-control and file icon attachments for `ThreadSelectableProseText`.
    @MainActor
    static func buildSingleParagraphUIAttributedString(
        from spans: [MarkdownInlineSpan],
        font spec: ThreadSelectableFontSpec,
        menuLinks: Set<String>,
        palette: GoatColorPalette,
        baseColor: Color,
        inlineCodeBackground: Color,
        chipBackground: Color,
        lineSpacing: CGFloat,
        canOpenFeedFile: Bool,
        canOpenFeedMedia: Bool
    ) -> NSAttributedString {
        let size = spec.size
        let body = UIFont.systemFont(ofSize: size, weight: spec.bold ? .bold : .regular)
        let bold = UIFont.systemFont(ofSize: size, weight: spec.bold ? .bold : .semibold)
        func italic(_ font: UIFont) -> UIFont {
            let traits = font.fontDescriptor.symbolicTraits.union(.traitItalic)
            return font.fontDescriptor.withSymbolicTraits(traits).map { UIFont(descriptor: $0, size: size) } ?? font
        }
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineSpacing = lineSpacing
        paragraph.lineBreakStrategy.insert(.hangulWordPriority)

        let base = UIColor(baseColor)
        let focus = UIColor(palette.focus.color)
        let chipBg = UIColor(chipBackground)
        let result = NSMutableAttributedString()
        func append(_ string: String, _ attributes: [NSAttributedString.Key: Any]) {
            var all = attributes
            all[.paragraphStyle] = paragraph
            result.append(NSAttributedString(string: string, attributes: all))
        }

        for span in spans {
            switch span {
            case .text(let value): append(value, [.font: body, .foregroundColor: base])
            case .bold(let value): append(value, [.font: bold, .foregroundColor: base])
            case .italic(let value): append(value, [.font: italic(body), .foregroundColor: base])
            case .boldItalic(let value): append(value, [.font: italic(bold), .foregroundColor: base])
            case .strikethrough(let value):
                append(value, [
                    .font: body,
                    .foregroundColor: UIColor(palette.foregroundMuted.color),
                    .strikethroughStyle: NSUnderlineStyle.single.rawValue,
                ])
            case .inlineCode(let value):
                var code: [NSAttributedString.Key: Any] = [
                    .font: UIFont.monospacedSystemFont(ofSize: 14.5, weight: .regular),
                    .foregroundColor: UIColor(palette.foreground.color),
                    .backgroundColor: UIColor(inlineCodeBackground),
                ]
                if canOpenFeedFile { code[.link] = ThreadInlineCodePath.href(value).flatMap(URL.init(string:)) }
                append(value, code)
            case .inlineMath(let value):
                result.append(NativeInlineMathAttachment.attributedString(
                    for: value, font: body, color: base,
                    sourceFont: .monospacedSystemFont(ofSize: 14.5, weight: .regular),
                    sourceColor: UIColor(palette.foreground.color), sourceBackground: UIColor(inlineCodeBackground),
                    attributes: [.paragraphStyle: paragraph]
                ))
            case .link(let label, let href), .boldLink(let label, let href):
                let isBold: Bool = if case .boldLink = span { true } else { false }
                let linkFont = isBold ? bold : body
                let hasMenu = menuLinks.contains(ThreadFeedLinkMenu.lookupKey(href))
                switch ThreadInlineMarkdownRenderer.selectableLinkStyle(
                    href: href,
                    hasMenu: hasMenu,
                    canOpenFeedFile: canOpenFeedFile,
                    canOpenFeedMedia: canOpenFeedMedia
                ) {
                case .plain:
                    append(label, [.font: linkFont, .foregroundColor: base])
                case .menuOnly:
                    var attrs: [NSAttributedString.Key: Any] = [.font: linkFont, .foregroundColor: base]
                    if let url = URL(string: href) { attrs[.link] = url }
                    append(label, attrs)
                case .live:
                    appendLiveLink(
                        label: label,
                        href: href,
                        isBold: isBold,
                        baseFont: body,
                        boldFont: bold,
                        palette: palette,
                        focusColor: focus,
                        chipBackground: chipBg,
                        paragraphStyle: paragraph,
                        extraAttributes: [:],
                        appendRun: append,
                        to: result
                    )
                }
            case .threadReference(let label, let href):
                appendThreadReference(
                    label: label,
                    href: href,
                    chipFont: UIFont.systemFont(ofSize: 13, weight: .medium),
                    foregroundColor: UIColor(palette.foreground.color),
                    iconMutedColor: UIColor(palette.iconMuted.color),
                    chipBackground: chipBg,
                    paragraphStyle: paragraph,
                    extraAttributes: [:],
                    appendRun: append,
                    to: result
                )
            }
        }
        return result
    }
    #endif

    private static func swiftUIIconText(_ image: ThreadMarkdownPlatformImage) -> Text {
        #if canImport(UIKit)
        Text(Image(uiImage: image)).baselineOffset(-2)
        #elseif canImport(AppKit)
        Text(Image(nsImage: image)).baselineOffset(-2)
        #endif
    }

    private static func platformColor(_ color: Color) -> ThreadMarkdownPlatformColor {
        #if canImport(UIKit)
        UIColor(color)
        #elseif canImport(AppKit)
        NSColor(color)
        #endif
    }
}
