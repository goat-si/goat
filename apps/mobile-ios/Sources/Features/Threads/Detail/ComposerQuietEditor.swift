#if os(iOS)
import SwiftUI

/// The editor of the thread composer, updated only when something it shows or acts on has changed. The composer around it is
/// evaluated again for each tool call and each piece of a reply, and none of that is the text view's business while someone types.
///
/// The closures are left out of the comparison. They read the view model and the composer's state when they run.
struct ComposerQuietEditor: View, Equatable {
    /// The draft of this evaluation. The editor's binding reads the current one, which is the same on both sides.
    let shownText: String
    let owner: ObjectIdentifier
    let editor: ComposerTextEditor

    var body: some View { editor }

    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        MainActor.assumeIsolated {
            lhs.shownText == rhs.shownText && lhs.owner == rhs.owner && lhs.editor.isShownLike(rhs.editor)
        }
    }
}

extension ComposerTextEditor {
    func isShownLike(_ other: Self) -> Bool {
        placeholder == other.placeholder && textColor == other.textColor && placeholderColor == other.placeholderColor
            && tintColor == other.tintColor && enterBehavior == other.enterBehavior && cursorRequest == other.cursorRequest
            && focusRequest == other.focusRequest && blurRequests == other.blurRequests
            && externalMutationRevision == other.externalMutationRevision
            && tracksExternalMutations == other.tracksExternalMutations && acceptsInput == other.acceptsInput
    }
}
#endif
