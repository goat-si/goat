import SwiftUI
#if canImport(UIKit) && os(iOS)
import UIKit

/// Finds the sheets and popovers that screens present by themselves, above the ones the navigator knows. A page opened by a
/// link would land under them, so they close first.
struct GoatLocalSheetsAnchor: UIViewRepresentable {
    let navigator: GoatNavigator

    func makeUIView(context: Context) -> UIView {
        let view = UIView(frame: .zero)
        view.isHidden = true
        view.isUserInteractionEnabled = false
        navigator.closeLocalSheets = { [weak view, weak navigator] open in
            guard let root = view?.window?.rootViewController, let navigator else { return false }
            return Self.close(above: navigator.presentations.count, from: root, then: open)
        }
        return view
    }

    func updateUIView(_ uiView: UIView, context: Context) {}

    /// False when nothing covers the navigator's own layers. A sheet that refuses to be dismissed stays, and the link with it.
    private static func close(above known: Int, from root: UIViewController, then open: @escaping @MainActor () -> Void) -> Bool {
        var layers: [UIViewController] = []
        var top = root
        while let next = top.presentedViewController, !next.isBeingDismissed {
            // An active search field is a presented controller too, and it covers nothing.
            if !(next is UISearchController) { layers.append(next) }
            top = next
        }
        guard layers.count > known else { return false }
        if layers[known...].contains(where: { $0.isModalInPresentation }) { return true }
        layers[known].presentingViewController?.dismiss(animated: true) { open() }
        return true
    }
}
#endif
