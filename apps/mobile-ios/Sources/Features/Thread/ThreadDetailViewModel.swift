import Foundation
import Observation
import UniformTypeIdentifiers

@Observable
@MainActor
public final class ThreadDetailViewModel {
    nonisolated static let appStagingDirectoryName = "t3-composer-attachments"

    public let threadID: String
    public let machineID: String?
    public let client: any GoatCoreClientProtocol
    public let renderContract: ThreadFeedRenderContract
    public let biometricAuthorizer: any BiometricApprovalAuthorizer
    public let streamingTail = ThreadStreamingTailStore()
    /// Folds, groups and rows the reader opened; lives as long as this thread screen (RN `ThreadFeed.tsx:226-232`).
    public let feedState = ThreadFeedState()

    public var draftText: String = "" {
        didSet { persistDraft() }
    }
    public var sendErrorMessage: String?
    public var isModelPickerPresented: Bool = false
    public var stagedAttachments: [ComposerAttachmentItem] = [] {
        didSet { persistDraft() }
    }
    public var inlineAskDrafts: [String: String] = [:]
    /// Drafts of the pending question cards: request id, then question id (RN parent drafts, kept while paging).
    public var pendingQuestionDrafts: [String: [String: ThreadUserInputDraftAnswer]] = [:]
    /// A failed answer or dismissal, shown as an alert over the pending cards (RN "Could not send answer").
    public var pendingRequestError: ThreadPendingRequestError?
    public var scrollState: ThreadScrollAnchorState = ThreadScrollAnchorState()

    public internal(set) var isSending: Bool = false
    public internal(set) var isStoppingRun: Bool = false
    public internal(set) var isStagingAttachments: Bool = false
    public internal(set) var inFlightOutboxIDs: Set<String> = []
    public internal(set) var inFlightDecisionIDs: Set<String> = []
    public internal(set) var loadState: ThreadDetailLoadState = .idle
    public internal(set) var composerConfig: ComposerConfiguration = ComposerConfiguration()
    public internal(set) var outboxEntries: [OutboxMessageEntry] = [] {
        didSet { syncOutboxAttachmentPins() }
    }
    /// Attachment ids the outbox entries read, pinned in the draft store so a draft save never prunes them.
    var outboxPinnedAttachmentIDs: Set<String> = []
    /// Entries this process queued, each with the last snapshot request that started before it was queued. Only a
    /// snapshot requested later is authoritative for it; older ones in flight merge it back instead of dropping it.
    var locallyQueuedOutboxEntries: [LocallyQueuedOutboxEntry] = []
    /// Counts detail requests (load, refresh, stop, resume) in the order they start.
    var snapshotRequestCounter: UInt64 = 0
    var feedUpdateGeneration: UInt64 = 0
    /// The request number of the newest snapshot whose outbox was applied; older snapshots do not replace it.
    var lastAppliedOutboxRequest: UInt64 = 0
    public let preferences: ComposerPreferences
    /// Per environment + thread draft persistence (P5B2-01); nil keeps the draft in memory only.
    public let draftStore: ComposerDraftStore?
    var isRestoringDraft = false
    public internal(set) var sideChatAlert: ComposerAlert?
    public internal(set) var openedSideChat: ThreadSummary?
    var isStartingSideChat = false
    /// Set by the composer bar when it can open a started side chat; /side and /btw stay dormant without it.
    public var canOpenSideChat = false
    public internal(set) var draftPersistenceError: String?
    public internal(set) var runState: ComposerRunState = .idle
    public internal(set) var connection: ComposerConnectionState = .connected
    public internal(set) var resumeFailureTitle: String?
    public internal(set) var isResuming: Bool = false
    public internal(set) var liveReconnectStartedAt: Date?
    private var configWriteChain: Task<Void, Never>?
    /// The last configuration the host confirmed (load or a successful write); failed writes roll back to it.
    var confirmedComposerConfig: ComposerConfiguration = ComposerConfiguration()
    var hasAppliedDetail = false
    private var configWriteGeneration: UInt64 = 0

