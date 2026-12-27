import Observation
import SwiftUI

/// What a tap on a quote shows: the original in the chat with a short tint, or a sheet with the stored words.
@Observable
@MainActor
final class GoatQuoteReveal {
    struct Target: Equatable {
        let rowID: String
        let revision: Int
    }

    /// The row to scroll to. A second tap on the same quote makes a new target.
    private(set) var target: Target?
    private(set) var tintedRowID: String?
    var stored: GoatQuotedMessage?
    @ObservationIgnored private var tint: Task<Void, Never>?
    static let tintTime: Duration = .milliseconds(1_600)

    /// `rowID` is nil when the original is not loaded, is gone, or is in another chat.
    func open(_ quote: GoatQuotedMessage, at rowID: String?) {
        guard let rowID else {
            stored = quote
            return
        }
        target = Target(rowID: rowID, revision: (target?.revision ?? 0) + 1)
        tintedRowID = rowID
        tint?.cancel()
        tint = Task { [weak self] in
            try? await Task.sleep(for: Self.tintTime)
            guard !Task.isCancelled else { return }
            self?.tintedRowID = nil
        }
    }

    /// Another chat is on screen.
    func reset() {
        tint?.cancel()
        target = nil
        tintedRowID = nil
        stored = nil
    }
}

/// The short tint of the message a quote led to. It does not fade under Reduce Motion.
struct GoatQuoteTintModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let reveal: GoatQuoteReveal
    let rowID: String

    func body(content: Content) -> some View {
        let isTinted = reveal.tintedRowID == rowID
        content
            .background {
                RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                    .fill(palette.foreground.color.opacity(isTinted ? 0.08 : 0))
                    .padding(-6)
                    .animation(reduceMotion ? nil : .easeOut(duration: 0.25), value: isTinted)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
    }
}

/// The stored words of a quote whose original is not in this chat.
struct GoatQuoteSheetModifier: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Bindable var reveal: GoatQuoteReveal

    func body(content: Content) -> some View {
        content.sheet(isPresented: Binding(get: { reveal.stored != nil }, set: { if !$0 { reveal.stored = nil } })) {
            if let quote = reveal.stored {
                GoatQuoteSheetView(quote: quote) { reveal.stored = nil }
                    .environment(\.goatPalette, palette)
            }
        }
    }
}

struct GoatQuoteSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    let quote: GoatQuotedMessage
    let onDone: () -> Void

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale)
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 8) {
                    if quote.authorLabel != nil || quote.authorKind != nil {
                        Text(quote.shownAuthor(locale))
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    Text(quote.storedText)
                        .font(.callout)
                        .foregroundStyle(palette.foreground.color)
                        .textSelection(.enabled)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
            }
            .background(palette.sheet.color.ignoresSafeArea())
            .navigationTitle(GoatQuoteL10n.quotedMessage(locale))
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(GoatQuoteL10n.done(locale), action: onDone)
                }
            }
        }
        .tint(palette.foreground.color)
        .presentationDetents([.medium, .large])
    }
}
