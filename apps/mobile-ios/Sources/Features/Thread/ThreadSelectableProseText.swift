import SwiftUI
#if canImport(UIKit)
import UIKit

/// A body paragraph with file or thread links, drawn by `UITextView` the way RN's `SelectableMarkdownText` draws it
/// (`features/threads/AssistantMarkdownBlocks.tsx:214-247`): the text stays selectable, a tap opens the link, and a long-press
/// on a link shows that link's own menu (P8A2-03). SwiftUI text has no per-link menu, which is why this paragraph leaves it.
struct ThreadSelectableProseText: UIViewRepresentable {
    let text: NSAttributedString
    /// The menus of the paragraph's links, by href.
    let menus: [String: ThreadFeedLinkMenu]
    let open: (URL) -> Void
    let perform: (ThreadFeedLinkMenu.Action) -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView()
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
        view.adjustsFontForContentSizeCategory = false
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.menus = menus
        context.coordinator.open = open
        context.coordinator.perform = perform
        if view.attributedText != text { view.attributedText = text }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UITextView, context: Context) -> CGSize? {
        let width = proposal.width ?? uiView.window?.windowScene?.screen.bounds.width ?? 390
        let size = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
        return CGSize(width: width, height: ceil(size.height))
    }

    @MainActor
    final class Coordinator: NSObject, UITextViewDelegate {
        var menus: [String: ThreadFeedLinkMenu] = [:]
        var open: (URL) -> Void = { _ in }
        var perform: (ThreadFeedLinkMenu.Action) -> Void = { _ in }

        func textView(_ textView: UITextView, primaryActionFor textItem: UITextItem, defaultAction: UIAction) -> UIAction? {
            guard case .link(let url) = textItem.content else { return defaultAction }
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
    /// The UIKit twin of `attributedString(from:)` for the body font, so the selectable paragraph matches the SwiftUI one.
    @MainActor
    static func uiAttributedString(
        from spans: [MarkdownInlineSpan],
        palette: GoatColorPalette,
        baseColor: Color,
        inlineCodeBackground: Color,
        chipBackground: Color,
        lineSpacing: CGFloat,
        canOpenFeedFile: Bool,
        canOpenFeedMedia: Bool
    ) -> NSAttributedString {
        let size = ThreadRNFeedStyle.bodyFontSize
        let body = UIFont.systemFont(ofSize: size, weight: .regular)
        let bold = UIFont.systemFont(ofSize: size, weight: .semibold)
        func italic(_ font: UIFont) -> UIFont {
            font.fontDescriptor.withSymbolicTraits(.traitItalic).map { UIFont(descriptor: $0, size: size) } ?? font
        }
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineSpacing = lineSpacing
        let base = UIColor(baseColor)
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
                append(value, [.font: body, .foregroundColor: UIColor(palette.foregroundMuted.color), .strikethroughStyle: NSUnderlineStyle.single.rawValue])
            case .inlineCode(let value):
                append(value, [
                    .font: UIFont.monospacedSystemFont(ofSize: 14.5, weight: .regular),
                    .foregroundColor: UIColor(palette.foreground.color),
                    .backgroundColor: UIColor(inlineCodeBackground),
                ])
            case .link(let label, let href):
                if linkIsInert(href, canOpenFeedFile: canOpenFeedFile, canOpenFeedMedia: canOpenFeedMedia) {
                    append(label, [.font: body, .foregroundColor: base])
                } else {
                    var attributes: [NSAttributedString.Key: Any] = [
                        .font: body, .foregroundColor: UIColor(palette.focus.color), .underlineStyle: NSUnderlineStyle.single.rawValue,
                    ]
                    if let url = URL(string: href) { attributes[.link] = url }
                    append(label, attributes)
                }
            case .threadReference(let label, let href):
                let icon = NSTextAttachment()
                icon.image = UIImage(systemName: "text.bubble")?
                    .withConfiguration(UIImage.SymbolConfiguration(pointSize: 12, weight: .medium))
                    .withTintColor(UIColor(palette.iconMuted.color), renderingMode: .alwaysOriginal)
                result.append(NSAttributedString(attachment: icon))
                var attributes: [NSAttributedString.Key: Any] = [
                    .font: UIFont.systemFont(ofSize: 13, weight: .medium),
                    .foregroundColor: UIColor(palette.foreground.color),
                    .backgroundColor: UIColor(chipBackground),
                ]
                if let url = URL(string: href) { attributes[.link] = url }
                append("\u{00A0}\(label)\u{00A0}", attributes)
            }
        }
        return result
    }

    /// The same rule the SwiftUI string uses: a link whose destination cannot open draws as plain text.
    static func linkIsInert(_ href: String, canOpenFeedFile: Bool, canOpenFeedMedia: Bool) -> Bool {
        switch ThreadFeedLink.classify(href) {
        case .file(let path, let line):
            ThreadFeedLinkTarget.resolve(path: path, line: line, canOpenFile: canOpenFeedFile, canLoadMedia: canOpenFeedMedia) == .inert
        case .web(let url): ThreadFeedLinkTarget.web(url) == .inert
        case .unsupported: false
        }
    }
}
#endif