    /// Explicit `load()` / `stopActiveRun()` generation is isolated from `silentRefreshGeneration`
    /// so confirming a send never cancels an active explicit `load()` and strands `loadState = .loading`.
    var explicitLoadGeneration: UInt64 = 0
    var silentRefreshGeneration: UInt64 = 0
    var detachedCountedMessageIDs: Set<String> = []
    var ownedStagedFileURLsByID: [String: URL] = [:]
    var pendingOptimisticMessages: [ThreadMessageItem] = []
    var recentlyConfirmedMessages: [ThreadMessageItem] = []
    var activeStagingOperationCount: Int = 0
    var pendingStagingTasks: [Task<Void, Never>] = []
    var pendingCleanupTasks: [UUID: Task<Void, Never>] = [:]

    public init(
        threadID: String,
        machineID: String? = nil,
        client: any GoatCoreClientProtocol,
        renderContract: ThreadFeedRenderContract = .nativeDefault,
        biometricAuthorizer: any BiometricApprovalAuthorizer = FailClosedBiometricAuthorizer(),
        preferences: ComposerPreferences = .load(),
        draftStore: ComposerDraftStore? = nil
    ) {
        self.preferences = preferences
        self.draftStore = draftStore
        self.threadID = threadID
        self.machineID = machineID
        self.client = client
        self.renderContract = renderContract
        self.biometricAuthorizer = biometricAuthorizer
        restoreDraft()
        observeDraftStoreErrors()
    }

    /// Composite machine + thread identity used by SwiftUI `.task(id:)` so switching to an identical
    /// `threadID` on another machine always reloads cleanly.
    public var loadTaskKey: String {
        "\(machineID ?? "default")::\(threadID)"
    }


    public var streamingTailMessageID: String? {
        streamingTail.messageID
    }

    public var streamingTailText: String {
        streamingTail.text
    }

    public var messages: [ThreadMessageItem] {
        if case .loaded(let detail) = loadState {
            return detail.messages
        }
        return []
    }

    public var availableModels: [ComposerModelOption] {
        if case .loaded(let detail) = loadState {
            return detail.availableModels
        }
        return []
    }

    public var isStreamingActive: Bool {
        if case .loaded(let detail) = loadState {
            return detail.isStreamingActive || streamingTail.messageID != nil
        }
        return false
    }

    public var isMachineOffline: Bool {
        if case .loaded(let detail) = loadState {
            return detail.isMachineOffline
        }
        return false
    }

    public var isDetailLoaded: Bool {
        if case .loaded = loadState { return true }
        return false
    }

    public var canSendDraft: Bool {
        isDetailLoaded
            && (!draftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !stagedAttachments.isEmpty)
            && !isSending
            && !isStagingAttachments
    }

    public func load() async {
        explicitLoadGeneration &+= 1
        silentRefreshGeneration &+= 1
        let gen = explicitLoadGeneration
        loadState = .loading
        let requested = beginSnapshotRequest()
        do {
            let detail = try await client.loadThreadDetail(threadID: threadID, machineID: machineID)
            guard gen == explicitLoadGeneration else { return }
            applyLoadedDetail(detail, requestedAt: requested)
        } catch {
            guard gen == explicitLoadGeneration else { return }
            loadState = .failed(error.localizedDescription)
        }
    }

    /// Refreshes thread state in place without resetting `loadState` to `.loading` or tearing down the feed
    /// on transient errors (Audit-N2 P0-5, `RENDER-STABILITY-01`).
    public func refreshSilently() async {
        silentRefreshGeneration &+= 1
        let explicitGen = explicitLoadGeneration
        let silentGen = silentRefreshGeneration
        let requested = beginSnapshotRequest()
        do {
            let detail = try await client.loadThreadDetail(threadID: threadID, machineID: machineID)
            guard explicitGen == explicitLoadGeneration, silentGen == silentRefreshGeneration else { return }
            applyLoadedDetail(detail, requestedAt: requested)
        } catch {
            guard explicitGen == explicitLoadGeneration, silentGen == silentRefreshGeneration else { return }
            if case .loaded = loadState {
                sendErrorMessage = "Saved, but failed to refresh thread: \(error.localizedDescription)"
            } else {
                loadState = .failed(error.localizedDescription)
            }
        }
    }

