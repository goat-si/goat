import Foundation

/// Composer draft persistence (P5B2-01, U3-15): restore on open, save on change, flush on background.
extension ThreadDetailViewModel {
    var draftKey: String { ComposerDraftStore.key(environmentID: machineID, threadID: threadID) }

    /// Restores the stored draft; attachments whose staged file is gone are dropped.
    func restoreDraft() {
        draftPersistenceError = draftStore?.lastWriteError
        guard let record = draftStore?.draft(for: draftKey) else { return }
        isRestoringDraft = true
        defer { isRestoringDraft = false }
        draftText = record.text
        stagedAttachments = record.attachmentItems.filter { item in
            guard let url = URL(string: item.localURI), url.isFileURL else { return false }
            return FileManager.default.fileExists(atPath: url.path)
        }
    }

    func persistDraft() {
        guard !isRestoringDraft, let draftStore else { return }
        // Until the thread (and so its outbox) has loaded, a save never prunes saved copies an outbox entry may read.
        draftStore.setDraft(draftText, attachments: stagedAttachments, for: draftKey, pruneUnlisted: hasAppliedDetail)
        draftPersistenceError = draftStore.lastWriteError
    }

    /// Writes pending draft changes now (the app leaving the foreground, RN use-composer-drafts.ts:768-795).
    public func flushDraft() {
        draftStore?.flush()
    }

    /// Mirrors background save failures and external draft attachments (such as Terminal's "Attach output")
    /// into the mounted composer using one retained NotificationCenter observer removed in `deinit`.
    func observeDraftStoreErrors() {
        if let existing = draftStoreErrorObserver {
            draftNotificationCenter.removeObserver(existing)
            draftStoreErrorObserver = nil
        }
        guard let draftStore else { return }
        let expectedKey = draftKey
        draftStoreErrorObserver = draftNotificationCenter.addObserver(
            forName: nil,
            object: draftStore,
            queue: nil
        ) { [weak self] notification in
            if notification.name == ComposerDraftStore.errorDidChangeNotification {
                let message = draftStore.lastWriteError
                Task { @MainActor [weak self] in
                    self?.draftPersistenceError = message
                }
            } else if notification.name == ComposerDraftStore.draftDidChangeNotification,
                      (notification.userInfo?[ComposerDraftStore.draftKeyUserInfoKey] as? String) == expectedKey {
                let isHydrated = (notification.userInfo?[ComposerDraftStore.draftHydratedUserInfoKey] as? Bool) == true
                Task { @MainActor [weak self] in
                    if isHydrated {
                        self?.applyHydratedDraftIfUntouched()
                    } else {
                        self?.syncExternalDraftAttachments()
                    }
                }
            }
        }
    }

    private func applyHydratedDraftIfUntouched() {
        guard draftText.isEmpty && stagedAttachments.isEmpty else { return }
        restoreDraft()
    }

    private func syncExternalDraftAttachments() {
        guard let record = draftStore?.draft(for: draftKey) else { return }
        let existingIDs = Set(stagedAttachments.map(\.id))
        let additions = record.attachmentItems.filter { item in
            guard !existingIDs.contains(item.id),
                  let url = URL(string: item.localURI), url.isFileURL else { return false }
            return FileManager.default.fileExists(atPath: url.path)
        }
        guard !additions.isEmpty else { return }
        isRestoringDraft = true
        defer { isRestoringDraft = false }
        stagedAttachments.append(contentsOf: additions)
    }

    /// Keeps saved attachment copies while a send or an outbox entry reads them.
    func pinDraftAttachments(_ attachments: [ComposerAttachmentItem]) {
        draftStore?.pinAttachments(attachments.map(\.id), for: draftKey)
    }

    func unpinDraftAttachments(_ attachments: [ComposerAttachmentItem]) {
        draftStore?.unpinAttachments(attachments.map(\.id), for: draftKey)
    }

    /// Pins what the outbox entries read and releases what they no longer read (also after a restart, when the
    /// loaded outbox brings entries of an earlier process).
    func syncOutboxAttachmentPins() {
        let ids = Set(outboxEntries.flatMap { $0.attachments.map(\.id) })
        let added = ids.subtracting(outboxPinnedAttachmentIDs)
        let removed = outboxPinnedAttachmentIDs.subtracting(ids)
        outboxPinnedAttachmentIDs = ids
        draftStore?.pinAttachments(Array(added), for: draftKey)
        draftStore?.unpinAttachments(Array(removed), for: draftKey)
    }
}
