import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore

final class Build11NavAndSpinnersFixesTests: XCTestCase {
    private final class LockedBox<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var _value: T
        init(_ value: T) { _value = value }
        var value: T {
            get { lock.withLock { _value } }
            set { lock.withLock { _value = newValue } }
        }
        @discardableResult
        func mutate<R>(_ body: (inout T) -> R) -> R {
            lock.withLock { body(&_value) }
        }
    }

    // MARK: - P0-2: WorkspaceViewModel off-MainActor load + generation guard

    @MainActor
    func testP0_2WorkspaceRefreshLoadsOffMainActorWithGenerationGuard() async throws {
        let base = PreviewGoatCoreClient()
        let firstSnap = try await base.loadWorkspaceSnapshot()
        let newerMachine = MachineSummary(
            id: "env-newer",
            name: "Newer Host",
            transportLabel: "Pen Relay",
            status: .online,
            activeThreadCount: 1
        )
        let secondSnap = WorkspaceSnapshot(
            accountInitials: firstSnap.accountInitials,
            activeMachine: newerMachine,
            machines: [newerMachine],
            bots: firstSnap.bots,
            threads: firstSnap.threads,
            inboxItems: firstSnap.inboxItems,
            librarySections: firstSnap.librarySections
        )

        let callIndex = LockedBox(0)
        let observedOnMainThread = LockedBox<[Bool]>([])
        let firstEntered = LockedBox(false)
        let firstGate = LockedBox<CheckedContinuation<Void, Never>?>(nil)

        let client = SnapshotHookGoatCoreClient(
            underlying: base,
            onLoadWorkspace: {
                observedOnMainThread.mutate { $0.append(Thread.isMainThread) }
                let idx = callIndex.mutate { val -> Int in
                    val += 1
                    return val
                }
                if idx == 1 {
                    await withCheckedContinuation { cont in
                        firstGate.value = cont
                        firstEntered.value = true
                    }
                    return firstSnap
                }
                return secondSnap
            },
            onSelectMachine: { _ in
                observedOnMainThread.mutate { $0.append(Thread.isMainThread) }
                return secondSnap
            }
        )

        let vm = WorkspaceViewModel(client: client, hotShellStore: NativeHotShellSnapshotStore.inMemory())

        // Start refresh #1 (will stall off-MainActor at firstGate)
        let refresh1 = Task { @MainActor in
            await vm.refresh()
        }
        for _ in 0..<200 where !firstEntered.value {
            await Task.yield()
        }
        XCTAssertTrue(firstEntered.value, "First refresh must reach loadWorkspaceSnapshot")

        // Start refresh #2 while refresh #1 is still in flight; #2 finishes first
        await vm.refresh()
        XCTAssertEqual(vm.activeMachine?.id, "env-newer")

        // Release stale refresh #1 — generation guard MUST discard it
        firstGate.value?.resume()
        await refresh1.value

        XCTAssertEqual(vm.activeMachine?.id, "env-newer", "Stale refresh must never overwrite newer generation")
        XCTAssertEqual(observedOnMainThread.value, [false, false], "loadWorkspaceSnapshot must execute off MainActor")

        await vm.selectMachine(id: "env-newer")
        XCTAssertEqual(observedOnMainThread.value, [false, false, false], "selectMachine must execute off MainActor")
    }

    // MARK: - Additional Behavioral Regression Proofs

    @MainActor
    func testP0_3TerminalResilientLoopReconnectsOnlyWhenTargetHostComesOnline() async {
        let center = NotificationCenter()
        let isOnline = LockedBox(false)
        let subscribeCalls = LockedBox<[Bool]>([])
        var disconnects = 0
        var reconnects = 0
        var receivedPayloads: [String] = []

        let loopTask = Task {
            await TerminalOutputSubscription.runResilientLoop(
                subscribe: { resume in
                    subscribeCalls.mutate { $0.append(resume) }
                    if !isOnline.value {
                        throw GoatCoreError.environmentOffline(environmentID: "env-1")
                    }
                    return AsyncThrowingStream { continuation in
                        continuation.yield(.output(data: Data("reconnected-ok".utf8), reset: false))
                        continuation.finish()
                    }
                },
                isEnvironmentOnline: { isOnline.value },
                notificationCenter: center,
                maxBackoffMs: 50,
                receive: { data, _ in
                    receivedPayloads.append(String(decoding: data, as: UTF8.self))
                },
                onLifecycleEvent: { event in
                    if event == .transportDisconnected { disconnects += 1 }
                    if event == .transportReconnected { reconnects += 1 }
                },
                fail: { msg in XCTFail("Unexpected failure: \(msg)") }
            )
        }

        for _ in 0..<200 where disconnects == 0 {
            await Task.yield()
        }
        XCTAssertEqual(subscribeCalls.value, [false])
        XCTAssertEqual(disconnects, 1)

        // Burst of 20 unrelated notifications while target host is still offline: 0 extra subscribe attempts.
        for _ in 0..<20 {
            center.post(name: .goatLiveWorkspaceDidChange, object: nil)
            await Task.yield()
        }
        XCTAssertEqual(subscribeCalls.value, [false], "Offline host must ignore unrelated workspace notifications")

        // Now THIS terminal's host transitions online and posts workspace notification.
        isOnline.value = true
        center.post(name: .goatLiveWorkspaceDidChange, object: nil)
        await loopTask.value

        XCTAssertEqual(subscribeCalls.value, [false, true], "Must resume once target host transitions online")
        XCTAssertEqual(reconnects, 1)
        XCTAssertEqual(receivedPayloads, ["reconnected-ok"])
    }

    @MainActor
    func testP0_3ImmediateStreamDropDoesNotEmitFalseReconnectBeforeFirstEvent() async {
        let center = NotificationCenter()
        let attemptCount = LockedBox(0)
        var reconnects = 0
        var disconnects = 0

        await TerminalOutputSubscription.runResilientLoop(
            subscribe: { _ in
                let idx = attemptCount.mutate { v -> Int in v += 1; return v }
                return AsyncThrowingStream { cont in
                    if idx < 3 {
                        cont.finish(throwing: LiveTerminalStreamDisconnectError.transportDisconnected)
                    } else {
                        cont.yield(.output(data: Data("ok".utf8), reset: false))
                        cont.finish()
                    }
                }
            },
            isEnvironmentOnline: { true },
            notificationCenter: center,
            maxBackoffMs: 1,
            receive: { _, _ in },
            onLifecycleEvent: { event in
                if event == .transportDisconnected { disconnects += 1 }
                if event == .transportReconnected { reconnects += 1 }
            },
            fail: { msg in XCTFail("Unexpected failure: \(msg)") }
        )

        XCTAssertEqual(attemptCount.value, 3)
        XCTAssertEqual(disconnects, 1)
        XCTAssertEqual(reconnects, 1, "Must only emit .transportReconnected once the first valid stream event arrives")
    }
}

