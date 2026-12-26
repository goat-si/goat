#if canImport(WebKit)
import SwiftUI

/// The alert actions retain this reply. UIKit can also discard an alert without calling
/// an action or the adaptive presentation delegate (e.g. programmatic dismissal).
@MainActor
final class ThreadMcpAppAlertReply: NSObject {
    let id: UUID
    private var completion: (@MainActor @Sendable (Bool) -> Void)?

    init(id: UUID, completion: @escaping @MainActor @Sendable (Bool) -> Void) {
        self.id = id
        self.completion = completion
    }

    func finish(_ accepted: Bool) {
        let callback = completion
        completion = nil
        callback?(accepted)
    }

    deinit {
        if let completion { Task { @MainActor in completion(false) } }
    }
}

#if canImport(UIKit)
import UIKit

extension ThreadMcpAppAlertReply: UIAdaptivePresentationControllerDelegate {
    func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
        finish(false)
    }
}

extension EnvironmentValues {
    @Entry var threadMcpAppAlerts: ThreadMcpAppAlertPresenter?
}

/// One anchor per thread screen, outside the lazy feed. Never select another scene
/// or present over an unrelated modal.
struct ThreadMcpAppAlertHost: ViewModifier {
    @StateObject private var alerts = ThreadMcpAppAlertPresenter()

    func body(content: Content) -> some View {
        content.environment(\.threadMcpAppAlerts, alerts)
            .background { Anchor(alerts: alerts).allowsHitTesting(false) }
            .onDisappear { alerts.dismissCurrent() }
    }

    private struct Anchor: UIViewControllerRepresentable {
        let alerts: ThreadMcpAppAlertPresenter

        func makeUIViewController(context: Context) -> UIViewController {
            let controller = UIViewController()
            controller.view.isUserInteractionEnabled = false
            alerts.anchor = controller
            return controller
        }

        func updateUIViewController(_ controller: UIViewController, context: Context) {}
    }
}

@MainActor
final class ThreadMcpAppAlertPresenter: ObservableObject, ThreadMcpAppConfirmationPresenter {
    weak var anchor: UIViewController?
    private weak var alert: UIAlertController?
    private weak var reply: ThreadMcpAppAlertReply?

    func present(_ request: ThreadMcpAppConfirmation, completion: @escaping @MainActor (Bool) -> Void) -> Bool {
        guard let anchor, let window = anchor.viewIfLoaded?.window, window.isKeyWindow,
              window.windowScene?.activationState == .foregroundActive,
              !anchor.isBeingDismissed, anchor.presentedViewController == nil, alert == nil else { return false }

        let reply = ThreadMcpAppAlertReply(id: request.id, completion: completion)
        let alert = UIAlertController(title: request.title, message: request.detail, preferredStyle: .alert)
        alert.addAction(UIAlertAction(title: GoatL10n.sourceText("Cancel"), style: .cancel) { _ in reply.finish(false) })
        alert.addAction(UIAlertAction(title: request.action, style: .default) { [weak alert] _ in
            // Save may present a share sheet immediately. Wait for UIKit's own dismissal,
            // including the case where the action runs after the alert has already gone.
            if let alert, alert.isBeingDismissed, let transition = alert.transitionCoordinator {
                let scheduled = transition.animate(alongsideTransition: nil) { context in
                    reply.finish(!context.isCancelled)
                }
                if !scheduled { reply.finish(false) }
            } else if let alert, alert.presentingViewController != nil {
                alert.dismiss(animated: true) { reply.finish(true) }
            } else {
                reply.finish(true)
            }
        })
        self.alert = alert
        self.reply = reply
        anchor.present(alert, animated: true)
        alert.presentationController?.delegate = reply
        return alert.presentingViewController != nil
    }

    func dismiss(id: UUID) {
        guard reply?.id == id else { return }
        dismissCurrent()
    }

    func dismissCurrent() {
        reply?.finish(false)
        alert?.dismiss(animated: true)
        alert = nil
        reply = nil
    }
}
#endif
#endif
