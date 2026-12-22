import Foundation

extension ComposerDraftStore {
    /// Puts `text` into the draft of `key` when that draft has no text (RN `linkedThreadDraftAction` "fill"). An open
    /// composer picks it up through the same notification the stored drafts arrive by.
    @discardableResult
    func prefillEmptyDraft(_ text: String, for key: String) -> Task<Void, Never> {
        Task { @MainActor in
            // `flush` queues behind the first read of the drafts file, so off the main thread it returns only once a
            // draft typed in an earlier launch is visible here.
            await Task.detached(priority: .userInitiated) { self.flush() }.value
            let held = self.draft(for: key)
            guard held?.text.isEmpty ?? true else { return }
            self.setDraft(text, attachments: held?.attachmentItems ?? [], for: key, pruneUnlisted: false)
            self.postDraftChange(for: key, hydrated: true)
        }
    }
}
