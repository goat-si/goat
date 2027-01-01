import SwiftUI

extension String {
    var isBlank: Bool { allSatisfy(\.isWhitespace) }
}

/// The comment box of one issue or discussion. Every page that shows it has this same box, so its words outlive Back and a link, until
/// the app ends, and a comment that one page posted is gone from all of them.
@MainActor
@Observable
final class UnsentText {
    var text = ""
    /// The box is locked meanwhile, on every page.
    private(set) var isSending = false

    private static var boxes: [String: UnsentText] = [:]

    static func box(_ key: String) -> UnsentText {
        if let box = boxes[key] { return box }
        let box = UnsentText()
        boxes[key] = box
        return box
    }

    /// The words stay when `post` throws.
    func send<Result>(_ post: @MainActor (String) async throws -> Result) async throws -> Result {
        isSending = true
        defer { isSending = false }
        let result = try await post(text)
        text = ""
        return result
    }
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
