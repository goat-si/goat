import Foundation
import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class NewTerminalSheetViewModelTests: XCTestCase {
    private var defaultsSuiteName: String!
    private var defaults: UserDefaults!
    private var folderMemory: TerminalLauncherFolderMemory!
    private var lastMachineStore: LastExecutionMachineStore!
    private var pendingLaunchStore: PendingTerminalLaunchStore!

    override func setUp() async throws {
        try await super.setUp()
        defaultsSuiteName = "goat.s6t.vm.tests.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: defaultsSuiteName)!
        defaults.removePersistentDomain(forName: defaultsSuiteName)
        folderMemory = TerminalLauncherFolderMemory()
        lastMachineStore = LastExecutionMachineStore(defaults: defaults)
        pendingLaunchStore = PendingTerminalLaunchStore()
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: defaultsSuiteName)
        defaults = nil
        defaultsSuiteName = nil
        folderMemory = nil
        lastMachineStore = nil
        pendingLaunchStore = nil
        try await super.tearDown()
    }

    // MARK: - Helpers

    private final class MockLauncherClient: GoatCoreClientProtocol, @unchecked Sendable {
        var snapshotHandler: @MainActor () async throws -> TerminalLauncherSnapshot
        var createHandler: @MainActor (CreateTerminalBackingThreadRequest) async throws -> String
        var openTerminalWithOptionsHandler: (@MainActor (String, String?, String, String?, String?) async throws -> TerminalSnapshot)?
        var terminalAccessValue = TerminalAccess(canRead: true, canOperate: true, isMac: true)
        @MainActor private(set) var createdRequests: [CreateTerminalBackingThreadRequest] = []
        @MainActor private(set) var openedWithOptions: [(env: String, thread: String?, terminal: String, cwd: String?, initialInput: String?)] = []

        init(
            snapshot: TerminalLauncherSnapshot,
            createResult: @escaping @MainActor (CreateTerminalBackingThreadRequest) async throws -> String = { _ in "created-thread" }
        ) {
            self.snapshotHandler = { snapshot }
            self.createHandler = createResult
        }

        func loadTerminalLauncherSnapshot() async throws -> TerminalLauncherSnapshot {
            try await snapshotHandler()
        }

        func createTerminalBackingThread(_ request: CreateTerminalBackingThreadRequest) async throws -> String {
            await MainActor.run { createdRequests.append(request) }
            return try await createHandler(request)
        }

        func terminalAccess(environmentID: String) async throws -> TerminalAccess {
            terminalAccessValue
        }

        func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
            TerminalSnapshot(revision: 1, activeSessionID: nil, sessions: [])
        }

        func openTerminal(
            environmentID: String,
            threadID: String?,
            terminalID: String,
            cwd: String?,
            initialInput: String?
        ) async throws -> TerminalSnapshot {
            await MainActor.run {
                openedWithOptions.append((environmentID, threadID, terminalID, cwd, initialInput))
            }
            if let handler = openTerminalWithOptionsHandler {
                return try await handler(environmentID, threadID, terminalID, cwd, initialInput)
            }
            let session = TerminalSessionItem(
                sessionID: terminalID,
                environmentID: environmentID,
                threadID: threadID ?? "",
                cwd: cwd ?? "/",
                status: .running,
                metadata: TerminalMetadata(title: terminalID, scrollbackLines: 0)
            )
            return TerminalSnapshot(revision: 1, activeSessionID: terminalID, sessions: [session])
        }

        // Unused protocol requirements fail closed.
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
        func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { throw unused("reconnectTerminalSession") }
        func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { throw unused("closeTerminalSession") }
        func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { throw unused("loadPullRequests") }
        func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { throw unused("loadPullRequestDetail") }
        func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { throw unused("setPullRequestWatched") }
        func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { throw unused("performPullRequestAction") }
    }

    private func makeStudio(awake: Bool = true, canOperate: Bool = true) -> TerminalLauncherMachineInfo {
        TerminalLauncherMachineInfo(id: "env-1", nodeId: "env-1", label: "Studio", transportEnvironmentId: "env-1", isAwake: awake, canOperateTerminal: canOperate)
    }

    private func makeStudioChat(id: String = "thread-1", worktree: String? = nil, root: String? = "/work/app", updatedAtMs: Int64 = 1_000) -> TerminalLauncherThreadInfo {
        TerminalLauncherThreadInfo(threadId: id, environmentId: "env-1", projectId: "p1", worktreePath: worktree, projectWorkspaceRoot: root, updatedAtMs: updatedAtMs)
    }

    private func defaultModelOptions(for envId: String = "env-1") -> [String: [TerminalLauncherModelOption]] {
        [envId: [TerminalLauncherModelOption(selection: TerminalLauncherModelSelection(instanceId: "provider", model: "model"), isDefault: true)]]
    }

    private func makeSnapshot(
        machines: [TerminalLauncherMachineInfo]? = nil,
        threads: [TerminalLauncherThreadInfo]? = nil,
        primary: String? = "env-1",
        hubNodeId: String? = nil,
        setting: String? = "last",
        settingsKnown: Bool = true,
        settingsReadFailed: Bool = false,
        fleetKnown: Bool = true,
        models: [String: [TerminalLauncherModelOption]]? = nil,
        listed: [String: [String]] = [:]
    ) -> TerminalLauncherSnapshot {
        TerminalLauncherSnapshot(
            machines: machines ?? [makeStudio()],
            threads: threads ?? [makeStudioChat()],
            executionConfig: TerminalLauncherExecutionConfig(
                primaryEnvironmentId: primary,
                localNodeId: primary,
                localName: "Studio",
                hubNodeId: hubNodeId,
                fleetKnown: fleetKnown,
                defaultExecutionMachineSetting: setting,
                settingsKnown: settingsKnown,
                settingsReadFailed: settingsReadFailed
            ),
            modelOptionsByEnvironmentId: models ?? defaultModelOptions(),
            listedTerminalIdsByThreadKey: listed
        )
    }

    private func makeVM(
        client: any GoatCoreClientProtocol,
        canOpenNewThreadDraft: Bool = false,
        uuid: String = "new-id",
        onClose: @escaping @MainActor () -> Void = {},
        onOpenTerminal: @escaping @MainActor (GoatThreadRef, GoatTerminalTarget) -> Void = { _, _ in },
        onOpenNewThreadDraft: (@MainActor (GoatThreadDraft) -> Void)? = nil
    ) -> NewTerminalSheetViewModel {
        NewTerminalSheetViewModel(
            client: client,
            folderMemory: folderMemory,
            lastMachineStore: lastMachineStore,
            pendingLaunchStore: pendingLaunchStore,
            canOpenNewThreadDraft: canOpenNewThreadDraft,
            makeUUID: { uuid },
            onClose: onClose,
            onOpenTerminal: onOpenTerminal,
            onOpenNewThreadDraft: onOpenNewThreadDraft
        )
    }

    // MARK: - RN Parity Tests (mirroring NewTerminalSheet.test.tsx)

    func testUnattachedClientShowsUnattachedStateAndCreatesNothing() async {
        var opened: [(GoatThreadRef, GoatTerminalTarget)] = []
        let vm = makeVM(client: UnconfiguredGoatCoreClient(), onOpenTerminal: { opened.append(($0, $1)) })
        await vm.load()
        XCTAssertEqual(vm.loadState, .unattached)
        XCTAssertTrue(vm.isOpenButtonDisabled)
        await vm.openTerminal()
        XCTAssertTrue(opened.isEmpty)
    }

    func testSingleMachineAndRecentFolderOpensWithOneTap() async {
        var closedCount = 0
        var opened: [(GoatThreadRef, GoatTerminalTarget)] = []
        let client = MockLauncherClient(snapshot: makeSnapshot())
        let vm = makeVM(client: client, onClose: { closedCount += 1 }, onOpenTerminal: { opened.append(($0, $1)) })
        await vm.load()

        XCTAssertFalse(vm.isSearchVisible)
        XCTAssertEqual(vm.selectedMachineLabel, "Studio")
        XCTAssertEqual(vm.footerSummary, "Studio · /work/app")
        XCTAssertFalse(vm.isOpenButtonDisabled)

        await vm.openTerminal()
        await vm.openTerminal() // Second tap while dismissing is ignored
        XCTAssertEqual(closedCount, 1)
        XCTAssertEqual(opened.count, 1)
        XCTAssertEqual(opened[0].0, GoatThreadRef(environmentId: "env-1", threadId: "thread-1"))
        XCTAssertEqual(opened[0].1, .existing(terminalId: "term-1-new-id"))

        let staged = pendingLaunchStore.take(environmentId: "env-1", threadId: "thread-1", terminalId: "term-1-new-id")
        XCTAssertEqual(staged?.cwd, "/work/app")
        XCTAssertNil(staged?.initialInput)
        XCTAssertNotNil(staged?.onOpened)
    }

    func testManyMachinesShowsSearchRecentFirstOfflineDisabledAndSearchDropsRecent() async {
        lastMachineStore.remember(primary: "env-1", environmentId: "env-7")
        let others = (0..<11).map { idx in
            let num = idx + 2
            return TerminalLauncherMachineInfo(
                id: "env-\(num)",
                nodeId: "env-\(num)",
                label: String(format: "box-%02d", num),
                isAwake: idx % 4 != 0
            )
        }
        let threads = [
            makeStudioChat(updatedAtMs: 1_000),
            TerminalLauncherThreadInfo(threadId: "t-7", environmentId: "env-7", worktreePath: "/srv/seven", updatedAtMs: 2_000),
        ]
        let client = MockLauncherClient(snapshot: makeSnapshot(machines: [makeStudio()] + others, threads: threads))
        let vm = makeVM(client: client)
        await vm.load()

        XCTAssertTrue(vm.isSearchVisible)
        XCTAssertEqual(vm.recentMachines.map(\.id), ["env-7", "env-1"])
        XCTAssertEqual(vm.recentMachines.count + vm.otherMachines.count, 12)
        let offlineRow = vm.otherMachines.first { $0.id == "env-2" }
        XCTAssertEqual(offlineRow?.isDisabled, true)
        XCTAssertEqual(offlineRow?.accessibilityLabel, "box-02, Offline")
        XCTAssertEqual(vm.recentMachines.first { $0.id == "env-7" }?.isSelected, true)

        vm.query = "BOX-1"
        XCTAssertTrue(vm.recentMachines.isEmpty)
        XCTAssertEqual(vm.otherMachines.map(\.id), ["env-11", "env-12", "env-10"])

        vm.query = "zzz"
        XCTAssertTrue(vm.hasNoSearchMatches)
        XCTAssertTrue(vm.noSearchMatchesMessage.contains("zzz"))
    }

    func testPickingMachineSwitchesFoldersAndRemembersOnOpened() async {
        let lab = TerminalLauncherMachineInfo(id: "env-2", nodeId: "env-2", label: "Lab", isAwake: true)
        let threads = [
            makeStudioChat(),
            TerminalLauncherThreadInfo(threadId: "lab-chat", environmentId: "env-2", worktreePath: "/lab/repo", updatedAtMs: 900),
        ]
        let snapshot = makeSnapshot(machines: [makeStudio(), lab], threads: threads)
        let client = MockLauncherClient(snapshot: snapshot)
        var opened: [(GoatThreadRef, GoatTerminalTarget)] = []
        let vm1 = makeVM(client: client, onOpenTerminal: { opened.append(($0, $1)) })
        await vm1.load()

        vm1.pickMachine(id: "env-2", label: "Lab")
        XCTAssertEqual(vm1.selectedMachineLabel, "Lab")
        XCTAssertEqual(vm1.folderChips.map(\.label), ["repo", "~"])
        await vm1.openTerminal()

        XCTAssertEqual(opened.first?.0, GoatThreadRef(environmentId: "env-2", threadId: "lab-chat"))
        // Not remembered yet before terminal becomes live!
        XCTAssertNil(lastMachineStore.lastMachine(primary: "env-1"))
        XCTAssertNil(folderMemory.lastFolder(for: "env-2"))

        let staged = pendingLaunchStore.take(environmentId: "env-2", threadId: "lab-chat", terminalId: "term-1-new-id")
        staged?.onOpened?()

        // Reopen sheet: Lab and /lab/repo are remembered.
        let vm2 = makeVM(client: client)
        await vm2.load()
        XCTAssertEqual(vm2.effectiveMachineId, "env-2")
        XCTAssertEqual(vm2.footerSummary, "Lab · /lab/repo")
    }

    func testTypedHomePathKeepsSpacesAndQuotesCd() async {
        let client = MockLauncherClient(snapshot: makeSnapshot())
        let vm = makeVM(client: client)
        await vm.load()

        vm.customFolder = "~/my code/app"
        await vm.openTerminal()

        let staged = pendingLaunchStore.take(environmentId: "env-1", threadId: "thread-1", terminalId: "term-1-new-id")
        XCTAssertEqual(staged?.cwd, "/work/app")
        XCTAssertEqual(staged?.initialInput, "cd ~/'my code/app'\r")
    }

    func testHomeOpensInNewestRealFolderChatNeverBotTildeChat() async {
        let botChat = TerminalLauncherThreadInfo(threadId: "bot-chat", environmentId: "env-1", projectId: "bot", worktreePath: "~", updatedAtMs: 9_000)
        let client = MockLauncherClient(snapshot: makeSnapshot(threads: [makeStudioChat(updatedAtMs: 1_000), botChat]))
        let vm = makeVM(client: client)
        await vm.load()

        XCTAssertEqual(vm.folderChips.filter { $0.path == "~" }.count, 1)
        vm.selectFolder("~")
        await vm.openTerminal()

        let staged = pendingLaunchStore.take(environmentId: "env-1", threadId: "thread-1", terminalId: "term-1-new-id")
        XCTAssertEqual(staged?.cwd, "/work/app")
        XCTAssertEqual(staged?.initialInput, "cd ~\r")
    }

    func testRelativeCustomPathIsRefusedWithReason() async {
        let client = MockLauncherClient(snapshot: makeSnapshot())
        let vm = makeVM(client: client)
        await vm.load()

        vm.customFolder = "code/app"
        XCTAssertTrue(vm.isOpenButtonDisabled)
        XCTAssertEqual(vm.footerMessage, "Type a full folder path, starting with / or ~.")
    }

    func testCreatesBackingChatOnPairedMachineWithNoneThenOpensTerminal() async {
        let client = MockLauncherClient(snapshot: makeSnapshot(threads: []))
        var opened: [(GoatThreadRef, GoatTerminalTarget)] = []
        let vm = makeVM(client: client, onOpenTerminal: { opened.append(($0, $1)) })
        await vm.load()

        await vm.openTerminal()

        XCTAssertEqual(client.createdRequests.count, 1)
        XCTAssertEqual(client.createdRequests[0].environmentId, "env-1")
        XCTAssertEqual(client.createdRequests[0].projectId, "goat2-folder:/")
        XCTAssertEqual(client.createdRequests[0].title, "New chat")
        XCTAssertEqual(client.createdRequests[0].runtimeMode, "full-access")
        XCTAssertEqual(client.createdRequests[0].interactionMode, "default")
        XCTAssertEqual(client.createdRequests[0].creationSource, "mobile")
        XCTAssertEqual(opened.first?.0, GoatThreadRef(environmentId: "env-1", threadId: "created-thread"))

        let staged = pendingLaunchStore.take(environmentId: "env-1", threadId: "created-thread", terminalId: "term-1-new-id")
        XCTAssertEqual(staged?.cwd, "/")
        XCTAssertEqual(staged?.initialInput, "cd ~\r")
    }

    func testNoModelsAvailableShowsErrorAndKeepsSheetOpen() async {
        let client = MockLauncherClient(snapshot: makeSnapshot(threads: [], models: [:]))
        var closedCount = 0
        let vm = makeVM(client: client, onClose: { closedCount += 1 })
        await vm.load()

        await vm.openTerminal()
        XCTAssertEqual(vm.footerMessage, "No models available")
        XCTAssertEqual(closedCount, 0)
        XCTAssertTrue(client.createdRequests.isEmpty)
    }

    func testCreationFailureKeepsLauncherOpenForRetry() async {
        var attempt = 0
        let client = MockLauncherClient(snapshot: makeSnapshot(threads: [])) { _ in
            attempt += 1
            if attempt == 1 {
                throw GoatCoreError.rpcFailure(message: "creation failed")
            }
            return "created-thread"
        }
        var closedCount = 0
        var openedCount = 0
        let vm = makeVM(client: client, onClose: { closedCount += 1 }, onOpenTerminal: { _, _ in openedCount += 1 })
        await vm.load()

        await vm.openTerminal()
        XCTAssertEqual(vm.footerMessage, "creation failed")
        XCTAssertEqual(closedCount, 0)
        XCTAssertEqual(openedCount, 0)

        await vm.openTerminal()
        XCTAssertEqual(closedCount, 1)
        XCTAssertEqual(openedCount, 1)
    }

    func testClosingLauncherWhileCreatingOpensNoTerminalAfterwards() async {
        var continuation: CheckedContinuation<String, any Error>?
        let client = MockLauncherClient(snapshot: makeSnapshot(threads: [])) { _ in
            try await withCheckedThrowingContinuation { cont in
                continuation = cont
            }
        }
        var closedCount = 0
        var openedCount = 0
        let vm = makeVM(client: client, onClose: { closedCount += 1 }, onOpenTerminal: { _, _ in openedCount += 1 })
        await vm.load()

        let task = Task { await vm.openTerminal() }
        // Yield until createBackingThread suspends.
        while continuation == nil { await Task.yield() }
        XCTAssertTrue(vm.isCreating)
        XCTAssertEqual(vm.openButtonTitle, "Opening terminal…")
        XCTAssertTrue(vm.isOpenButtonDisabled)

        vm.markDismissed()
        continuation?.resume(returning: "created-thread")
        await task.value

        XCTAssertFalse(vm.isCreating)
        XCTAssertEqual(closedCount, 0)
        XCTAssertEqual(openedCount, 0)
    }

    func testExplicitPickBlockedWhenOfflineRemovedOrDeniedUntilAnotherPick() async {
        let lab = TerminalLauncherMachineInfo(id: "env-2", nodeId: "env-2", label: "Lab", isAwake: true)
        let threads = [
            makeStudioChat(),
            TerminalLauncherThreadInfo(threadId: "lab-chat", environmentId: "env-2", worktreePath: "/lab/repo", updatedAtMs: 900),
        ]
        let client = MockLauncherClient(snapshot: makeSnapshot(machines: [makeStudio(), lab], threads: threads))
        let vm = makeVM(client: client)
        await vm.load()

        vm.pickMachine(id: "env-2", label: "Lab")
        vm.customFolder = "/lab/other"
        XCTAssertEqual(vm.footerSummary, "Lab · /lab/other")

        // Offline
        vm.applySnapshotForTesting(makeSnapshot(machines: [makeStudio(), TerminalLauncherMachineInfo(id: "env-2", nodeId: "env-2", label: "Lab", isAwake: false)], threads: threads))
        XCTAssertTrue(vm.isOpenButtonDisabled)
        XCTAssertEqual(vm.footerMessage, "Lab is offline.")

        // Removed
        vm.applySnapshotForTesting(makeSnapshot(machines: [makeStudio()], threads: threads))
        XCTAssertTrue(vm.isOpenButtonDisabled)
        XCTAssertEqual(vm.footerMessage, "Lab is no longer in your fleet.")

        // Denied
        vm.applySnapshotForTesting(makeSnapshot(machines: [makeStudio(), TerminalLauncherMachineInfo(id: "env-2", nodeId: "env-2", label: "Lab", isAwake: true, canOperateTerminal: false)], threads: threads))
        XCTAssertTrue(vm.isOpenButtonDisabled)
        XCTAssertEqual(vm.footerMessage, "No terminal access")

        // Pick Studio: resets custom folder and re-enables
        vm.pickMachine(id: "env-1", label: "Studio")
        XCTAssertFalse(vm.isOpenButtonDisabled)
        XCTAssertEqual(vm.customFolder, "")
        XCTAssertEqual(vm.footerSummary, "Studio · /work/app")
    }

    func testLinkedMachineWithoutChatAndNoAccessMachineDescribeReasons() async {
        let remote = TerminalLauncherMachineInfo(id: "goat2-fleet-remote:env-1:node-a", label: "cc-05", isAwake: true)
        let locked = TerminalLauncherMachineInfo(id: "env-3", label: "Locked", isAwake: true, canOperateTerminal: false)
        let client = MockLauncherClient(snapshot: makeSnapshot(machines: [makeStudio(), remote, locked]))
        let vm = makeVM(client: client)
        await vm.load()

        let remoteRow = vm.otherMachines.first { $0.id == remote.id }
        let lockedRow = vm.otherMachines.first { $0.id == locked.id }
        XCTAssertEqual(remoteRow?.isDisabled, true)
        XCTAssertEqual(remoteRow?.isDirect, false)
        XCTAssertEqual(remoteRow?.accessibilityLabel, "cc-05, Start a chat on this machine first")
        XCTAssertEqual(lockedRow?.isDisabled, true)
        XCTAssertEqual(lockedRow?.accessibilityLabel, "Locked, No terminal access")
    }

    func testLinkedMachineWithChatOpensThroughRelayTransport() async {
        let remote = TerminalLauncherMachineInfo(id: "goat2-fleet-remote:env-1:node-a", label: "cc-05", isAwake: true)
        let remoteThread = TerminalLauncherThreadInfo(
            threadId: "goat2-remote:node-a:t9",
            environmentId: "env-1",
            remoteMachineNodeId: "node-a",
            worktreePath: "/home/cc/repo",
            updatedAtMs: 1_500
        )
        let client = MockLauncherClient(snapshot: makeSnapshot(machines: [remote], threads: [remoteThread], setting: "node-a"))
        var opened: [(GoatThreadRef, GoatTerminalTarget)] = []
        let vm = makeVM(client: client, onOpenTerminal: { opened.append(($0, $1)) })
        await vm.load()

        await vm.openTerminal()
        XCTAssertEqual(opened.first?.0, GoatThreadRef(environmentId: "env-1", threadId: "goat2-remote:node-a:t9"))
        let staged = pendingLaunchStore.take(environmentId: "env-1", threadId: "goat2-remote:node-a:t9", terminalId: "term-1-new-id")
        XCTAssertEqual(staged?.cwd, "/home/cc/repo")
    }

    func testNoMachinesPairedDisablesOpenAndPromptsPairing() async {
        let client = MockLauncherClient(snapshot: makeSnapshot(machines: [], threads: [], primary: nil))
        let vm = makeVM(client: client)
        await vm.load()

        XCTAssertTrue(vm.isOpenButtonDisabled)
        XCTAssertEqual(vm.footerMessage, "Pair a machine to open terminals on it.")
    }

    func testOfflineHubAndPendingDefaultBlockUntilExplicitPick() async {
        let lab = TerminalLauncherMachineInfo(id: "lab", nodeId: "lab", label: "Lab", isAwake: false)
        let client = MockLauncherClient(snapshot: makeSnapshot(machines: [makeStudio(), lab], hubNodeId: "lab", setting: "hub", settingsKnown: false))
        let vm = makeVM(client: client)
        await vm.load()

        XCTAssertTrue(vm.isOpenButtonDisabled)
        XCTAssertTrue(vm.showsMachineNotice)
        XCTAssertEqual(vm.noticeMessage, "Finding your default machine…")

        vm.applySnapshotForTesting(makeSnapshot(machines: [makeStudio(), lab], hubNodeId: "lab", setting: "hub", settingsKnown: true))
        XCTAssertTrue(vm.isOpenButtonDisabled)
        XCTAssertEqual(vm.noticeMessage, "Lab is offline.")
        XCTAssertNil(vm.footerMessage) // Notice banner already shows it

        vm.pickMachineFromNotice(id: "env-1")
        XCTAssertFalse(vm.isOpenButtonDisabled)
        XCTAssertFalse(vm.showsMachineNotice)
    }

    func testNewThreadActionGatedOnDraftRegistration() async {
        let cloud = TerminalLauncherMachineInfo(id: "goat2-fleet-remote:env-1:cloud", label: "Cloud", isAwake: true)
        let snapshot = makeSnapshot(machines: [makeStudio(), cloud], setting: "cloud")
        let client = MockLauncherClient(snapshot: snapshot)

        // Unregistered draft -> hidden (no dead control)
        let vmHidden = makeVM(client: client, canOpenNewThreadDraft: false)
        await vmHidden.load()
        XCTAssertFalse(vmHidden.showsNewThreadAction)
        XCTAssertTrue(vmHidden.isOpenButtonDisabled)
        XCTAssertEqual(vmHidden.footerMessage, "No folders on Cloud yet. Start a thread there first.")

        // Registered draft -> visible & navigates with NO_PROJECT_START_LOCATION_ID
        var receivedDraft: GoatThreadDraft?
        let vmShown = makeVM(client: client, canOpenNewThreadDraft: true, onOpenNewThreadDraft: { receivedDraft = $0 })
        await vmShown.load()
        XCTAssertTrue(vmShown.showsNewThreadAction)
        XCTAssertEqual(vmShown.newThreadActionTitle, "New thread on Cloud")
        vmShown.openNewThreadOnSelectedMachine()
        XCTAssertEqual(receivedDraft?.environmentId, cloud.id)
        XCTAssertEqual(receivedDraft?.projectId, "goat2-folder:~")
        XCTAssertEqual(receivedDraft?.defaultMachine, false)
    }
}
