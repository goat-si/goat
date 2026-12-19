import Foundation

/// The identity of a thread chrome load: the thread, and its Git status revision (#6716) read under the key the
/// header's and Git sheets' actions record (P13G-03). A Git action that changes the branch reloads the chrome, so the
/// header's quick action follows the new status (RN reads the live Git status, `ThreadGitControls.tsx:52-109`).
struct ThreadChromeReloadKey: Hashable {
    var threadID: String
    var gitStatusRevision: UInt64

    @MainActor
    init(threadID: String, thread: GoatThreadRef, store: ThreadGitActionFeedbackStore) {
        self.threadID = threadID
        self.gitStatusRevision = store.statusRevision(for: thread)
    }
}
