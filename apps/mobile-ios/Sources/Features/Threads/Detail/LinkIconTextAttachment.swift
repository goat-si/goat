import Foundation
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// The icon in front of a link: a source-control host, a file, a thread or an artifact.
///
/// The icon's character must never have the `.link` attribute. When a finger lifts a link, UIKit takes the text of the whole link and
/// deletes the range of each attachment and of each link from it. For an icon inside the link those ranges overlap, the second
/// deletion reaches past the end, and the app ends with an NSRangeException. The icon therefore keeps its link here, and the text
/// views open it and show its menu through `UITextItem.linkedURL`.
final class LinkIconTextAttachment: NSTextAttachment {
    let linkURL: URL

    init(linkURL: URL) {
        self.linkURL = linkURL
        super.init(data: nil, ofType: nil)
    }

    required init?(coder: NSCoder) { nil }

    /// Copied text is archived, and whoever reads it gets a plain attachment with the image.
    override var classForCoder: AnyClass { NSTextAttachment.self }

    /// An icon for `linkURL`, or a plain one when the link's address cannot be read.
    static func icon(_ image: ThreadMarkdownPlatformImage?, linkURL: URL?) -> NSTextAttachment {
        let icon = linkURL.map(LinkIconTextAttachment.init(linkURL:)) ?? NSTextAttachment()
        icon.image = image
        return icon
    }
}

#if canImport(UIKit)
extension LinkIconTextAttachment {
    /// What the words of a link without a menu of its own offer, for the icon in front of them: a web page or an artifact.
    @MainActor
    static func menu(for url: URL, open: @escaping (URL) -> Void, perform: @escaping (ThreadFeedLinkMenu.Action) -> Void) -> UIMenu {
        let isWeb = ["http", "https"].contains(url.scheme?.lowercased() ?? "")
        let symbol = isWeb ? "safari" : GoatArtifactLink.chipSymbol(href: url.absoluteString)
        return UIMenu(title: url.absoluteString, children: [
            UIAction(title: GoatL10n.string(.actionOpen), image: UIImage(systemName: symbol)) { _ in open(url) },
            UIAction(title: GoatL10n.sourceText("Copy link"), image: UIImage(systemName: "doc.on.doc")) { _ in
                perform(.copyLink(url.absoluteString))
            },
        ])
    }
}

extension UITextItem {
    /// The link of the words or of the icon that was touched.
    var linkedURL: URL? {
        switch content {
        case .link(let url): url
        case .textAttachment(let icon as LinkIconTextAttachment): icon.linkURL
        default: nil
        }
    }

    var isLinkIcon: Bool {
        if case .textAttachment(let attachment) = content { attachment is LinkIconTextAttachment } else { false }
    }
}

extension UITextView {
    /// For text that is only read. A finger on a link otherwise starts a drag, whose code in UIKit can end the app (see
    /// `LinkIconTextAttachment`). Selection, Copy, link taps and link menus do not need the drag.
    func stopTextDrag() {
        textDragInteraction?.isEnabled = false
    }
}
#endif
