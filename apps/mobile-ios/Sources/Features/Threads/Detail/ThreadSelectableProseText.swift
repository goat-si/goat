import SwiftUI
#if canImport(UIKit)
import UIKit

/// A body paragraph with file or thread links, drawn by `UITextView` the way RN's `SelectableMarkdownText` draws it
/// (`features/threads/AssistantMarkdownBlocks.tsx:214-247`): the text stays selectable, a tap opens the link, and a long-press
/// on a link shows that link's own menu (P8A2-03). Headings use it too, in their own size (P9O2-06). SwiftUI text has no
/// per-link menu, which is why this paragraph leaves it.
struct ThreadSelectableProseText: UIViewRepresentable {
    let text: NSAttributedString
    /// The menus of the paragraph's links, by href.
    let menus: [String: ThreadFeedLinkMenu]
    /// Links drawn as plain text that keep their menu: a tap does nothing, a long-press shows the menu (P9O2-05).
    let menuOnlyLinks: Set<String>
    let open: (URL) -> Void
    let perform: (ThreadFeedLinkMenu.Action) -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UITextView {
        let view = NativeInlineMathTextView()
        view.isEditable = false
        view.isSelectable = true
        view.isScrollEnabled = false
        view.backgroundColor = .clear
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        // The string carries its own link colors.
        view.linkTextAttributes = [:]
        view.delegate = context.coordinator
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        // The string is built at the scaled size (GoatDynamicTypeMetrics), which also carries the in-app Text size.
        // UIKit's own scaling knows only the system size and would be applied on top of it.
        view.adjustsFontForContentSizeCategory = false
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.menus = menus
        context.coordinator.menuOnlyLinks = menuOnlyLinks
        context.coordinator.open = open
        context.coordinator.perform = perform
        if view.attributedText != text { view.attributedText = text }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UITextView, context: Context) -> CGSize? {
        let rawWidth = proposal.width ?? uiView.window?.windowScene?.screen.bounds.width ?? 390
        let width = (rawWidth.isFinite && rawWidth > 0) ? min(4_096, max(1, rawWidth)) : 390
        let size = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
        let safeHeight = (size.height.isFinite && size.height >= 0) ? ceil(size.height) : 0
        return CGSize(width: width, height: safeHeight)
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate {
        var menus: [String: ThreadFeedLinkMenu] = [:]
        var menuOnlyLinks: Set<String> = []
        var open: (URL) -> Void = { _ in }
        var perform: (ThreadFeedLinkMenu.Action) -> Void = { _ in }

        func textView(_ textView: UITextView, primaryActionFor textItem: UITextItem, defaultAction: UIAction) -> UIAction? {
            guard case .link(let url) = textItem.content else { return defaultAction }
            // A link whose destination cannot open has no tap action; its menu stays on long-press.
            if menuOnlyLinks.contains(url.absoluteString) { return nil }
            let open = open
            return UIAction { _ in open(url) }
        }

        func textView(
            _ textView: UITextView, menuConfigurationFor textItem: UITextItem, defaultMenu: UIMenu
        ) -> UITextItem.MenuConfiguration? {
            guard case .link(let url) = textItem.content, let menu = menus[url.absoluteString] else { return nil }
            let perform = perform
            let actions = menu.actions.map { action in
                UIAction(title: action.title, image: UIImage(systemName: action.systemImage)) { _ in perform(action) }
            }
            return UITextItem.MenuConfiguration(menu: UIMenu(title: menu.title, children: actions))
        }
    }
}

extension ThreadInlineMarkdownRenderer {
    /// The UIKit twin of `attributedString(from:)` for the body and heading fonts, so the selectable paragraph matches the
    /// SwiftUI one. `menuLinks` are the lookup keys of the links that have a menu.
    @MainActor
    static func uiAttributedString(
        from spans: [MarkdownInlineSpan],
        styles: MarkdownSpanStyles = [:],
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
        let body = UIFont.systemFont(ofSize: size, weight: spec.bold ? .bold : spec.isSemibold ? .semibold : .regular)
        let bold = UIFont.systemFont(ofSize: size, weight: spec.bold ? .bold : .semibold)
        func italic(_ font: UIFont) -> UIFont {
            let traits = font.fontDescriptor.symbolicTraits.union(.traitItalic)
            return font.fontDescriptor.withSymbolicTraits(traits).map { UIFont(descriptor: $0, size: size) } ?? font
        }
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineSpacing = lineSpacing
        paragraph.lineBreakStrategy.insert(.hangulWordPriority)
        let base = UIColor(baseColor)
        let result = NSMutableAttributedString()
        func append(_ string: String, _ attributes: [NSAttributedString.Key: Any]) {
            var all = attributes
            all[.paragraphStyle] = paragraph
            result.append(NSAttributedString(string: string, attributes: all))
        }
        for (index, span) in spans.enumerated() {
            let start = result.length
            defer {
                if let style = styles[index], style != 0 {
                    MarkdownTableCellStyles.apply(
                        style, to: result, range: NSRange(location: start, length: result.length - start), span: span,
                        body: body, bold: bold, codeBackground: UIColor(inlineCodeBackground)
                    )
                    InlineMark(styleBits: style)?.apply(to: result, range: NSRange(location: start, length: result.length - start), palette: palette, drawsShapes: false)
                }
            }
            switch span {
            case .text(let value): append(value, [.font: body, .foregroundColor: base])
            case .bold(let value): append(value, [.font: bold, .foregroundColor: base])
            case .italic(let value): append(value, [.font: italic(body), .foregroundColor: base])
            case .boldItalic(let value): append(value, [.font: italic(bold), .foregroundColor: base])
            case .strikethrough(let value):
                append(value, [.font: body, .foregroundColor: UIColor(palette.foregroundMuted.color), .strikethroughStyle: NSUnderlineStyle.single.rawValue])
            case .inlineCode(let value):
                var code: [NSAttributedString.Key: Any] = [
                    .font: UIFont.monospacedSystemFont(ofSize: ThreadRNFeedStyle.inlineCodeFontSize, weight: .regular),
                    .foregroundColor: UIColor(palette.foreground.color),
                    .backgroundColor: UIColor(inlineCodeBackground),
                ]
                if canOpenFeedFile { code[.link] = ThreadInlineCodePath.href(value).flatMap(URL.init(string:)) }
                append(value, code)
            case .inlineMath(let value):
                result.append(NativeInlineMathAttachment.attributedString(
                    for: value, font: body, color: base,
                    sourceFont: .monospacedSystemFont(ofSize: ThreadRNFeedStyle.inlineCodeFontSize, weight: .regular),
                    sourceColor: UIColor(palette.foreground.color), sourceBackground: UIColor(inlineCodeBackground),
                    attributes: [.paragraphStyle: paragraph]
                ))
            case .link(let label, let href), .boldLink(let label, let href):
                let linkFont: UIFont = if case .boldLink = span { bold } else { body }
                let hasMenu = menuLinks.contains(ThreadFeedLinkMenu.lookupKey(href))
                switch selectableLinkStyle(href: href, hasMenu: hasMenu, canOpenFeedFile: canOpenFeedFile, canOpenFeedMedia: canOpenFeedMedia) {
                case .plain:
                    append(label, [.font: linkFont, .foregroundColor: base])
                case .menuOnly:
                    // Plain text to the eye; the link attribute only carries the long-press menu.
                    var attributes: [NSAttributedString.Key: Any] = [.font: linkFont, .foregroundColor: base]
                    if let url = URL(string: href) { attributes[.link] = url }
                    append(label, attributes)
                case .live:
                    var attributes: [NSAttributedString.Key: Any] = [
                        .font: linkFont, .foregroundColor: UIColor(palette.focus.color), .underlineStyle: NSUnderlineStyle.single.rawValue,
                    ]
                    if let url = URL(string: href) { attributes[.link] = url }
                    append(label, attributes)
                }
            case .threadReference(let label, let href):
                let linkURL = URL(string: href)
                let icon = NSTextAttachment()
                icon.image = UIImage(systemName: GoatArtifactLink.chipSymbol(href: href))?
                    .withConfiguration(UIImage.SymbolConfiguration(pointSize: ThreadRNFeedStyle.scaled(12), weight: .medium))
                    .withTintColor(UIColor(palette.iconMuted.color), renderingMode: .alwaysOriginal)
                var iconAttributes: [NSAttributedString.Key: Any] = [
                    .backgroundColor: UIColor(chipBackground),
                    .paragraphStyle: paragraph,
                ]
                if let linkURL { iconAttributes[.link] = linkURL }
                let iconPart = NSMutableAttributedString(attachment: icon)
                iconPart.addAttributes(iconAttributes, range: NSRange(location: 0, length: iconPart.length))
                result.append(iconPart)
                var attributes: [NSAttributedString.Key: Any] = [
                    .font: UIFont.systemFont(ofSize: ThreadRNFeedStyle.scaled(13), weight: .medium),
                    .foregroundColor: UIColor(palette.foreground.color),
                    .backgroundColor: UIColor(chipBackground),
                ]
                if let linkURL { attributes[.link] = linkURL }
                append("\u{00A0}\(label)\u{00A0}", attributes)
            }
        }
        return result
    }
}
#endif

/// How a link draws in the selectable paragraph: a link that opens something is live; one whose destination cannot open is
/// plain text, and keeps its long-press menu when it has one (RN keeps copy-path menus on every file link,
/// `useThreadFeedMarkdown.tsx:298-380`).
enum ThreadSelectableLinkStyle: Equatable {
    case live, menuOnly, plain
}

/// The size and weight of the paragraph the selectable text view draws.
struct ThreadSelectableFontSpec: Equatable {
    let size: CGFloat
    let bold: Bool
    /// The weight of a table header and of a fold's summary.
    var isSemibold = false
}

extension ThreadInlineMarkdownRenderer {
    /// The same rule the SwiftUI string uses: a link whose destination cannot open draws as plain text.
    static func linkIsInert(_ href: String, canOpenFeedFile: Bool, canOpenFeedMedia: Bool) -> Bool {
        switch ThreadFeedLink.classify(href) {
        case .file(let path, let line):
            ThreadFeedLinkTarget.resolve(path: path, line: line, canOpenFile: canOpenFeedFile, canLoadMedia: canOpenFeedMedia) == .inert
        case .web(let url): ThreadFeedLinkTarget.web(url) == .inert
        case .unsupported: false
        }
    }

    static func selectableLinkStyle(href: String, hasMenu: Bool, canOpenFeedFile: Bool, canOpenFeedMedia: Bool) -> ThreadSelectableLinkStyle {
        if !linkIsInert(href, canOpenFeedFile: canOpenFeedFile, canOpenFeedMedia: canOpenFeedMedia) { return .live }
        return hasMenu ? .menuOnly : .plain
    }

    /// The fonts the selectable text view reproduces: body prose and the six heading levels (RN `SelectableMarkdownText`
    /// serves both, `AssistantMarkdownBlocks.tsx:214-247`). Other fonts keep SwiftUI text with a paragraph menu.
    static func selectableFontSpec(for font: Font) -> ThreadSelectableFontSpec? {
        if font == ThreadRNFeedStyle.bodyFont { return ThreadSelectableFontSpec(size: ThreadRNFeedStyle.bodyFontSize, bold: false) }
        for level in 1...ThreadRNFeedStyle.headingFontSizes.count where font == headingFont(for: level) {
            return ThreadSelectableFontSpec(size: headingFontSize(for: level), bold: true)
        }
        return nil
    }
}
