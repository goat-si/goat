import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The copy button under a table, with the forms a table can be copied in (web `MarkdownTable.tsx`).
struct MarkdownTableCopyMenu: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.locale) private var locale
    let markdown: () -> String
    let csv: () -> String

    static func title(locale: Locale) -> String { GoatL10n.isKoreanLocale(locale) ? "표 복사" : "Copy table" }
    static func csvTitle(locale: Locale) -> String { GoatL10n.isKoreanLocale(locale) ? "CSV로 복사" : "Copy as CSV" }

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Menu {
            Button(ThreadCodeBlockView.copyAsMarkdownLabel(locale: locale), systemImage: "doc.text") { copy(markdown()) }
            Button(Self.csvTitle(locale: locale), systemImage: "tablecells") { copy(csv()) }
        } label: {
            Image(systemName: "doc.on.doc")
                .goatScaledFont(size: 12, weight: .medium)
                .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: 32)
                .contentShape(Rectangle())
        }
        .accessibilityLabel(Self.title(locale: locale))
    }

    private func copy(_ text: String) {
        ThreadFeedClipboard.copy(text)
        haptics?.selectionTick()
    }
}

/// Table cells are drawn from their spans, which say less than the document does about struck text and code in links.
enum MarkdownTableCellStyles {
    static func applying(
        _ style: UInt8, to text: AttributedString, span: MarkdownInlineSpan, font: Font, palette: GoatColorPalette
    ) -> AttributedString {
        guard style != 0 else { return text }
        guard let mark = InlineMark(styleBits: style) else { return applyingParsed(style, to: text, span: span, font: font, palette: palette) }
        var text = applyingParsed(style & 0x0F, to: text, span: span, font: font, palette: palette)
        if palette.look(of: mark)?.isBold == true {
            switch span {
            case .text: text.font = font.weight(.semibold)
            case .italic: text.font = font.weight(.semibold).italic()
            default: break
            }
        }
        return mark.applied(to: text, palette: palette)
    }

    private static func applyingParsed(
        _ style: UInt8, to text: AttributedString, span: MarkdownInlineSpan, font: Font, palette: GoatColorPalette
    ) -> AttributedString {
        guard style != 0 else { return text }
        var text = text
        let isLink: Bool
        var styled: Font
        switch span {
        case .strikethrough: (isLink, styled) = (false, style & RustRichMarkdownStyle.strong != 0 ? font.weight(.semibold) : font)
        case .link: (isLink, styled) = (true, font)
        case .boldLink: (isLink, styled) = (true, font.weight(.semibold))
        case .inlineCode:
            if style & RustRichMarkdownStyle.strikethrough != 0 { text.strikethroughStyle = .single }
            return text
        default: return text
        }
        if isLink, style & RustRichMarkdownStyle.code != 0 {
            styled = ThreadRNFeedStyle.inlineCodeFont
            text.backgroundColor = ThreadRNFeedStyle.mdCodeBg(for: palette).color
        }
        if style & RustRichMarkdownStyle.emphasis != 0 { styled = styled.italic() }
        text.font = styled
        if style & RustRichMarkdownStyle.strikethrough != 0 { text.strikethroughStyle = .single }
        return text
    }
}

#if canImport(UIKit)
extension MarkdownTableCellStyles {
    /// The same for the UIKit text of a cell with formulas.
    static func apply(
        _ style: UInt8, to text: NSMutableAttributedString, range: NSRange, span: MarkdownInlineSpan,
        body: UIFont, bold: UIFont, codeBackground: UIColor
    ) {
        let isLink: Bool
        var font: UIFont
        switch span {
        case .strikethrough: (isLink, font) = (false, style & RustRichMarkdownStyle.strong != 0 ? bold : body)
        case .link: (isLink, font) = (true, body)
        case .boldLink: (isLink, font) = (true, bold)
        case .inlineCode:
            guard style & RustRichMarkdownStyle.strikethrough != 0 else { return }
            text.addAttribute(.strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: range)
            return
        default: return
        }
        if isLink, style & RustRichMarkdownStyle.code != 0 {
            font = .monospacedSystemFont(ofSize: ThreadRNFeedStyle.inlineCodeFontSize, weight: .regular)
            text.addAttribute(.backgroundColor, value: codeBackground, range: range)
        }
        if style & RustRichMarkdownStyle.emphasis != 0,
           let slanted = font.fontDescriptor.withSymbolicTraits(font.fontDescriptor.symbolicTraits.union(.traitItalic)) {
            font = UIFont(descriptor: slanted, size: font.pointSize)
        }
        text.addAttribute(.font, value: font, range: range)
        if style & RustRichMarkdownStyle.strikethrough != 0 {
            text.addAttribute(.strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: range)
        }
    }
}
#endif
