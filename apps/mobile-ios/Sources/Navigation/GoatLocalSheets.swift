import SwiftUI

/// What happened to the sheets a screen presents by itself, which the navigator does not know.
enum GoatLocalSheetsAnswer {
    /// There are none, so a page can open now.
    case none
    /// They are closing, and the page opens when they are gone.
    case closing
    /// One of them must stay.
    case refused
}

extension GoatNavigator {
    /// Opens now, or after the sheets a screen presented by itself have closed, since a page would lie under them. A link
    /// tapped in a sheet that must stay does nothing. One from outside the app still opens, under it, so it is not lost. A form with
    /// unsaved text asks first, and the link opens when the form is gone.
    @discardableResult
    func aboveLocalSheets(fromOutside: Bool = false, _ open: @escaping @MainActor (GoatNavigator) -> Bool) -> Bool {
        if let form = unsavedForms.last(where: \.hasUnsavedText) {
            form.link = { [weak self] in _ = self?.aboveLocalSheets(fromOutside: fromOutside, open) }
            form.ask()
            return true
        }
        switch closeLocalSheets?({ [weak self] in if let self { _ = open(self) } }) ?? .none {
        case .none: return open(self)
        case .closing: return true
        case .refused: return fromOutside && open(self)
        }
    }

    /// Opens a link that did not come from the screen on top: a notification, a quick action or another app.
    @discardableResult
    func openFromOutside(_ link: GoatDeepLink) -> Bool {
        // A share only waits for the app root to take it.
        if case .shareHandoff = link { return open(link) }
        return aboveLocalSheets(fromOutside: true) { $0.open(link) }
    }
}

#if canImport(UIKit) && os(iOS)
import UIKit

/// Finds the sheets and popovers above the ones the navigator knows, in this window only.
struct GoatLocalSheetsAnchor: UIViewRepresentable {
    let navigator: GoatNavigator

    func makeUIView(context: Context) -> UIView {
        let view = UIView(frame: .zero)
        view.isHidden = true
        view.isUserInteractionEnabled = false
        let closer = GoatLocalSheetCloser()
        navigator.closeLocalSheets = { [weak view, weak navigator] open in
            guard let root = view?.window?.rootViewController, let navigator else { return .none }
            return closer.close(above: navigator.presentations.count, from: root, then: open)
        }
        return view
    }

    func updateUIView(_ uiView: UIView, context: Context) {}
}

@MainActor
private final class GoatLocalSheetCloser {
    /// What opens when the sheets are gone. Of links tapped while they close, the last one counts.
    private var pending: (@MainActor () -> Void)?

    func close(above known: Int, from root: UIViewController, then open: @escaping @MainActor () -> Void) -> GoatLocalSheetsAnswer {
        if pending != nil {
            pending = open
            return .closing
        }
        var layers: [UIViewController] = []
        var top = root
        while let next = top.presentedViewController, !next.isBeingDismissed {
            // An active search field is a presented controller too, and it covers nothing.
            if !(next is UISearchController) { layers.append(next) }
            top = next
        }
        guard layers.count > known, let presenter = layers[known].presentingViewController else { return .none }
        if layers[known...].contains(where: { $0.isModalInPresentation }) { return .refused }
        pending = open
        presenter.dismiss(animated: true) {
            let open = self.pending
            self.pending = nil
            open?()
        }
        return .closing
    }
}
#endif
