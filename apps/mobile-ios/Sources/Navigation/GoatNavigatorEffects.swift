#if canImport(UIKit)
import UIKit
#endif

extension GoatNavigatorEffects {
    /// UIKit keyboard dismissal and selection feedback; no-ops where UIKit is absent (SwiftPM on macOS).
    public static var platformDefault: GoatNavigatorEffects {
        #if canImport(UIKit)
        GoatNavigatorEffects(
            dismissKeyboard: {
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
            },
            selectionHaptic: {
                UISelectionFeedbackGenerator().selectionChanged()
            }
        )
        #else
        .none
        #endif
    }
}
