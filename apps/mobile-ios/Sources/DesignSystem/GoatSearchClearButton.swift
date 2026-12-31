import SwiftUI

/// The button at the end of every search field (MOB-CRAFT-05). With text, a filled X empties the field and keeps the keyboard. Focused and
/// empty, a plain X leaves the search, so nothing offers to clear an empty field.
struct GoatSearchClearButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Binding var text: String
    let focus: FocusState<Bool>.Binding
    /// Closes a search that opens and closes. A field that is always on screen only gives up the keyboard.
    var onExit: (() -> Void)?

    var body: some View {
        if focus.wrappedValue || !text.isEmpty {
            let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            Button {
                if !text.isEmpty {
                    text = ""
                    focus.wrappedValue = true
                } else {
                    focus.wrappedValue = false
                    onExit?()
                }
            } label: {
                Image(systemName: text.isEmpty ? "xmark" : "xmark.circle.fill")
                    .font(.system(size: text.isEmpty ? 15 : 17, weight: text.isEmpty ? .medium : .regular))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            // It acts on its field and closes the keyboard itself.
            .ownsKeyboard()
            .accessibilityLabel(text.isEmpty ? GoatL10n.sourceText("Close search", locale: language) : GoatL10n.sourceText("Clear search", locale: language))
        }
    }
}
