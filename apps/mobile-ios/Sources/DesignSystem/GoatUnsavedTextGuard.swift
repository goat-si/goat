import SwiftUI

extension String {
    var isBlank: Bool { allSatisfy(\.isWhitespace) }
}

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

extension GoatNavigator {
    /// The sheet on top. Taken when a request starts, for `close`.
    var topSheet: GoatPresentedLayer.ID? { presentations.last?.id }

    /// The page on top, in a sheet or not. Nil on a tab.
    var shownPage: GoatRoute? { presentations.last.map { $0.path.last ?? $0.root } ?? path.last }

    /// Closes the page of a request that has finished. By then the person may have closed its sheet, or opened it again and typed new text,
    /// so only the sheet the request started in is closed.
    func close(_ page: GoatRoute, in sheet: GoatPresentedLayer.ID?) {
        guard topSheet == sheet, shownPage == page else { return }
        goBack()
    }
}
