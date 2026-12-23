import SwiftUI

/// What a saved or typed Notes link shows on a computer without a Notes service. No screen offers such a link.
struct NotesUnavailableView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale

    static func message(locale: Locale? = nil) -> String {
        GoatL10n.string(forKey: "notes_unavailable", defaultValue: "This computer doesn't have Notes.", locale: locale)
    }

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Text(Self.message(locale: locale))
            .font(.callout)
            .foregroundStyle(palette.foregroundMuted.color)
            .multilineTextAlignment(.center)
            .padding(.horizontal, 32)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle(GoatL10n.string(.notesTitle, locale: locale))
            .accessibilityIdentifier("notes-unavailable")
    }
}