    /// Sends the draft. While a turn runs the tap steers or queues per the follow-up preference and the
    /// long-press alternate picks the other (RN `use-thread-composer-state.ts:815-867`).
    public func sendDraft(action: ComposerSendAction = .primary) async {
        guard !isSending, !isStagingAttachments else { return }
        guard case .loaded(let loadedDetail) = loadState else {
            sendErrorMessage = "Cannot send while thread is not loaded."
            return
        }
        if let scopedMachineID = machineID, loadedDetail.summary.machineID != scopedMachineID {
            sendErrorMessage = "Thread belongs to a different host."
            return
        }
        let rawDraft = draftText
        let trimmed = rawDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let attachmentsSnapshot = stagedAttachments
        guard !trimmed.isEmpty || !attachmentsSnapshot.isEmpty else { return }
        if let side = ComposerSideChatCommand.parse(rawDraft) { return await startSideChat(side) }

        if isMachineOffline {
            await enqueueSnapshotToOutbox(rawDraft: rawDraft, trimmed: trimmed, attachments: attachmentsSnapshot)
            return
        }

        let dispatchMode = ComposerSendPresentation.dispatchMode(trailingControlInput, action: action)
        // The saved copies stay while this send reads them, whatever is typed meanwhile.
        pinDraftAttachments(attachmentsSnapshot)
        defer { unpinDraftAttachments(attachmentsSnapshot) }
        isSending = true
        sendErrorMessage = nil
        draftText = ""
        stagedAttachments = []
        defer { isSending = false }

        // Optimistic user message ensures the utterance never vanishes during network latency (Audit-N2 P1-4).
        let optimisticID = "optimistic-\(UUID().uuidString)"
        let attachmentSuffix = attachmentsSnapshot.isEmpty
            ? ""
            : "\n\nAttachments: " + attachmentsSnapshot.map(\.fileName).joined(separator: ", ")
        let optimisticMessage = ThreadMessageItem(
            id: optimisticID,
            role: .user,
            authorLabel: "You",
            body: trimmed + attachmentSuffix,
            timestampLabel: "Sending…",
            isStreaming: false,
            localTime: .sending
        )
        pendingOptimisticMessages.append(optimisticMessage)
        upsertMessage(optimisticMessage, countAsUnread: false)

        do {
            let result = try await client.dispatchMessage(
                threadID: threadID,
                text: trimmed,
                attachments: attachmentsSnapshot,
                configuration: composerConfig,
                dispatchMode: dispatchMode
            )
            let appended = result.message
            runState = result.runState
            // Bump ONLY silentRefreshGeneration (never explicitLoadGeneration, so concurrent load() finishes cleanly).
            silentRefreshGeneration &+= 1
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            recordRecentlyConfirmed(appended)
            replaceOptimisticMessage(optimisticID: optimisticID, with: appended)
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
        } catch GoatCoreError.environmentOffline {
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            removeMessage(id: optimisticID)
            do {
                let queued = try await client.queueOutboxMessage(
                    threadID: threadID,
                    text: trimmed,
                    attachments: attachmentsSnapshot
                )
                locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: queued, queuedAfter: snapshotRequestCounter))
                outboxEntries.append(queued)
                sendErrorMessage = "Host offline. Queued in outbox for retry."
            } catch {
                restoreFailedDraft(rawDraft: rawDraft, attachments: attachmentsSnapshot, error: error)
            }
        } catch {
            pendingOptimisticMessages.removeAll { $0.id == optimisticID }
            removeMessage(id: optimisticID)
            restoreFailedDraft(rawDraft: rawDraft, attachments: attachmentsSnapshot, error: error)
        }
    }

    public func queueCurrentDraftToOutbox() async {
        guard !isSending, !isStagingAttachments else { return }
        guard case .loaded(let loadedDetail) = loadState else {
            sendErrorMessage = "Cannot queue while thread is not loaded."
            return
        }
        if let scopedMachineID = machineID, loadedDetail.summary.machineID != scopedMachineID {
            sendErrorMessage = "Thread belongs to a different host."
            return
        }
        let rawDraft = draftText
        let trimmed = rawDraft.trimmingCharacters(in: .whitespacesAndNewlines)
        let attachmentsSnapshot = stagedAttachments
        guard !trimmed.isEmpty || !attachmentsSnapshot.isEmpty else { return }
        await enqueueSnapshotToOutbox(rawDraft: rawDraft, trimmed: trimmed, attachments: attachmentsSnapshot)
    }

    func enqueueSnapshotToOutbox(
        rawDraft: String,
        trimmed: String,
        attachments: [ComposerAttachmentItem]
    ) async {
        isSending = true
        sendErrorMessage = nil
        pinDraftAttachments(attachments)
        defer { unpinDraftAttachments(attachments) }
        // Clear draft & attachments BEFORE suspending so newer edits typed mid-flight are never wiped.
        draftText = ""
        stagedAttachments = []
        defer { isSending = false }

        do {
            let entry = try await client.queueOutboxMessage(
                threadID: threadID,
                text: trimmed,
                attachments: attachments
            )
            // The outbox entry keeps the files pinned from here (outboxEntries didSet).
            locallyQueuedOutboxEntries.append(LocallyQueuedOutboxEntry(entry: entry, queuedAfter: snapshotRequestCounter))
            outboxEntries.append(entry)
        } catch {
            restoreFailedDraft(rawDraft: rawDraft, attachments: attachments, error: error)
        }
    }

    public func retryOutboxEntry(id: String) async {
        guard !inFlightOutboxIDs.contains(id) else { return }
        inFlightOutboxIDs.insert(id)
        sendErrorMessage = nil
        defer { inFlightOutboxIDs.remove(id) }

        let attachmentsSnapshot = outboxEntries.first(where: { $0.id == id })?.attachments ?? []

        do {
            let sent = try await client.retryOutboxMessage(entryID: id)
            silentRefreshGeneration &+= 1
            recordRecentlyConfirmed(sent)
            locallyQueuedOutboxEntries.removeAll { $0.entry.id == id }
            outboxEntries.removeAll { $0.id == id }
            upsertMessage(sent, countAsUnread: false)
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func cancelOutboxEntry(id: String) async {
        guard !inFlightOutboxIDs.contains(id) else { return }
        inFlightOutboxIDs.insert(id)
        sendErrorMessage = nil
        defer { inFlightOutboxIDs.remove(id) }

        let attachmentsSnapshot = outboxEntries.first(where: { $0.id == id })?.attachments ?? []

        do {
            try await client.cancelOutboxMessage(entryID: id)
            locallyQueuedOutboxEntries.removeAll { $0.entry.id == id }
            outboxEntries.removeAll { $0.id == id }
            deleteOwnedStagedFiles(for: attachmentsSnapshot)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    public func stopActiveRun() async {
        guard !isStoppingRun else { return }
        isStoppingRun = true
        explicitLoadGeneration &+= 1
        silentRefreshGeneration &+= 1
        let gen = explicitLoadGeneration
        defer { isStoppingRun = false }
        let requested = beginSnapshotRequest()
        do {
            let detail = try await client.stopThreadRun(threadID: threadID)
            guard gen == explicitLoadGeneration else { return }
            applyLoadedDetail(detail, requestedAt: requested)
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    /// Applies on tap (U3-33): the choice shows at once, writes reach the host one at a time in tap order, and only
    /// the newest write's answer (or its failure) changes the shown configuration.
    public func updateComposerConfiguration(_ next: ComposerConfiguration) async {
        configWriteGeneration &+= 1
        let generation = configWriteGeneration
        composerConfig = next
        let previous = configWriteChain
        let write = Task { @MainActor [client, threadID] in
            await previous?.value
            do {
                let saved = try await client.updateComposerConfiguration(threadID: threadID, configuration: next)
                self.confirmedComposerConfig = saved
                if generation == self.configWriteGeneration { self.composerConfig = saved }
            } catch {
                if generation == self.configWriteGeneration { self.composerConfig = self.confirmedComposerConfig }
                self.sendErrorMessage = error.localizedDescription
            }
        }
        configWriteChain = write
        await write.value
    }
}
