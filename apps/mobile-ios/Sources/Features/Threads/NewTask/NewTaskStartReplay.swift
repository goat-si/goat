import Foundation

/// The computer answered that the task did not start, or the request never left the phone. Its IDs are used up: the host keeps
/// a request ID with its answer for 30 minutes, so the next try needs new ones.
struct NewTaskStartRefused: LocalizedError {
    let reason: any Error
    var errorDescription: String? { GoatCoreError.userFacingMessage(for: reason) }

    /// Without one of these the host has decided. With one of them the task may be running.
    private static let unknownOutcomes = [
        "unknown_outcome", "no_answer", "timeout", "timed out", "disconnected", "not connected", "connection closed", "connection reset",
        "socket closed", "broken pipe",
    ]

    static func isDefinite(_ error: any Error) -> Bool {
        let text: String
        switch error {
        case let refusal as LiveStructuredRPCError: text = "\(refusal.reason) \(refusal.message)"
        case GoatCoreError.rpcFailure(let message): text = message
        default: return false
        }
        let lowered = text.lowercased()
        return !unknownOutcomes.contains(where: lowered.contains)
    }
}

/// A client whose starts can be repeated word for word after a lost answer.
protocol NewTaskStartReplayClient: Sendable {
    /// willStart gets the start_thread parameters just before they are sent, with the IDs of the uploaded files. Throws
    /// NewTaskStartRefused when the task certainly did not start.
    func enqueueNewThread(_ request: NewTaskEnqueueRequest, willStart: @Sendable (String) throws -> Void) async throws -> GoatThreadRef
    /// Sends the saved start again under its own request ID, or queues it while the computer is away. The host answers a
    /// repeated request with the thread it already made.
    func replayNewThread(_ submission: NewTaskPendingSubmission, environmentID: String) async throws -> GoatThreadRef
}

extension CutoverGatedGoatCoreClient: NewTaskStartReplayClient {
    func enqueueNewThread(_ request: NewTaskEnqueueRequest, willStart: @Sendable (String) throws -> Void) async throws -> GoatThreadRef {
        try await ensureCutoverAllowed(operation: "starting a new thread")
        guard let replay = underlying as? any NewTaskStartReplayClient else { return try await underlying.enqueueNewThread(request) }
        return try await replay.enqueueNewThread(request, willStart: willStart)
    }

    func replayNewThread(_ submission: NewTaskPendingSubmission, environmentID: String) async throws -> GoatThreadRef {
        try await ensureCutoverAllowed(operation: "starting a new thread")
        guard let replay = underlying as? any NewTaskStartReplayClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "replayNewThread")
        }
        return try await replay.replayNewThread(submission, environmentID: environmentID)
    }
}

extension DeferredLiveGoatCoreClient: NewTaskStartReplayClient {
    func enqueueNewThread(_ request: NewTaskEnqueueRequest, willStart: @Sendable (String) throws -> Void) async throws -> GoatThreadRef {
        let resolved = resolveForPenPairing()
        guard let replay = resolved as? any NewTaskStartReplayClient else { return try await resolved.enqueueNewThread(request) }
        return try await replay.enqueueNewThread(request, willStart: willStart)
    }

    func replayNewThread(_ submission: NewTaskPendingSubmission, environmentID: String) async throws -> GoatThreadRef {
        guard let replay = resolveForPenPairing() as? any NewTaskStartReplayClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "replayNewThread")
        }
        return try await replay.replayNewThread(submission, environmentID: environmentID)
    }
}

/// The files of tasks that wait in the outbox. The draft deletes its own copies once the outbox has the task.
struct NewTaskQueuedFiles {
    private static let prefix = "new-task-"
    /// A copy is made before its outbox entry, so a fresh folder without one is still being queued.
    private static let unusedLifetime: TimeInterval = 60 * 60
    let root: URL

    /// Below composer-drafts/attachments, where files are found again after an app update moved the container
    /// (ComposerDraftStore.rebaseAttachmentPath). Tests get their own folder.
    static var live: NewTaskQueuedFiles {
        let files = FileManager.default
        let base = NSClassFromString("XCTestCase") != nil
            ? files.temporaryDirectory.appendingPathComponent("composer-drafts-\(ProcessInfo.processInfo.processIdentifier)", isDirectory: true)
            : (files.urls(for: .applicationSupportDirectory, in: .userDomainMask).first ?? files.temporaryDirectory)
                .appendingPathComponent("composer-drafts", isDirectory: true)
        return NewTaskQueuedFiles(root: base.appendingPathComponent("attachments", isDirectory: true))
    }

    private func folder(_ entryID: String) -> URL { root.appendingPathComponent(Self.prefix + entryID, isDirectory: true) }

    func copy(_ items: [ComposerAttachmentItem], entryID: String) throws -> [ComposerAttachmentItem] {
        do {
            remove(entryID)
            return try items.enumerated().map { index, item in
                let source = LiveGoatCoreClient.resolveLocalAttachmentFileURL(from: item.localURI)
                let target = folder(entryID).appendingPathComponent(String(index), isDirectory: true)
                try FileManager.default.createDirectory(at: target, withIntermediateDirectories: true)
                let copy = target.appendingPathComponent(source.lastPathComponent)
                try FileManager.default.copyItem(at: source, to: copy)
                return ComposerAttachmentItem(
                    id: item.id, fileName: item.fileName, mimeType: item.mimeType, sizeLabel: item.sizeLabel, localURI: copy.absoluteString
                )
            }
        } catch {
            remove(entryID)
            throw error
        }
    }

    func remove(_ entryID: String) { try? FileManager.default.removeItem(at: folder(entryID)) }

    /// Deletes the copies of tasks that were sent, deleted, or belonged to a machine that is gone.
    func sweep(now: Date = Date(), waiting entryIDs: Set<String>) {
        let folders = (try? FileManager.default.contentsOfDirectory(at: root, includingPropertiesForKeys: [.contentModificationDateKey])) ?? []
        for folder in folders where folder.lastPathComponent.hasPrefix(Self.prefix) {
            guard !entryIDs.contains(String(folder.lastPathComponent.dropFirst(Self.prefix.count))),
                  let changed = (try? folder.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate,
                  now.timeIntervalSince(changed) > Self.unusedLifetime else { continue }
            try? FileManager.default.removeItem(at: folder)
        }
    }
}
