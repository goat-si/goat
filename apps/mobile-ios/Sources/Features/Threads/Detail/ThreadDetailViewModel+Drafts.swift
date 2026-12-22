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
                // Read here, before anything typed meanwhile saves over it.
                let written = draftStore.draft(for: expectedKey)?.text ?? ""
                Task { @MainActor [weak self] in
                    if isHydrated {
                        self?.applyHydratedDraftIfUntouched()
                    } else {
                        self?.syncExternalDraftAttachments()
                        self?.mergeReviewComments(from: written)
                    }
                }
            }
        }
    }

    private func applyHydratedDraftIfUntouched() {
        guard draftText.isEmpty && stagedAttachments.isEmpty else { return }
        restoreDraft()
    }

    /// A review comment is written to the stored draft while this thread is open. The open draft takes it over, or the next
    /// key pressed would save over it.
    private func mergeReviewComments(from written: String) {
        guard written.contains("<review_comment"), written != draftText else { return }
        // Nothing was typed or sent since: the stored draft is the open one plus the comment.
        if editingQueuedEntry == nil, draftStore?.draft(for: draftKey)?.text == written {
            draftText = written
            return
        }
        // The composer holds a queued message that is being edited. The comment belongs to the draft that comes back after it.
        let current = editingQueuedEntry == nil ? draftText : stashedDraftBeforeQueuedEdit ?? ""
        let missing = Self.reviewComments(in: written).filter { !current.contains($0) && !draftText.contains($0) }
        if !missing.isEmpty {
            let merged = ([current].filter { !$0.isEmpty } + missing).joined(separator: "\n\n")
            if editingQueuedEntry == nil { draftText = merged } else { stashedDraftBeforeQueuedEdit = merged }
        }
        persistDraft()
    }

    private static func reviewComments(in text: String) -> [String] {
        guard let regex = try? NSRegularExpression(pattern: #"<review_comment\b[^>]*>[\s\S]*?</review_comment>"#) else { return [] }
        let source = text as NSString
        return regex.matches(in: text, range: NSRange(location: 0, length: source.length)).map { source.substring(with: $0.range) }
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
