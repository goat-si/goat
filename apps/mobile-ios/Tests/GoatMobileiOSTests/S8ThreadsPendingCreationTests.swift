import XCTest
@testable import GoatMobileiOSCore

/// P14C-10: RN pending-creation states and actions on the Threads tab
/// (`pending-new-tasks-model.ts:95-138`, `thread-list-v2-items.tsx:154-217, 275-287`,
/// `usePendingTaskListActions.ts:21-103`).
@MainActor
final class S8ThreadsPendingCreationTests: XCTestCase {
    private let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("s8-pending-creation-\(UUID().uuidString)")

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: directory)
    }

    private var fileURL: URL { directory.appendingPathComponent("drafts.json") }

    private func makeStore() -> NewTaskDraftStore {
        NewTaskDraftStore(fileURL: fileURL, scheduler: { _, work in work() })
    }

    private func makeRecord(
        id: String,
        environmentId: String = "mac-studio",
        projectId: String = "proj-goat",
        text: String = "Ship the feature",
        updatedAt: Date = Date(timeIntervalSince1970: 1_700_000_000),
        pendingSubmission: NewTaskPendingSubmission? = nil
    ) -> NewTaskDraftRecord {
        NewTaskDraftRecord(
            draftId: id,
            text: text,
            attachments: [],
            environmentId: environmentId,
            projectId: projectId,
            workspace: .init(),
            configuration: nil,
            revision: 1,
            pendingSubmission: pendingSubmission,
            updatedAt: updatedAt
        )
    }

    /// P14C-10(a): a creation that is sending now is hidden from the Unsent rows (RN `isQueuedCreationSending`).
    func testSendingNowCreationIsHidden() {
        let pending = NewTaskPendingSubmission(
            threadId: "thr-1", commandId: "cmd-1", messageId: "msg-1",
            createdAt: Date(timeIntervalSince1970: 100), revision: 1
        )
        let inFlight = makeRecord(id: "d-inflight", text: "In flight now", pendingSubmission: pending)
        let onlineCommitted = makeRecord(id: "d-online", text: "Sending on online host", pendingSubmission: pending)
        let sendingOutbox = makeRecord(id: "d-sending-outbox", text: "Outbox sending", pendingSubmission: pending)
        let plainDraft = makeRecord(id: "d-draft", text: "Plain draft")

        let ref = GoatThreadRef(environmentId: "mac-studio", threadId: "thr-1")
        let states: [String: NewTaskPendingSubmissionState] = [
            "d-inflight": .sendingNow,
            "d-online": .outboxCommitted(
                threadRef: ref,
                outboxEntryID: NewTaskPendingDrafts.outboxEntryID(forMessageId: "msg-1"),
                environmentConnected: true,
                canOperate: true,
                outboxStatus: nil,
                waitReason: nil
            ),
            "d-sending-outbox": .outboxCommitted(
                threadRef: ref,
                outboxEntryID: NewTaskPendingDrafts.outboxEntryID(forMessageId: "msg-1"),
                environmentConnected: false,
                canOperate: false,
                outboxStatus: .sending,
                waitReason: nil
            ),
        ]

        let rows = NewTaskPendingDrafts.rows(
            from: [inFlight, onlineCommitted, sendingOutbox, plainDraft],
            submissionStates: states
        )
        XCTAssertEqual(rows.map(\.draftId), ["d-draft"], "creations sending now must be hidden")
    }

    /// P14C-10(b): a queued creation waiting for its machine shows "Sends on reconnect" with a Delete action
    /// that calls `cancelOutboxMessage` and removes the entry.
    func testQueuedCreationShowsSendsOnReconnectAndDeleteCancelsOutbox() async throws {
        let store = makeStore()
        store.update("d-queued") {
            $0.environmentId = "cc-linux-01"
            $0.projectId = "proj-goat"
            $0.text = "Queue offline task"
        }
        let pending = try store.beginSubmission(
            "d-queued", threadId: "thr-q1", commandId: "cmd-q1", messageId: "msg-q1",
            createdAt: Date(timeIntervalSince1970: 200)
        )
        let spyClient = PendingOutboxSpyClient(
            enqueuedRef: GoatThreadRef(environmentId: "cc-linux-01", threadId: pending.threadId)
        )
        var discardedIDs: [String] = []
        var openedRoutes: [GoatRoute] = []
        let list = NewTaskPendingDraftList(
            store: store,
            client: spyClient,
            projectTitle: { _, _ in "goat" },
            environmentGate: { _ in (connected: false, canOperate: false) },
            open: { openedRoutes.append($0) }
        )
        list.onDiscarded = { discardedIDs.append($0) }

        await list.refreshSubmissionStates()

        let row = try XCTUnwrap(list.drafts.first)
        XCTAssertEqual(row.statusLabel, "Sends on reconnect")
        XCTAssertTrue(row.canDelete)
        XCTAssertFalse(row.canDiscard)
        XCTAssertEqual(row.destructiveActionLabel, "Delete")
        XCTAssertEqual(row.destructiveAlertTitle, "Delete pending task?")
        XCTAssertEqual(
            row.destructiveAlertMessage,
            "“Queue offline task” has not been sent yet and will be removed from the outbox."
        )
        XCTAssertEqual(
            ThreadPendingDraftRow.accessibilityLabel(draft: row, projectTitle: "goat", machineLabel: "cc-linux-01"),
            "Queue offline task, sends on reconnect, goat, cc-linux-01"
        )

        list.open(row)
        XCTAssertEqual(openedRoutes.last, .thread(.existing(GoatThreadRef(environmentId: "cc-linux-01", threadId: "thr-q1"))))

        let error = await list.deletePendingTask(row)
        XCTAssertNil(error)
        XCTAssertEqual(spyClient.cancelledEntryIDs, [NewTaskPendingDrafts.outboxEntryID(forMessageId: "msg-q1")])
        XCTAssertTrue(list.drafts.isEmpty)
        XCTAssertNil(store.record("d-queued"))
        XCTAssertEqual(discardedIDs, ["d-queued"])
    }

    /// P14C-10(c): an upload-failed creation shows "Upload failed" with Retry calling the real retry path.
    func testUploadFailedShowsUploadFailedAndRetryCallsRealPath() async throws {
        let store = makeStore()
        store.update("d-outbox-fail") {
            $0.environmentId = "cc-linux-01"
            $0.projectId = "proj-goat"
            $0.text = "Task with big image"
        }
        let pending = try store.beginSubmission(
            "d-outbox-fail", threadId: "thr-u1", commandId: "cmd-u1", messageId: "msg-u1",
            createdAt: Date(timeIntervalSince1970: 300)
        )
        let entryID = NewTaskPendingDrafts.outboxEntryID(forMessageId: pending.messageId)
        let ref = GoatThreadRef(environmentId: "cc-linux-01", threadId: pending.threadId)
        let spyClient = PendingOutboxSpyClient(enqueuedRef: ref)
        let list = NewTaskPendingDraftList(
            store: store,
            client: spyClient,
            projectTitle: { _, _ in "goat" },
            environmentGate: { _ in (connected: false, canOperate: false) },
            open: { _ in }
        )
        list.setSubmissionState(
            .outboxCommitted(
                threadRef: ref,
                outboxEntryID: entryID,
                environmentConnected: true,
                canOperate: true,
                outboxStatus: .failed("Attachment upload failed"),
                waitReason: .uploadRetryExhausted
            ),
            forDraftId: "d-outbox-fail"
        )

        let row = try XCTUnwrap(list.drafts.first)
        XCTAssertEqual(row.statusLabel, "Upload failed")
        XCTAssertTrue(row.canRetryUpload)
        XCTAssertTrue(row.canDelete)
        XCTAssertEqual(row.destructiveActionLabel, "Delete")

        let retryError = await list.retryUpload(row)
        XCTAssertNil(retryError)
        XCTAssertEqual(spyClient.retriedEntryIDs, [entryID])
    }

    /// Fleet draft upload failure also surfaces "Upload failed" and invokes the real draft attachment retry path.
    func testDraftUploadFailureCallsDraftRetryHandler() async throws {
        let store = makeStore()
        store.update("d-fleet-fail") {
            $0.environmentId = "fleet-node-1"
            $0.projectId = "proj-goat"
            $0.text = "Fleet upload failed"
        }
        var retriedDrafts: [String] = []
        let list = NewTaskPendingDraftList(
            store: store,
            projectTitle: { _, _ in "goat" },
            draftLiveState: { id in id == "d-fleet-fail" ? .uploadFailed("HTTP 500") : .idle },
            retryDraftUpload: { id in
                retriedDrafts.append(id)
                return true
            },
            open: { _ in }
        )
        await list.refreshSubmissionStates()

        let row = try XCTUnwrap(list.drafts.first)
        XCTAssertEqual(row.statusLabel, "Upload failed")
        XCTAssertTrue(row.canRetryUpload)
        XCTAssertTrue(row.canDiscard)

        let retryError = await list.retryUpload(row)
        XCTAssertNil(retryError)
        XCTAssertEqual(retriedDrafts, ["d-fleet-fail"])
    }

    /// RN sorts drafts before pending creations, newest first within each group (`pending-new-tasks-model.ts:157-162`),
    /// and keeps "Not sent" only for unresolved native submissions that never reached the outbox.
    func testSortsDraftsBeforePendingCreationsAndKeepsNotSentOnlyForUnresolved() {
        let olderDraft = makeRecord(id: "d-draft", text: "Draft row", updatedAt: Date(timeIntervalSince1970: 100))
        let newerQueued = makeRecord(
            id: "d-queued",
            text: "Queued row",
            updatedAt: Date(timeIntervalSince1970: 300),
            pendingSubmission: NewTaskPendingSubmission(
                threadId: "t-q", commandId: "c-q", messageId: "m-q",
                createdAt: Date(timeIntervalSince1970: 300), revision: 1
            )
        )
        let unresolved = makeRecord(
            id: "d-unresolved",
            text: "Unresolved row",
            updatedAt: Date(timeIntervalSince1970: 200),
            pendingSubmission: NewTaskPendingSubmission(
                threadId: "t-u", commandId: "c-u", messageId: "m-u",
                createdAt: Date(timeIntervalSince1970: 200), revision: 1
            )
        )
        let rows = NewTaskPendingDrafts.rows(
            from: [newerQueued, unresolved, olderDraft],
            submissionStates: [
                "d-queued": .outboxCommitted(
                    threadRef: GoatThreadRef(environmentId: "mac-studio", threadId: "t-q"),
                    outboxEntryID: "new-thread-m-q",
                    environmentConnected: false,
                    canOperate: false
                ),
                "d-unresolved": .unresolved,
            ]
        )
        XCTAssertEqual(rows.map(\.draftId), ["d-draft", "d-queued", "d-unresolved"])
        XCTAssertEqual(rows.map(\.statusLabel), ["Draft", "Sends on reconnect", "Not sent"])
        XCTAssertEqual(rows.map(\.canRemove), [true, true, false])
    }
}