// MARK: - Focused Test Doubles

private final class SnapshotHookGoatCoreClient: GoatCoreClientProtocol, @unchecked Sendable {
    private let underlying: PreviewGoatCoreClient
    private let onLoadWorkspace: @Sendable () async throws -> WorkspaceSnapshot
    private let onSelectMachine: @Sendable (String) async throws -> WorkspaceSnapshot

    init(
        underlying: PreviewGoatCoreClient,
        onLoadWorkspace: @escaping @Sendable () async throws -> WorkspaceSnapshot,
        onSelectMachine: @escaping @Sendable (String) async throws -> WorkspaceSnapshot
    ) {
        self.underlying = underlying
        self.onLoadWorkspace = onLoadWorkspace
        self.onSelectMachine = onSelectMachine
    }

    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await onLoadWorkspace() }
    func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await onSelectMachine(id) }
    func reconnectMachine(id: String) async throws -> MachineSummary { try await underlying.reconnectMachine(id: id) }
    func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await underlying.removeMachine(id: id) }
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await underlying.pairMachine(input: input) }
    func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try await underlying.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID) }
    func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await underlying.searchThreads(query: query) }
    func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await underlying.setThreadPinned(threadID: threadID, isPinned: isPinned) }
    func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await underlying.setThreadArchived(threadID: threadID, isArchived: isArchived) }
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try await underlying.resolveDecision(decisionID: decisionID, action: action) }
    func answerDecision(decisionID: String, answer: String) async throws { try await underlying.answerDecision(decisionID: decisionID, answer: answer) }
    func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws { try await underlying.answerDecision(decisionID: decisionID, answers: answers) }
    func dismissDecisionQuestion(decisionID: String) async throws { try await underlying.dismissDecisionQuestion(decisionID: decisionID) }
    func loadKeptItemOutput(threadID: String, itemID: String) async throws -> String { try await underlying.loadKeptItemOutput(threadID: threadID, itemID: itemID) }
    func loadWorkspaceMedia(threadID: String, path: String) async throws -> URL { try await underlying.loadWorkspaceMedia(threadID: threadID, path: path) }
    var canLoadWorkspaceMedia: Bool { underlying.canLoadWorkspaceMedia }
    var canLoadMemory: Bool { underlying.canLoadMemory }
    var canLoadProviderAccounts: Bool { underlying.canLoadProviderAccounts }
    func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> { underlying.subscribeThreadAgents(environmentID: environmentID, threadID: threadID) }
    func subscribeThreadBackgroundWork(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadBackgroundWork, any Error> { underlying.subscribeThreadBackgroundWork(environmentID: environmentID, threadID: threadID) }
    func interruptThreadTurn(environmentID: String, threadID: String) async throws { try await underlying.interruptThreadTurn(environmentID: environmentID, threadID: threadID) }
    func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws { try await underlying.stopThreadAgent(environmentID: environmentID, target: target) }
    func canStopThreadAgents(environmentID: String) async throws -> Bool { try await underlying.canStopThreadAgents(environmentID: environmentID) }
    func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try await underlying.loadThreadDetail(threadID: threadID, machineID: machineID) }
    func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await underlying.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
    func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await underlying.stopThreadRun(threadID: threadID) }
    func dispatchMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?, dispatchMode: ComposerDispatchMode) async throws -> ComposerDispatchResult { try await underlying.dispatchMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration, dispatchMode: dispatchMode) }
    func resumeThread(threadID: String) async throws -> ThreadDetailSnapshot { try await underlying.resumeThread(threadID: threadID) }
    func startSideChat(threadID: String, prompt: String) async throws -> ThreadSummary { try await underlying.startSideChat(threadID: threadID, prompt: prompt) }
    func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await underlying.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
    func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await underlying.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
    func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await underlying.retryOutboxMessage(entryID: entryID) }
    func cancelOutboxMessage(entryID: String) async throws { try await underlying.cancelOutboxMessage(entryID: entryID) }
    func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await underlying.loadLibrarySettings(identity: identity) }
    func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await underlying.updateNotificationPrivacy(mode) }
    func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await underlying.updateAppearancePreference(preference) }
    func clearVolatileCache() async throws -> StorageCacheBreakdown { try await underlying.clearVolatileCache() }
    func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await underlying.loadDiffSnapshot(threadID: threadID, scope: scope) }
    func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await underlying.loadDiffFile(threadID: threadID, scope: scope, path: path) }
    func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await underlying.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
    func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await underlying.loadDiffReviewComments(threadID: threadID, path: path) }
    func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await underlying.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
    func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await underlying.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
    func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await underlying.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
    func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await underlying.searchFiles(threadID: threadID, query: query, limit: limit) }
    func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await underlying.invalidateFilePath(threadID: threadID, path: path) }
    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await underlying.loadTerminalSnapshot(threadID: threadID) }
    func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await underlying.selectTerminalSession(sessionID: sessionID) }
    func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await underlying.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
    func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await underlying.sendTerminalInput(sessionID: sessionID, input: input) }
    func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await underlying.clearTerminalScrollback(sessionID: sessionID) }
    func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await underlying.reconnectTerminalSession(sessionID: sessionID) }
    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await underlying.closeTerminalSession(sessionID: sessionID) }
    func subscribeTerminalOutput(sessionID: String) async throws -> AsyncThrowingStream<Data, any Error> { try await underlying.subscribeTerminalOutput(sessionID: sessionID) }
    func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot { try await underlying.openTerminal(threadID: threadID, terminalID: terminalID) }
    func resizeTerminal(sessionID: String, cols: Int, rows: Int) async throws -> TerminalSessionItem { try await underlying.resizeTerminal(sessionID: sessionID, cols: cols, rows: rows) }
    func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await underlying.loadPullRequests(filter: filter) }
    func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await underlying.loadPullRequestDetail(prID: prID) }
    func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await underlying.setPullRequestWatched(prID: prID, watched: watched) }
    func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await underlying.performPullRequestAction(prID: prID, action: action) }
}
