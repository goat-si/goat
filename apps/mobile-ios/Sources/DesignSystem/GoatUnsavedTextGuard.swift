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

    /// The words stay when `post` throws. Nil without a call while another page sends.
    func send<Result>(_ post: @MainActor (String) async throws -> Result) async throws -> Result? {
        guard !isSending else { return nil }
        isSending = true
        defer { isSending = false }
        let result = try await post(text)
        text = ""
        return result
    }
}

extension View {
    /// For a sheet with text that is not saved: a swipe does not close it, its Cancel or Close button sets `asksToDiscard` first, and a link
    /// that would take it away waits for the same question.
    /// A form that `isBusy` stays until it is done, whatever the answer is. Without `isBusy`, `onDiscard` has to close the form.
    func goatKeepsUnsavedText(
        _ hasUnsavedText: Bool, isBusy: Bool = false, asksToDiscard: Binding<Bool>, onDiscard: @escaping () -> Void
    ) -> some View {
        modifier(GoatUnsavedTextKeeper(hasUnsavedText: hasUnsavedText || isBusy, isBusy: isBusy, asksToDiscard: asksToDiscard, onDiscard: onDiscard))
    }

    /// For what had to wait for a form, such as content shared into the app.
    func whenUnsavedFormsAreGone(_ navigator: GoatNavigator, perform: @escaping () -> Void) -> some View {
        onChange(of: navigator.unsavedForms.isEmpty) { _, areGone in if areGone { perform() } }
    }
}

/// A form on screen, for the links that would close it.
@MainActor
final class GoatUnsavedForm {
    var hasUnsavedText = false
    var isBusy = false
    var ask: () -> Void = {}
    /// Opens the link that waits. It runs when the form is gone, discarded or saved.
    var link: (() -> Void)?
    private var isDiscarding = false

    /// Another alert can take the place of the question. A link nobody answered for does not open later.
    func questionChanged(isOpen: Bool) {
        if isOpen { isDiscarding = false } else if !isDiscarding { link = nil }
    }

    func discard(_ close: () -> Void) {
        guard !isBusy else { return link = nil }
        isDiscarding = true
        // The form is still on screen while it closes.
        hasUnsavedText = false
        close()
    }
}

private struct GoatUnsavedTextKeeper: ViewModifier {
    let hasUnsavedText: Bool
    let isBusy: Bool
    @Binding var asksToDiscard: Bool
    let onDiscard: () -> Void

    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @State private var form = GoatUnsavedForm()

    func body(content: Content) -> some View {
        content
            .interactiveDismissDisabled(hasUnsavedText)
            .alert(GoatL10n.sourceText("Discard changes?"), isPresented: $asksToDiscard) {
                Button(GoatL10n.sourceText("Keep editing"), role: .cancel) { form.link = nil }
                Button(GoatL10n.sourceText("Discard changes"), role: .destructive) { form.discard(onDiscard) }
            } message: {
                Text(GoatL10n.sourceText("Your unsaved changes will be lost."))
            }
            .onChange(of: hasUnsavedText, initial: true) { _, unsaved in form.hasUnsavedText = unsaved }
            .onChange(of: asksToDiscard) { _, asks in form.questionChanged(isOpen: asks) }
            .onChange(of: isBusy, initial: true) { _, busy in form.isBusy = busy }
            .onAppear {
                form.ask = { asksToDiscard = true }
                navigator?.keep(form)
            }
            .onDisappear {
                navigator?.release(form)
                let link = form.link
                form.link = nil
                link?()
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