private final class PendingOutboxSpyClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let backing = PreviewGoatCoreClient()
    private let lock = NSLock()
    let enqueuedRef: GoatThreadRef?
    private var _cancelled: [String] = []
    private var _retried: [String] = []

    var cancelledEntryIDs: [String] { lock.withLock { _cancelled } }
    var retriedEntryIDs: [String] { lock.withLock { _retried } }

    init(enqueuedRef: GoatThreadRef?) {
        self.enqueuedRef = enqueuedRef
    }

    func newThreadEnqueueStatus(messageId: String) async throws -> GoatThreadRef? { enqueuedRef }

    func cancelOutboxMessage(entryID: String) async throws {
        lock.withLock { _cancelled.append(entryID) }
    }

    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem {
        lock.withLock { _retried.append(entryID) }
        return ThreadMessageItem(
            id: entryID, role: .user, authorLabel: "You", body: "", timestampLabel: "",
            isStreaming: false, createdAt: Date(), updatedAt: Date()
        )
    }

    // Forward remaining protocol requirements to PreviewGoatCoreClient.
    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await backing.loadWorkspaceSnapshot() }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await backing.selectMachine(id: id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await backing.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await backing.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await backing.pairMachine(input: input) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try await backing.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await backing.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await backing.setThreadPinned(threadID: threadID, isPinned: isPinned) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await backing.setThreadArchived(threadID: threadID, isArchived: isArchived) }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try await backing.resolveDecision(decisionID: decisionID, action: action) }
    func answerDecision(decisionID: String, answer: String) async throws { try await backing.answerDecision(decisionID: decisionID, answer: answer) }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try await backing.loadThreadDetail(threadID: threadID, machineID: machineID) }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await backing.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await backing.stopThreadRun(threadID: threadID) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await backing.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await backing.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await backing.loadLibrarySettings(identity: identity) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await backing.updateNotificationPrivacy(mode) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await backing.updateAppearancePreference(preference) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await backing.clearVolatileCache() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await backing.loadDiffSnapshot(threadID: threadID, scope: scope) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await backing.loadDiffFile(threadID: threadID, scope: scope, path: path) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await backing.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await backing.loadDiffReviewComments(threadID: threadID, path: path) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await backing.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await backing.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await backing.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await backing.searchFiles(threadID: threadID, query: query, limit: limit) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await backing.invalidateFilePath(threadID: threadID, path: path) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await backing.loadTerminalSnapshot(threadID: threadID) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await backing.selectTerminalSession(sessionID: sessionID) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await backing.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await backing.sendTerminalInput(sessionID: sessionID, input: input) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await backing.clearTerminalScrollback(sessionID: sessionID) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await backing.reconnectTerminalSession(sessionID: sessionID) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await backing.closeTerminalSession(sessionID: sessionID) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await backing.loadPullRequests(filter: filter) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await backing.loadPullRequestDetail(prID: prID) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await backing.setPullRequestWatched(prID: prID, watched: watched) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await backing.performPullRequestAction(prID: prID, action: action) }
}
