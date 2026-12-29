#if os(iOS)
import SwiftUI

/// The editor of the thread composer, updated only when something it shows or acts on has changed. The composer around it is
/// evaluated again for each tool call and each piece of a reply, and none of that is the text view's business while someone types.
///
/// The closures are left out of the comparison. They read the view model and the composer's state when they run.
///
/// SwiftUI may compare views on its render thread. So this compares plain values taken when the view was made, and nothing that
/// belongs to the main actor. A check for the main thread here would end the app.
struct ComposerQuietEditor: View, Equatable {
    /// What the editor shows and acts on.
    struct Shown: Equatable, Sendable {
        /// The draft of this evaluation. The editor's binding reads the current one, which is the same on both sides.
        let text: String
        let owner: ObjectIdentifier
        let placeholder: String
        let textColor: UIColor
        let placeholderColor: UIColor
        let tintColor: UIColor
        let enterBehavior: ComposerEnterBehavior
        let cursorRequest: Int?
        let focusRequest: ComposerFocusRequest?
        let blurRequests: Int
        let externalMutationRevision: UInt64
        let tracksExternalMutations: Bool
        let acceptsInput: Bool
    }

    private let shown: Shown
    private let editor: ComposerTextEditor

    init(shownText: String, owner: ObjectIdentifier, editor: ComposerTextEditor) {
        self.editor = editor
        shown = Shown(
            text: shownText, owner: owner, placeholder: editor.placeholder, textColor: editor.textColor,
            placeholderColor: editor.placeholderColor, tintColor: editor.tintColor, enterBehavior: editor.enterBehavior,
            cursorRequest: editor.cursorRequest, focusRequest: editor.focusRequest, blurRequests: editor.blurRequests,
            externalMutationRevision: editor.externalMutationRevision,
            tracksExternalMutations: editor.tracksExternalMutations, acceptsInput: editor.acceptsInput
        )
    }

    var body: some View { editor }

    nonisolated static func == (lhs: Self, rhs: Self) -> Bool { lhs.shown == rhs.shown }
}
#endif
