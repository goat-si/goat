import CoreGraphics
import Observation

/// Which workspace chrome the window gets (RN `resolveWorkspaceChrome`, `workspace-tabs-state.ts:270-345`).
public enum WorkspaceShellLayout: Equatable, Sendable {
    /// iPhone: one stack with the floating dock (`usesMuseDock`).
    case phoneDock
    /// iPad with room for columns: the selected tab in the primary column, the thread in the detail column.
    case padSplit
    /// iPad without room for columns (Slide Over, narrow Split View): the primary column alone, still with its
    /// bottom tab bar, and pages pushed over it. RN never shows the dock on iPad.
    case padCollapsed

    /// RN `deriveLayout` (`lib/layout.ts:126-160`). iPad lays the workspace out in UIKit columns, so it splits
    /// on a regular horizontal size class with a usable width of at least sidebar 280 + detail 320. Any other
    /// device splits only at 720 x 600 points, which no iPhone window reaches, so phones keep the dock in
    /// landscape too.
    public static func resolve(
        isPad: Bool,
        horizontalSizeClassIsRegular: Bool,
        width: CGFloat,
        height: CGFloat,
        horizontalSafeArea: CGFloat
    ) -> WorkspaceShellLayout {
        if isPad {
            let usableWidth = max(0, width - horizontalSafeArea)
            return horizontalSizeClassIsRegular && usableWidth >= 280 + 320 ? .padSplit : .padCollapsed
        }
        return width >= 720 && height >= 600 ? .padSplit : .phoneDock
    }

    public var usesColumns: Bool { self == .padSplit }
    public var usesDock: Bool { self == .phoneDock }
}

/// Whether the keyboard is up, as far as the dock is concerned (RN `createDockKeyboardStore`,
/// `workspace-dock-keyboard.ts:14-56`). Going to the background counts as the keyboard going away, because
/// iOS sends no hide notification then and the dock would otherwise stay hidden.
@MainActor
@Observable
public final class WorkspaceKeyboardState {
    public enum Event: Sendable {
        case willShow
        case didShow
        case didHide
        case enteredBackground
    }

    public private(set) var isVisible = false

    public init() {}

    /// `endFrame` is where a show says the keyboard ends up, `screen` the bounds of that screen, and `isTyping` whether
    /// something that takes typing has the focus. Once the keyboard has been used, UIKit posts a show on every turn of the
    /// phone even while the keyboard is down, with no hide after it, so a show counts only while someone types and its frame
    /// is on the screen. A show that does not say its frame or screen counts by the focus alone.
    public func handle(_ event: Event, endFrame: CGRect? = nil, screen: CGRect? = nil, isTyping: Bool = true) {
        let next: Bool
        switch event {
        case .willShow, .didShow:
            if let endFrame, let screen {
                next = isTyping && Self.isDocked(endFrame, on: screen)
            } else {
                next = isTyping
            }
        case .didHide, .enteredBackground:
            next = false
        }
        if next != isVisible { isVisible = next }
    }

    /// An iPhone keyboard on the screen reaches its bottom edge. The shows without a keyboard have an empty frame at that
    /// edge, or the frame from before the turn, which lies in the middle of the screen. On a very small screen that old frame
    /// can reach the edge too, which is why the focus counts as well.
    static func isDocked(_ frame: CGRect, on screen: CGRect) -> Bool {
        !frame.isEmpty && frame.intersects(screen) && frame.maxY >= screen.maxY - 1
    }
}
