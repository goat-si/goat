import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The words of a person's bubble as typed, in the same selectable text view as a reply. SwiftUI's own text selects no range on iOS.
struct GoatBotUserWordsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatBotHeadlessRender) private var headless
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.messageSelectionQuote) private var selectionQuote
    @Environment(\.openURL) private var openURL
    let text: String
    let ink: GoatHexColor
    /// Who wrote it and when. VoiceOver reads the words behind it.
    let speaker: String

    static let lineSpacing: CGFloat = 5

    var body: some View {
        #if canImport(UIKit)
        if headless || staticRendering {
            plain
        } else {
            SelectableMarkdownTextView(
                result: Self.result(text, ink: ink, palette: palette, dynamicTypeSize: dynamicTypeSize),
                quoteFillColor: .clear,
                quoteBorderColor: .clear,
                shrinkWrapsWidth: true,
                onOpenURL: { openURL($0) },
                onPerformMenuAction: perform,
                quote: selectionQuote,
                speaker: speaker
            )
            // The bubble is dark in both appearances, and only the lighter blue shows on it.
            .tint(GoatColorPalette.dark.focus.color)
        }
        #else
        plain
        #endif
    }

    private var plain: some View {
        Text(GoatBotUserText.attributed(text))
            .font(.callout)
            .lineSpacing(Self.lineSpacing)
            .foregroundStyle(ink.color)
            .tint(ink.color)
            .accessibilityLabel(speaker + " " + String(GoatBotUserText.attributed(text).characters))
    }

    private func perform(_ action: ThreadFeedLinkMenu.Action) {
        switch action {
        case .openThread(let url): openURL(url)
        case .open(let href): if let url = URL(string: href) { openURL(url) }
        case .copyLink(let link), .copyFullPath(let link), .copyRelativePath(let link): GoatBotPasteboard.copy(link)
        }
    }

    #if canImport(UIKit)
    static func result(
        _ text: String, ink: GoatHexColor, palette: GoatColorPalette, dynamicTypeSize: DynamicTypeSize
    ) -> ThreadMarkdownProseRenderResult {
        let traits = UITraitCollection(preferredContentSizeCategory: UIContentSizeCategory(dynamicTypeSize))
        // The text style's own font adds space between lines, which SwiftUI's text leaves out.
        let font = UIFont.systemFont(ofSize: UIFont.preferredFont(forTextStyle: .callout, compatibleWith: traits).pointSize)
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineSpacing = lineSpacing
        // As SwiftUI's text breaks lines, which keeps Korean words whole.
        paragraph.lineBreakStrategy = .standard
        let base: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: UIColor(ink.color), .paragraphStyle: paragraph]
        let words = GoatBotUserText.attributed(text), output = NSMutableAttributedString()
        var menus: [String: ThreadFeedLinkMenu] = [:]
        for run in words.runs {
            let part = String(words[run.range].characters)
            var attributes = base
            if let link = run.link {
                attributes[.link] = link
                attributes[.underlineStyle] = NSUnderlineStyle.single.rawValue
                menus[link.absoluteString] = ThreadFeedLinkMenu.menu(
                    href: link.absoluteString, label: part, workspaceRoot: nil, canOpenFile: false
                )
            }
            output.append(NSAttributedString(string: part, attributes: attributes))
        }
        // The entry's name keeps these literal words apart from the same words as markdown, which have another size.
        let entries = [ThreadMarkdownProseEntry.syntheticParagraph(id: "bot-user-words", text: text)]
        return ThreadMarkdownProseRenderResult(
            attributedString: output,
            menusByKey: menus,
            menuOnlyLinks: [],
            cacheKey: ThreadMarkdownProseCacheKey(
                segmentHash: ThreadMarkdownProseGroupBuilder.computeSegmentHash(entries: entries), entries: entries, precomputedDigest: 0,
                paletteKey: ThreadMarkdownPaletteKey(palette: palette, insideBorderedSurface: true, ink: ink),
                fontSize: font.pointSize, maxWidthBucket: 0, isMutedProse: false, insideBorderedSurface: true,
                canOpenFeedFile: false, canOpenFeedMedia: false, workspaceRoot: nil
            )
        )
    }
    #endif
}
