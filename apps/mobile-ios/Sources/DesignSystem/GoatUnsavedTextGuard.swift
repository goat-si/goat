import SwiftUI

extension View {
    /// For a sheet with text that is not saved: a swipe does not close it, and its Cancel or Close button sets `asksToDiscard` first.
    func goatKeepsUnsavedText(_ hasUnsavedText: Bool, asksToDiscard: Binding<Bool>, onDiscard: @escaping () -> Void) -> some View {
        interactiveDismissDisabled(hasUnsavedText)
            .alert(GoatL10n.sourceText("Discard changes?"), isPresented: asksToDiscard) {
                Button(GoatL10n.sourceText("Keep editing"), role: .cancel) {}
                Button(GoatL10n.sourceText("Discard changes"), role: .destructive, action: onDiscard)
            } message: {
                Text(GoatL10n.sourceText("Your unsaved changes will be lost."))
            }
    }
}
