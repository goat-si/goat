import SwiftUI

/// The quote inside the message box, where attachments sit.
struct GoatComposerQuoteView: View {
    @Environment(\.locale) private var environmentLocale
    let quote: GoatQuotedMessage
    /// Nil while a queued message is being changed: its quote stays.
    let onClose: (() -> Void)?

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        GoatQuoteBlockView(authorLabel: quote.shownAuthor(locale), excerpt: quote.excerpt, style: .composer, onClose: onClose)
            .padding(.leading, ComposerCapsuleStyle.expandedEditorHorizontalPadding)
            .padding(.trailing, onClose == nil ? ComposerCapsuleStyle.expandedEditorHorizontalPadding : 4)
            .padding(.top, 10)
            .padding(.bottom, 4)
    }
}

/// The quote inside a sent message, above the person's words.
struct GoatSentQuoteView: View {
    @Environment(\.locale) private var environmentLocale
    let quote: GoatQuotedMessage
    let ink: GoatHexColor
    let fill: GoatHexColor
    let onTap: (() -> Void)?

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        GoatQuoteBlockView(authorLabel: quote.shownAuthor(locale), excerpt: quote.excerpt, style: .sent(ink: ink, fill: fill), onTap: onTap)
    }
}

/// The quote of a waiting message in a queue list, on one line.
struct GoatQueuedQuoteView: View {
    @Environment(\.locale) private var environmentLocale
    let quote: GoatQuotedMessage

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        GoatQuoteBlockView(authorLabel: quote.shownAuthor(locale), excerpt: quote.excerpt, style: .composer, lines: 1)
    }
}
