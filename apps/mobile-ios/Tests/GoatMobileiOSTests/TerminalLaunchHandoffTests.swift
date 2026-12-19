import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Regression tests for the staged `PendingTerminalLaunch` handoff into `TerminalViewModel`
/// (retry preservation, `.starting -> .running` deferred commit, and strict `terminalID` scoping).
@MainActor
final class TerminalLaunchHandoffTests: XCTestCase {
    override func setUp() async throws {
        try await super.setUp()
        PendingTerminalLaunchStore.shared.reset()
    }

    override func tearDown() async throws {
        PendingTerminalLaunchStore.shared.reset()
        try await super.tearDown()
    }

    private final class HandoffClient: GoatCoreClientProtocol, @unchecked Sendable {
        @MainActor var openWithOptionsCalls: [(env: String, thread: String?, terminal: String, cwd: String?, initialInput: String?)] = []
        @MainActor var plainOpenCalls: [String] = []
        var openWithOptionsHandler: @MainActor (String, String?, String, String?, String?) async throws -> TerminalSnapshot
        var reconnectHandler: (@MainActor (String) async throws -> TerminalSessionItem)?
        var plainOpenHandler: (@MainActor (String?, String) async throws -> TerminalSnapshot)?
        var closeHandler: (@MainActor (String) async throws -> TerminalSnapshot)?

        init(
            openWithOptionsHandler: @escaping @MainActor (String, String?, String, String?, String?) async throws -> TerminalSnapshot
        ) {
            self.openWithOptionsHandler = openWithOptionsHandler
        }

        func terminalAccess(environmentID: String) async throws -> TerminalAccess {
            TerminalAccess(canRead: true, canOperate: true, isMac: true)
        }

        func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
            TerminalSnapshot(revision: 1, activeSessionID: nil, sessions: [])
        }

        func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot {
            await MainActor.run { plainOpenCalls.append(terminalID) }
            if let handler = plainOpenHandler {
                return try await handler(threadID, terminalID)
            }
            let s = TerminalSessionItem(
                sessionID: terminalID,
                environmentID: "env-1",
                threadID: threadID ?? "",
                cwd: "/other",
                status: .running,
                metadata: TerminalMetadata(title: terminalID, scrollbackLines: 0)
            )
            return TerminalSnapshot(revision: 2, activeSessionID: terminalID, sessions: [s])
        }

        func openTerminal(
            environmentID: String,
            threadID: String?,
            terminalID: String,
            cwd: String?,
            initialInput: String?
        ) async throws -> TerminalSnapshot {
            await MainActor.run {
                openWithOptionsCalls.append((environmentID, threadID, terminalID, cwd, initialInput))
            }
            return try await openWithOptionsHandler(environmentID, threadID, terminalID, cwd, initialInput)
        }

        func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem {
            if let handler = reconnectHandler {
                return try await handler(sessionID)
            }
            return TerminalSessionItem(
                sessionID: sessionID,
                environmentID: "env-1",
                threadID: "thread-1",
                cwd: "/work/app",
                status: .running,
                metadata: TerminalMetadata(title: sessionID, scrollbackLines: 0)
            )
        }

