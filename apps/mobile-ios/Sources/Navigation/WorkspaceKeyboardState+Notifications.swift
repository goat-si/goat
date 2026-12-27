#if canImport(UIKit)
import UIKit

/// Reads a keyboard show as UIKit posts it, for every screen that changes when the keyboard comes. Once the keyboard has been
/// used, UIKit posts a show on every turn of the phone, also while the keyboard is down.
extension WorkspaceKeyboardState {
    /// UIKit sends the screen the keyboard is on as the notification's object, with its bounds already turned.
    func handleShow(_ event: Event, _ note: Notification) {
        handle(
            event,
            endFrame: note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect,
            screen: (note.object as? UIScreen)?.bounds,
            isTyping: UIResponder.workspaceFocused() is any UIKeyInput
        )
    }

    /// Whether this show brings a keyboard, for a screen that answers it once and keeps no state.
    static func isKeyboard(shownBy note: Notification) -> Bool {
        let keyboard = WorkspaceKeyboardState()
        keyboard.handleShow(.willShow, note)
        return keyboard.isVisible
    }
}

private extension UIResponder {
    private static weak var workspaceReported: UIResponder?

    static func workspaceFocused() -> UIResponder? {
        workspaceReported = nil
        // An action sent to nil goes to the first responder.
        UIApplication.shared.sendAction(#selector(workspaceReportFocus), to: nil, from: nil, for: nil)
        return workspaceReported
    }

    @objc func workspaceReportFocus() { UIResponder.workspaceReported = self }
}
#endif
