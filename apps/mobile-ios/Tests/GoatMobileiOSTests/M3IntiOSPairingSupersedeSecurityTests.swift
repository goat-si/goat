import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class M3IntiOSPairingSupersedeSecurityTests: XCTestCase {

    private func makePenQrV2Link(seed: UInt8) -> String {
        var bytes = Data()
        bytes.append(2)
        bytes.append(Data((0..<16).map { seed &+ UInt8($0) }))
        bytes.append(Data((0..<32).map { seed &+ 16 &+ UInt8($0) }))
        bytes.append(Data((0..<32).map { seed &+ 48 &+ UInt8($0) }))
        let expiresAt = UInt32(Date().timeIntervalSince1970 + 600)
        bytes.append(UInt8((expiresAt >> 24) & 0xFF))
        bytes.append(UInt8((expiresAt >> 16) & 0xFF))
        bytes.append(UInt8((expiresAt >> 8) & 0xFF))
        bytes.append(UInt8(expiresAt & 0xFF))
        let relay = Data("wss://158-180-76-7.sslip.io".utf8)
        bytes.append(1)
        bytes.append(UInt8(relay.count))
        bytes.append(relay)
        bytes.append(1)
        bytes.append(4)
        bytes.append(contentsOf: [100, 64, 1, seed])
        let port: UInt16 = 47021
        bytes.append(UInt8((port >> 8) & 0xFF))
        bytes.append(UInt8(port & 0xFF))
        let encoded = bytes.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
        return "goat2://pair?pen=\(encoded)"
    }

    private func makeStore() -> NativePairedMachineStore {
        NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
    }

    @MainActor
    func testSupersededLivePairingClosesHandleStoresNothingAndOpensNoSocket() async throws {
        let bridge = FakeNativeClientBridge()
        let store = makeStore()
        let attempt1Polling = DispatchSemaphore(value: 0)
        let releaseAttempt1 = DispatchSemaphore(value: 0)

        bridge.pairHttpByHandleResponder = { handleID, method, _, _ in
            if handleID == "pair-1" {
                if method == "POST" {
                    return PenPairingHttpResponse(status: 202, bodyText: "{\"pending\":true}")
                }
                attempt1Polling.signal()
                _ = releaseAttempt1.wait(timeout: .now() + 5)
                // Host approves stale attempt AFTER attempt 2 superseded it.
                return PenPairingHttpResponse(
                    status: 200,
                    bodyText: "{\"deviceId\":\"dev-stale\",\"environmentId\":\"env-stale\",\"label\":\"Stale Mac\"}"
                )
            }
            if method == "POST" {
                return PenPairingHttpResponse(status: 202, bodyText: "{\"pending\":true}")
            }
            return PenPairingHttpResponse(
                status: 200,
                bodyText: "{\"deviceId\":\"dev-fresh\",\"environmentId\":\"env-fresh\",\"label\":\"Fresh Mac\"}"
            )
        }

        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            enableNetworkMonitor: false
        )
        let service = GoatCorePenPairingService(client: client, previewSettle: .zero)

        let qr1 = makePenQrV2Link(seed: 10)
        let qr2 = makePenQrV2Link(seed: 20)

        var views1: [PenPairingView] = []
        let task1 = Task { @MainActor in
            try await service.pair(payload: qr1) { views1.append($0) }
        }

        let reachedPoll = await withCheckedContinuation { cont in
            DispatchQueue.global().async {
                cont.resume(returning: attempt1Polling.wait(timeout: .now() + 5) == .success)
            }
        }
        XCTAssertTrue(reachedPoll, "Attempt 1 must reach GET /api/pen/pair/result")

        // Supersede Attempt 1 with Attempt 2 (as happens while typing a Pen link character by character).
        var views2: [PenPairingView] = []
        let result2 = try await service.pair(payload: qr2) { views2.append($0) }
        XCTAssertEqual(result2, .paired(machineNodeId: "env-fresh"))
        XCTAssertTrue(
            bridge.pairHttpCalls.contains(where: { $0.method == "POST" && $0.path == "/api/pen/pair/cancel" }),
            "Superseded pairing handle pair-1 must send POST /api/pen/pair/cancel before closing (#6752)"
        )
        XCTAssertTrue(
            bridge.closedPairingHandles.contains("pair-1"),
            "Superseded pairing handle pair-1 must be closed on the host via pairClose"
        )

        // Now release Attempt 1's late HTTP 200 approval from the host.
        releaseAttempt1.signal()
        let result1 = try await task1.value
        XCTAssertNil(result1, "Superseded attempt must return nil")

        let persisted = store.loadPairedMachines()
        XCTAssertFalse(
            persisted.contains(where: { $0.environmentID == "env-stale" }),
            "Late approval for superseded attempt must NEVER be persisted to Keychain"
        )
        XCTAssertTrue(
            persisted.contains(where: { $0.environmentID == "env-fresh" }),
            "Current attempt machine env-fresh must be persisted"
        )
        XCTAssertFalse(
            bridge.openedSockets.contains(where: { $0.socketID.contains("env-stale") }),
            "Late approval for superseded attempt must NEVER open a managed WebSocket"
        )
        XCTAssertTrue(
            bridge.openedSockets.contains(where: { $0.socketID.contains("env-fresh") }),
            "Current attempt machine env-fresh must open a managed WebSocket"
        )
        let snap = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.machines.map(\.id), ["env-fresh"])
    }

    @MainActor
    func testCancelledLivePairingClosesHandleAndLateApprovalStoresNothing() async throws {
        let bridge = FakeNativeClientBridge()
        let store = makeStore()
        let attempt1Polling = DispatchSemaphore(value: 0)
        let releaseAttempt1 = DispatchSemaphore(value: 0)

        bridge.pairHttpByHandleResponder = { _, method, _, _ in
            if method == "POST" {
                return PenPairingHttpResponse(status: 202, bodyText: "{\"pending\":true}")
            }
            attempt1Polling.signal()
            _ = releaseAttempt1.wait(timeout: .now() + 5)
            return PenPairingHttpResponse(
                status: 200,
                bodyText: "{\"deviceId\":\"dev-cancelled\",\"environmentId\":\"env-cancelled\",\"label\":\"Cancelled Mac\"}"
            )
        }

        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            enableNetworkMonitor: false
        )
        let service = GoatCorePenPairingService(client: client, previewSettle: .zero)

        let task1 = Task { @MainActor in
            try await service.pair(payload: makePenQrV2Link(seed: 30)) { _ in }
        }
        let reachedPoll = await withCheckedContinuation { cont in
            DispatchQueue.global().async {
                cont.resume(returning: attempt1Polling.wait(timeout: .now() + 5) == .success)
            }
        }
        XCTAssertTrue(reachedPoll, "Attempt 1 must reach poll wait")

        await service.cancelActivePairing(discardPending: true)
        XCTAssertTrue(
            bridge.pairHttpCalls.contains(where: { $0.method == "POST" && $0.path == "/api/pen/pair/cancel" }),
            "cancelActivePairing must send POST /api/pen/pair/cancel before closing (#6752)"
        )
        XCTAssertTrue(
            bridge.closedPairingHandles.contains("pair-1"),
            "cancelActivePairing must immediately call bridge.pairClose(handleID: pair-1)"
        )

        releaseAttempt1.signal()
        let result1 = try await task1.value
        XCTAssertNil(result1, "Cancelled attempt must return nil")
        XCTAssertTrue(store.loadPairedMachines().isEmpty, "Cancelled attempt must persist ZERO machines")
        XCTAssertTrue(bridge.openedSockets.isEmpty, "Cancelled attempt must open ZERO sockets")
        let snap = try await client.loadWorkspaceSnapshot()
        XCTAssertTrue(snap.machines.isEmpty, "Cancelled attempt must leave workspace machines empty")
    }

    @MainActor
    func testSupersededVerificationCodeAndPenPairingFailureDoNotLeak() async throws {
        let bridge = FakeNativeClientBridge()
        let store = makeStore()
        let enteredPairOpen = DispatchSemaphore(value: 0)
        let releasePairOpen = DispatchSemaphore(value: 0)

        bridge.pairOpenResponder = { _, _ in
            enteredPairOpen.signal()
            _ = releasePairOpen.wait(timeout: .now() + 5)
            return PenPairingOpenedRecord(handleID: "pair-stale", sasCode: "999999")
        }
        bridge.pairHttpByHandleResponder = { _, _, _, _ in
            throw PenPairingFailure.message("stale failure")
        }

        let client = LiveGoatCoreClient(
            bridge: bridge,
            machineStore: store,
            enableNetworkMonitor: false
        )
        let service = GoatCorePenPairingService(client: client, previewSettle: .zero)
        var emittedViews: [PenPairingView] = []
        let t1 = Task { @MainActor in
            try await service.pair(payload: makePenQrV2Link(seed: 40)) { emittedViews.append($0) }
        }
        let started = await withCheckedContinuation { cont in
            DispatchQueue.global().async {
                cont.resume(returning: enteredPairOpen.wait(timeout: .now() + 5) == .success)
            }
        }
        XCTAssertTrue(started)

        await service.cancelActivePairing(discardPending: true)
        releasePairOpen.signal()

        let outcome = try await t1.value
        for _ in 0..<10 { await Task.yield() }
        XCTAssertNil(outcome, "Superseded PenPairingFailure must return nil instead of throwing onto current screen")
        XCTAssertFalse(
            emittedViews.contains(where: { if case .code("999999") = $0 { return true }; return false }),
            "Superseded attempt's 6-digit code must never be delivered to onView"
        )
        XCTAssertTrue(
            bridge.closedPairingHandles.contains("pair-stale"),
            "Handle opened after cancellation must be closed immediately via pairClose"
        )
    }

    @MainActor
    func testResumeSupersededByCancelReturnsNilAndClosesActivePairingHandle() async throws {
        final class PausingReconnectClient: GoatCoreClientProtocol, PenPairingLiveClient, @unchecked Sendable {
            private let base = PreviewGoatCoreClient()
            let reconnectEntered = DispatchSemaphore(value: 0)
            let reconnectRelease = DispatchSemaphore(value: 0)
            private let lock = NSLock()
            private(set) var cancelCalls = 0
            var shouldThrowOnReconnect = false

            func pairPenLink(
                _ link: String,
                isCurrent: (@Sendable () -> Bool)?,
                onVerificationCode: @escaping @Sendable (String) -> Void
            ) async throws -> MachineSummary {
                try await base.pairMachine(input: .pairingURI(link))
            }
            func cancelActivePenPairing() {
                lock.withLock { cancelCalls += 1 }
            }
            func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot { try await base.loadWorkspaceSnapshot() }
            func selectMachine(id: String) async throws -> WorkspaceSnapshot { try await base.selectMachine(id: id) }
            func reconnectMachine(id: String) async throws -> MachineSummary {
                let throwFailure = shouldThrowOnReconnect
                return try await withCheckedThrowingContinuation { cont in
                    DispatchQueue.global().async {
                        self.reconnectEntered.signal()
                        _ = self.reconnectRelease.wait(timeout: .now() + 5)
                        if throwFailure {
                            cont.resume(throwing: PenPairingFailure.message("stale resume error"))
                        } else {
                            cont.resume(returning: MachineSummary(
                                id: id,
                                name: "Resumed Mac",
                                transportLabel: "Pen Relay",
                                status: .online,
                                activeThreadCount: 0,
                                routeKind: .penRelay,
                                hostAddress: "relay"
                            ))
                        }
                    }
                }
            }
            func removeMachine(id: String) async throws -> WorkspaceSnapshot { try await base.removeMachine(id: id) }
            func pairMachine(input: PairingMethodInput) async throws -> MachineSummary { try await base.pairMachine(input: input) }
            func launchBotPrompt(botID: String, prompt: String, modelID: String?) async throws -> ThreadSummary { try await base.launchBotPrompt(botID: botID, prompt: prompt, modelID: modelID) }
            func searchThreads(query: ThreadSearchQuery) async throws -> ThreadPageResult { try await base.searchThreads(query: query) }
            func setThreadPinned(threadID: String, isPinned: Bool) async throws -> ThreadSummary { try await base.setThreadPinned(threadID: threadID, isPinned: isPinned) }
            func setThreadArchived(threadID: String, isArchived: Bool) async throws -> ThreadSummary { try await base.setThreadArchived(threadID: threadID, isArchived: isArchived) }
            func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws { try await base.resolveDecision(decisionID: decisionID, action: action) }
            func answerDecision(decisionID: String, answer: String) async throws { try await base.answerDecision(decisionID: decisionID, answer: answer) }
            func loadThreadDetail(threadID: String, machineID: String?) async throws -> ThreadDetailSnapshot { try await base.loadThreadDetail(threadID: threadID, machineID: machineID) }
            func sendMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem], configuration: ComposerConfiguration?) async throws -> ThreadMessageItem { try await base.sendMessage(threadID: threadID, text: text, attachments: attachments, configuration: configuration) }
            func stopThreadRun(threadID: String) async throws -> ThreadDetailSnapshot { try await base.stopThreadRun(threadID: threadID) }
            func updateComposerConfiguration(threadID: String, configuration: ComposerConfiguration) async throws -> ComposerConfiguration { try await base.updateComposerConfiguration(threadID: threadID, configuration: configuration) }
            func queueOutboxMessage(threadID: String, text: String, attachments: [ComposerAttachmentItem]) async throws -> OutboxMessageEntry { try await base.queueOutboxMessage(threadID: threadID, text: text, attachments: attachments) }
            func retryOutboxMessage(entryID: String) async throws -> ThreadMessageItem { try await base.retryOutboxMessage(entryID: entryID) }
            func cancelOutboxMessage(entryID: String) async throws { try await base.cancelOutboxMessage(entryID: entryID) }
            func loadLibrarySettings(identity: GoatAppIdentity) async throws -> LibrarySettingsSnapshot { try await base.loadLibrarySettings(identity: identity) }
            func updateNotificationPrivacy(_ mode: NotificationPrivacyMode) async throws -> NotificationPrivacyMode { try await base.updateNotificationPrivacy(mode) }
            func updateAppearancePreference(_ preference: AppearancePreference) async throws -> AppearancePreference { try await base.updateAppearancePreference(preference) }
            func clearVolatileCache() async throws -> StorageCacheBreakdown { try await base.clearVolatileCache() }
            func loadDiffSnapshot(threadID: String?, scope: DiffScope) async throws -> DiffSnapshot { try await base.loadDiffSnapshot(threadID: threadID, scope: scope) }
            func loadDiffFile(threadID: String?, scope: DiffScope, path: String) async throws -> DiffFileDetail { try await base.loadDiffFile(threadID: threadID, scope: scope, path: path) }
            func toggleDiffFileReviewed(threadID: String?, scope: DiffScope, path: String) async throws -> Bool { try await base.toggleDiffFileReviewed(threadID: threadID, scope: scope, path: path) }
            func loadDiffReviewComments(threadID: String?, path: String) async throws -> [PrReviewCommentItem] { try await base.loadDiffReviewComments(threadID: threadID, path: path) }
            func loadFilesSnapshot(threadID: String?, dirPath: String) async throws -> FilesSnapshot { try await base.loadFilesSnapshot(threadID: threadID, dirPath: dirPath) }
            func setDirectoryExpanded(threadID: String?, dirPath: String, expanded: Bool) async throws -> FilesSnapshot { try await base.setDirectoryExpanded(threadID: threadID, dirPath: dirPath, expanded: expanded) }
            func loadFilePreview(threadID: String?, path: String, startLine: Int, endLine: Int) async throws -> FilePreviewResult { try await base.loadFilePreview(threadID: threadID, path: path, startLine: startLine, endLine: endLine) }
            func searchFiles(threadID: String?, query: String, limit: Int) async throws -> [FileSearchMatchItem] { try await base.searchFiles(threadID: threadID, query: query, limit: limit) }
            func invalidateFilePath(threadID: String?, path: String) async throws -> FilesSnapshot { try await base.invalidateFilePath(threadID: threadID, path: path) }
            func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot { try await base.loadTerminalSnapshot(threadID: threadID) }
            func selectTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await base.selectTerminalSession(sessionID: sessionID) }
            func createTerminalSession(threadID: String?, cwd: String?, title: String?) async throws -> TerminalSessionItem { try await base.createTerminalSession(threadID: threadID, cwd: cwd, title: title) }
            func sendTerminalInput(sessionID: String, input: String) async throws -> TerminalSessionItem { try await base.sendTerminalInput(sessionID: sessionID, input: input) }
            func clearTerminalScrollback(sessionID: String) async throws -> TerminalSessionItem { try await base.clearTerminalScrollback(sessionID: sessionID) }
            func reconnectTerminalSession(sessionID: String) async throws -> TerminalSessionItem { try await base.reconnectTerminalSession(sessionID: sessionID) }
            func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot { try await base.closeTerminalSession(sessionID: sessionID) }
            func loadPullRequests(filter: PrFilter) async throws -> PrSnapshot { try await base.loadPullRequests(filter: filter) }
            func loadPullRequestDetail(prID: String) async throws -> PrDetailItem { try await base.loadPullRequestDetail(prID: prID) }
            func setPullRequestWatched(prID: String, watched: Bool) async throws -> PrSummaryItem { try await base.setPullRequestWatched(prID: prID, watched: watched) }
            func performPullRequestAction(prID: String, action: PrActionKind) async throws -> PrDetailItem { try await base.performPullRequestAction(prID: prID, action: action) }
        }

        let client = PausingReconnectClient()
        let service = GoatCorePenPairingService(client: client, previewSettle: .zero)

        let t1 = Task { @MainActor in
            try await service.resume(nodeId: "env-1") { _ in }
        }
        let entered = await withCheckedContinuation { cont in
            DispatchQueue.global().async {
                cont.resume(returning: client.reconnectEntered.wait(timeout: .now() + 5) == .success)
            }
        }
        XCTAssertTrue(entered)

        await service.cancelActivePairing(discardPending: true)
        client.reconnectRelease.signal()

        let result = try await t1.value
        XCTAssertNil(result, "Cancelled resume(nodeId:onView:) must return nil instead of .paired")
        XCTAssertGreaterThanOrEqual(client.cancelCalls, 2, "Both resume start and cancelActivePairing must cancel any active Pen pairing")

        // Verify a cancelled resume error also returns nil instead of leaking PenPairingFailure.
        client.shouldThrowOnReconnect = true
        let t2 = Task { @MainActor in
            try await service.resume(nodeId: "env-1") { _ in }
        }
        let entered2 = await withCheckedContinuation { cont in
            DispatchQueue.global().async {
                cont.resume(returning: client.reconnectEntered.wait(timeout: .now() + 5) == .success)
            }
        }
        XCTAssertTrue(entered2)
        await service.cancelActivePairing(discardPending: true)
        client.reconnectRelease.signal()
        let result2 = try await t2.value
        XCTAssertNil(result2, "Cancelled resume error must return nil instead of throwing")
    }

    @MainActor
    func testCutoverGatedAndDeferredCancelDoesNotInitializeLiveClientPreCutover() async throws {
        final class NoopTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
            func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
            func end(_ taskID: Int) {}
        }
        let backend = InMemoryKeychainBackend()
        let identity = GoatAppIdentity.devCutover
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1,
            value: "{\"noiseKeyB64\":\"AAAA\"}",
            accessGroup: identity.keychainAccessGroup
        )

        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: false)),
            taskRunner: NoopTaskRunner(),
            keychainBackend: backend,
            bridgeFactory: { _, _, _ in
                XCTFail("cancelActivePairing must NEVER initialize live client / SQLite before cutover completes")
                return FakeNativeClientBridge()
            }
        )
        let service = GoatCorePenPairingService(client: bootstrap.coreClient, previewSettle: .zero)

        await service.cancelActivePairing(discardPending: true)
        XCTAssertNil(bootstrap.resolvedLiveClientIfReady(), "Live client must remain uninitialized pre-cutover")
    }

    @MainActor
    func testCancellingSupersededTaskDoesNotCancelCurrentAttempt() async throws {
        let bridge = FakeNativeClientBridge()
        let store = makeStore()
        let attempt1Polling = DispatchSemaphore(value: 0)
        let attempt2Polling = DispatchSemaphore(value: 0)
        let releaseAttempt1 = DispatchSemaphore(value: 0)
        let releaseAttempt2 = DispatchSemaphore(value: 0)

        bridge.pairHttpByHandleResponder = { handleID, method, _, _ in
            if method == "POST" {
                return PenPairingHttpResponse(status: 202, bodyText: "{\"pending\":true}")
            }
            if handleID == "pair-1" {
                attempt1Polling.signal()
                _ = releaseAttempt1.wait(timeout: .now() + 5)
                return PenPairingHttpResponse(status: 200, bodyText: "{\"environmentId\":\"env-1\",\"label\":\"Mac 1\"}")
            }
            attempt2Polling.signal()
            _ = releaseAttempt2.wait(timeout: .now() + 5)
            return PenPairingHttpResponse(status: 200, bodyText: "{\"environmentId\":\"env-2\",\"label\":\"Mac 2\"}")
        }

        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        let t1 = Task {
            try await client.pairPenLink(makePenQrV2Link(seed: 51)) { _ in }
        }
        let r1 = await withCheckedContinuation { cont in
            DispatchQueue.global().async { cont.resume(returning: attempt1Polling.wait(timeout: .now() + 5) == .success) }
        }
        XCTAssertTrue(r1)

        let t2 = Task {
            try await client.pairPenLink(makePenQrV2Link(seed: 52)) { _ in }
        }
        let r2 = await withCheckedContinuation { cont in
            DispatchQueue.global().async { cont.resume(returning: attempt2Polling.wait(timeout: .now() + 5) == .success) }
        }
        XCTAssertTrue(r2)
        XCTAssertTrue(bridge.closedPairingHandles.contains("pair-1"))

        // Cancelling the ALREADY-superseded task t1 must NOT close pair-2 or cancel t2!
        t1.cancel()
        XCTAssertFalse(bridge.closedPairingHandles.contains("pair-2"), "Cancelling superseded task must never close the newer attempt's handle")

        releaseAttempt1.signal()
        releaseAttempt2.signal()

        do {
            _ = try await t1.value
            XCTFail("Superseded task t1 must fail with CancellationError")
        } catch is CancellationError {
            // Expected.
        }
        let machine2 = try await t2.value
        XCTAssertEqual(machine2.id, "env-2")
        XCTAssertEqual(store.loadPairedMachines().map(\.environmentID), ["env-2"])
    }

    @MainActor
    func testAlreadyCancelledOrStaleEntryNeverClosesActiveAttemptOrDials() async throws {
        let bridge = FakeNativeClientBridge()
        let store = makeStore()
        let activePolling = DispatchSemaphore(value: 0)
        let releaseActive = DispatchSemaphore(value: 0)

        bridge.pairHttpByHandleResponder = { _, method, _, _ in
            if method == "POST" {
                return PenPairingHttpResponse(status: 202, bodyText: "{\"pending\":true}")
            }
            activePolling.signal()
            _ = releaseActive.wait(timeout: .now() + 5)
            return PenPairingHttpResponse(status: 200, bodyText: "{\"environmentId\":\"env-active\",\"label\":\"Active Mac\"}")
        }

        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        let activeTask = Task {
            try await client.pairPenLink(makePenQrV2Link(seed: 61)) { _ in }
        }
        let entered = await withCheckedContinuation { cont in
            DispatchQueue.global().async { cont.resume(returning: activePolling.wait(timeout: .now() + 5) == .success) }
        }
        XCTAssertTrue(entered)

        // 1) Stale `isCurrent` returning false before beginPairingAttempt must NOT close pair-1 or dial.
        let opensBefore = bridge.pairOpenRequests.count
        do {
            _ = try await client.pairPenLink(makePenQrV2Link(seed: 62), isCurrent: { false }) { _ in }
            XCTFail("Stale attempt must throw CancellationError")
        } catch is CancellationError {}
        XCTAssertEqual(bridge.pairOpenRequests.count, opensBefore, "Stale attempt must never call pairOpen")
        XCTAssertFalse(bridge.closedPairingHandles.contains("pair-1"), "Stale attempt must never close active pair-1")

        // 2) Already-cancelled Swift Task genuinely entering pairPenLink must NOT close pair-1 or dial.
        let enteredCancelledTask = DispatchSemaphore(value: 0)
        let releaseCancelledTask = DispatchSemaphore(value: 0)
        let preCancelledTask = Task { () throws -> MachineSummary in
            await withCheckedContinuation { (cont: CheckedContinuation<Void, Never>) in
                DispatchQueue.global().async {
                    enteredCancelledTask.signal()
                    _ = releaseCancelledTask.wait(timeout: .now() + 5)
                    cont.resume()
                }
            }
            XCTAssertTrue(Task.isCancelled, "Task must already be cancelled before entering pairPenLink")
            return try await client.pairPenLink(makePenQrV2Link(seed: 63)) { _ in }
        }
        let taskReady = await withCheckedContinuation { cont in
            DispatchQueue.global().async { cont.resume(returning: enteredCancelledTask.wait(timeout: .now() + 5) == .success) }
        }
        XCTAssertTrue(taskReady)
        preCancelledTask.cancel()
        releaseCancelledTask.signal()
        do {
            _ = try await preCancelledTask.value
            XCTFail("Pre-cancelled task must throw CancellationError")
        } catch is CancellationError {}
        XCTAssertEqual(bridge.pairOpenRequests.count, opensBefore, "Pre-cancelled task must never call pairOpen")
        XCTAssertFalse(bridge.closedPairingHandles.contains("pair-1"), "Pre-cancelled task must never close active pair-1")

        releaseActive.signal()
        let activeMachine = try await activeTask.value
        XCTAssertEqual(activeMachine.id, "env-active")
        XCTAssertEqual(store.loadPairedMachines().map(\.environmentID), ["env-active"])
    }

    @MainActor
    func testDelayedBootstrapBeforeBeginPairingAttemptNeverKillsNewerServiceAttempt() async throws {
        final class NoopTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
            func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
            func end(_ taskID: Int) {}
        }
        let bridge = FakeNativeClientBridge()
        let attempt1HitFactory = DispatchSemaphore(value: 0)
        let releaseFactory = DispatchSemaphore(value: 0)
        let attempt2Polling = DispatchSemaphore(value: 0)
        let releaseAttempt2 = DispatchSemaphore(value: 0)

        bridge.pairHttpByHandleResponder = { _, method, _, _ in
            if method == "POST" {
                return PenPairingHttpResponse(status: 202, bodyText: "{\"pending\":true}")
            }
            attempt2Polling.signal()
            _ = releaseAttempt2.wait(timeout: .now() + 5)
            return PenPairingHttpResponse(
                status: 200,
                bodyText: "{\"deviceId\":\"dev-new\",\"environmentId\":\"env-new\",\"label\":\"New Mac\"}"
            )
        }

        let cacheDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-pairing-supersede-\(UUID().uuidString)", isDirectory: true)
        defer { try? FileManager.default.removeItem(at: cacheDir) }

        let backend = InMemoryKeychainBackend()
        let identity = GoatAppIdentity.dev
        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopTaskRunner(),
            keychainBackend: backend,
            cacheDirectoryOverride: cacheDir,
            bridgeFactory: { _, _, _ in
                attempt1HitFactory.signal()
                _ = releaseFactory.wait(timeout: .now() + 5)
                return bridge
            }
        )
        let service = GoatCorePenPairingService(client: bootstrap.coreClient, previewSettle: .zero)

        let t1 = Task { @MainActor in
            try await service.pair(payload: makePenQrV2Link(seed: 71)) { _ in }
        }
        let hit = await withCheckedContinuation { cont in
            DispatchQueue.global().async { cont.resume(returning: attempt1HitFactory.wait(timeout: .now() + 5) == .success) }
        }
        XCTAssertTrue(hit)

        var releasedFactory = false
        let t2 = Task { @MainActor in
            try await service.pair(payload: makePenQrV2Link(seed: 72)) { view in
                // Fires synchronously right after attempt 2 supersedes attempt 1.
                if case .dialling = view, !releasedFactory {
                    releasedFactory = true
                    releaseFactory.signal()
                }
            }
        }
        let polling2 = await withCheckedContinuation { cont in
            DispatchQueue.global().async { cont.resume(returning: attempt2Polling.wait(timeout: .now() + 5) == .success) }
        }
        XCTAssertTrue(polling2)

        let out1 = try await t1.value
        XCTAssertNil(out1, "Superseded delayed attempt 1 must return nil")
        XCTAssertEqual(bridge.pairOpenRequests.count, 1, "Superseded delayed attempt 1 must never call pairOpen")
        XCTAssertFalse(bridge.closedPairingHandles.contains("pair-1"), "Superseded delayed attempt 1 must never close attempt 2's handle")

        releaseAttempt2.signal()
        let out2 = try await t2.value
        guard case .paired(let pairedNodeId) = out2 else {
            return XCTFail("Expected attempt 2 to pair, got \(String(describing: out2))")
        }
        XCTAssertEqual(pairedNodeId, "env-new")
        let store = NativePairedMachineStore(backend: backend, accessGroup: identity.keychainAccessGroup)
        XCTAssertEqual(store.loadPairedMachines().map(\.environmentID), ["env-new"])
    }
}