        func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
            if let handler = closeHandler {
                return try await handler(sessionID)
            }
            return TerminalSnapshot(revision: 3, activeSessionID: nil, sessions: [])
        }

        private func unused(_ op: String) -> GoatCoreError { .coreBindingNotAttached(operation: op) }
        func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { throw unused("loadWorkspaceSnapshot") }
        func selectMachine(id: String) async throws -> WorkspaceSnapshot { throw unused("selectMachine") }
        func reconnectMachine(id: String) async throws -> MachineSummary { throw unused("reconnectMachine") }
        func removeMachine(id: String) async throws -> WorkspaceSnapshot { throw unused("removeMachine") }
        func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { throw unused("pairMachine") }
        func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { throw unused("launchBotPrompt") }
        func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { throw unused("searchThreads") }
        func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { throw unused("setThreadPinned") }
        func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { throw unused("setThreadArchived") }
        func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { throw unused("resolveDecision") }
        func answerDecision(decisionID: String, answer: String) async throws { throw unused("answerDecision") }
        func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { throw unused("loadThreadDetail") }
        func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { throw unused("sendMessage") }
        func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { throw unused("stopThreadRun") }
        func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { throw unused("updateComposerConfiguration") }
        func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { throw unused("queueOutboxMessage") }
        func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { throw unused("retryOutboxMessage") }
        func cancelOutboxMessage(entryID: String) async throws { throw unused("cancelOutboxMessage") }
        func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { throw unused("loadLibrarySettings") }
        func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { throw unused("updateNotificationPrivacy") }
        func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { throw unused("updateAppearancePreference") }
        func clearVolatileCache() async throws -> StorageCacheBreakdown { throw unused("clearVolatileCache") }
        func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { throw unused("loadDiffSnapshot") }
        func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { throw unused("loadDiffFile") }
        func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { throw unused("toggleDiffFileReviewed") }
        func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { throw unused("loadDiffReviewComments") }
        func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { throw unused("loadFilesSnapshot") }
        func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { throw unused("setDirectoryExpanded") }
        func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { throw unused("loadFilePreview") }
        func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { throw unused("searchFiles") }
        func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { throw unused("invalidateFilePath") }
        func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unused("selectTerminalSession") }
        func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { throw unused("createTerminalSession") }
        func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { throw unused("sendTerminalInput") }
        func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { throw unused("clearTerminalScrollback") }
        func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { throw unused("loadPullRequests") }
        func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { throw unused("loadPullRequestDetail") }
        func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { throw unused("setPullRequestWatched") }
        func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { throw unused("performPullRequestAction") }
    }

    private func makeSession(id: String, status: TerminalStatus, cwd: String = "/work/app") -> TerminalSessionItem {
        TerminalSessionItem(
            sessionID: id,
            environmentID: "env-1",
            threadID: "thread-1",
            cwd: cwd,
            status: status,
            metadata: TerminalMetadata(title: id, scrollbackLines: 0)
        )
    }

    func testStagedLaunchImmediateRunningCommitsOnce() async {
        var openedCount = 0
        let client = HandoffClient { _, _, terminalID, cwd, _ in
            TerminalSnapshot(
                revision: 1,
                activeSessionID: terminalID,
                sessions: [self.makeSession(id: terminalID, status: .running, cwd: cwd ?? "/")]
            )
        }
        PendingTerminalLaunchStore.shared.stage(
            environmentId: "env-1",
            threadId: "thread-1",
            terminalId: "term-1-abc",
            launch: PendingTerminalLaunch(
                cwd: "/work/app",
                worktreePath: nil,
                initialInput: "cd ~/'code'\r",
                onOpened: { openedCount += 1 }
            )
        )

        let vm = TerminalViewModel(
            threadID: "thread-1",
            client: client,
            environmentID: "env-1",
            target: .existing(terminalId: "term-1-abc")
        )
        await vm.loadRoute()

        XCTAssertEqual(client.openWithOptionsCalls.count, 1)
        XCTAssertEqual(client.openWithOptionsCalls[0].cwd, "/work/app")
        XCTAssertEqual(client.openWithOptionsCalls[0].initialInput, "cd ~/'code'\r")
        XCTAssertEqual(openedCount, 1)
        XCTAssertNil(PendingTerminalLaunchStore.shared.take(environmentId: "env-1", threadId: "thread-1", terminalId: "term-1-abc"))
    }

    func testStagedLaunchRetryPreservesCwdInitialInputAndOnOpened() async {
        var attempt = 0
        var openedCount = 0
        let client = HandoffClient { _, _, terminalID, cwd, _ in
            attempt += 1
            if attempt == 1 {
                throw GoatCoreError.rpcFailure(message: "transient error")
            }
            return TerminalSnapshot(
                revision: 2,
                activeSessionID: terminalID,
                sessions: [self.makeSession(id: terminalID, status: .running, cwd: cwd ?? "/")]
            )
        }
        PendingTerminalLaunchStore.shared.stage(
            environmentId: "env-1",
            threadId: "thread-1",
            terminalId: "term-1-retry",
            launch: PendingTerminalLaunch(
                cwd: "/work/retry",
                worktreePath: nil,
                initialInput: "cd ~\r",
                onOpened: { openedCount += 1 }
            )
        )

        let vm = TerminalViewModel(
            threadID: "thread-1",
            client: client,
            environmentID: "env-1",
            target: .existing(terminalId: "term-1-retry")
        )
        await vm.loadRoute()
        if case .failed = vm.loadState { } else { XCTFail("Expected initial failure") }
        XCTAssertEqual(openedCount, 0)

        // Retry re-runs loadRoute() and must keep cwd, initialInput, and commit onOpened once running.
        await vm.loadRoute()
        XCTAssertEqual(client.openWithOptionsCalls.count, 2)
        XCTAssertEqual(client.plainOpenCalls.count, 0)
        XCTAssertEqual(client.openWithOptionsCalls[1].cwd, "/work/retry")
        XCTAssertEqual(client.openWithOptionsCalls[1].initialInput, "cd ~\r")
        XCTAssertEqual(openedCount, 1)

        // Subsequent retry/reload must not fire onOpened a second time.
        await vm.loadRoute()
        XCTAssertEqual(openedCount, 1)
    }

    func testStagedLaunchDeferredStartingToRunningCommitsOnce() async {
        var openedCount = 0
        let client = HandoffClient { _, _, terminalID, cwd, _ in
            TerminalSnapshot(
                revision: 1,
                activeSessionID: terminalID,
                sessions: [self.makeSession(id: terminalID, status: .starting, cwd: cwd ?? "/")]
            )
        }
        PendingTerminalLaunchStore.shared.stage(
            environmentId: "env-1",
            threadId: "thread-1",
            terminalId: "term-2-defer",
            launch: PendingTerminalLaunch(cwd: "/work/app", onOpened: { openedCount += 1 })
        )

        let vm = TerminalViewModel(
            threadID: "thread-1",
            client: client,
            environmentID: "env-1",
            target: .existing(terminalId: "term-2-defer")
        )
        await vm.loadRoute()
        XCTAssertEqual(openedCount, 0)

        await vm.reconnectActiveSession()
        XCTAssertEqual(openedCount, 1)

        // Reconnecting again must not fire onOpened a second time.
        await vm.reconnectActiveSession()
        XCTAssertEqual(openedCount, 1)
    }

    func testStagedLaunchIgnoresOtherSessionRunningAndClearsOnSwitchOrClose() async {
        var openedCount = 0
        let olderRunning = makeSession(id: "term-1", status: .running, cwd: "/old")
        let client = HandoffClient { _, _, terminalID, cwd, _ in
            // Mismatched activeSessionID falls back to olderRunning, while launched session is still .starting.
            TerminalSnapshot(
                revision: 1,
                activeSessionID: nil,
                sessions: [olderRunning, self.makeSession(id: terminalID, status: .starting, cwd: cwd ?? "/")]
            )
        }
        PendingTerminalLaunchStore.shared.stage(
            environmentId: "env-1",
            threadId: "thread-1",
            terminalId: "term-2-new",
            launch: PendingTerminalLaunch(cwd: "/work/new", onOpened: { openedCount += 1 })
        )

        let vm = TerminalViewModel(
            threadID: "thread-1",
            client: client,
            environmentID: "env-1",
            target: .existing(terminalId: "term-2-new")
        )
        await vm.loadRoute()
        XCTAssertEqual(openedCount, 0)

        // Reconnecting the older running session (activeSession fell back to term-1) must NOT commit term-2-new.
        await vm.reconnectActiveSession()
        XCTAssertEqual(openedCount, 0)

        // Switching to another session clears the pending staged launch.
        await vm.openSession("term-1")
        await vm.reconnectActiveSession()
        XCTAssertEqual(openedCount, 0)
    }
}
