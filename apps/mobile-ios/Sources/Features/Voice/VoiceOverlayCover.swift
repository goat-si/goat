import Foundation

/// Takes one window out of VoiceOver's reach while a call covers it, and gives it back. A window that something else had
/// already hidden is not touched, so it is not shown by mistake either.
@MainActor
final class VoiceOverlayCover<Window: AnyObject> {
    private weak var covered: Window?
    private let isHidden: (Window) -> Bool
    private let setHidden: (Window, Bool) -> Void

    init(isHidden: @escaping (Window) -> Bool, setHidden: @escaping (Window, Bool) -> Void) {
        self.isHidden = isHidden
        self.setHidden = setHidden
    }

    /// The window under the call, or nil when nothing covers the app.
    func cover(_ window: Window?) {
        if let covered {
            if covered === window { return }
            setHidden(covered, false)
            self.covered = nil
        }
        guard let window, !isHidden(window) else { return }
        setHidden(window, true)
        covered = window
    }
}
