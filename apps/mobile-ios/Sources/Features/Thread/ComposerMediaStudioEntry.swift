import SwiftUI

/// Where the composer's + menu "Media Studio" row goes (RN `ThreadComposer.tsx:1139-1146`: shown for a started
/// thread, opens Media Studio on the thread's environment). A closure passed by the screen wins; otherwise the row
/// shows only when the navigator has the route registered (coordinator ruling: `canOpen(.mediaStudio)`).
@MainActor
enum ComposerMediaStudioEntry {
    static func action(
        explicit: (() -> Void)?,
        navigator: GoatNavigator?,
        environmentID: String?
    ) -> (() -> Void)? {
        if let explicit { return explicit }
        guard let navigator, let environmentID, !environmentID.isEmpty, navigator.canOpen(.mediaStudio) else {
            return nil
        }
        return { _ = navigator.navigate(.mediaStudio(environmentId: environmentID)) }
    }
}
