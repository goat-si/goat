import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Red-first regression & performance suite for Build 18 Lane iOS-18C-A:
/// 1. `B18-PERF-01`: Unified canonical `NativeHotShellSnapshotStore` path across `GoatAppBootstrap`,
///    `GoatAppRootView`, and `WorkspaceViewModel`, hydrating `didHydrateFromHotShell == true` on second cold launch.
/// 2. `B18-PERF-05`: O(1) steady-state snapshot identity skip + off-MainActor diff & incremental
///    `threadTitlesByID` updates (zero 10,000-thread `@MainActor` diff or full dict rebuilds).
/// 3. `B18-PERF-07` & `B18-PERF-08`: Cold-start PR RPC deferral gate (first frame / idle / user interaction)
///    and eliminating the 250ms `botHydrationGraceNanoseconds` stall when cached state or first frame is ready.
/// 4. `B18-ILP-02`: `#6417` `fleet_thread_pages/1` capability negotiation & `card_page` frame projection.
/// 5. `B18-UX-01`: `#6373` status-bar `scrollsToTop = false` policy for bottom-anchored Thread/Bot feeds.
final class Build18BootHotShellPerfTests: XCTestCase {
    // MARK: - Helpers

    private final class StubSnapshotClient: GoatCoreClientForwarding, @unchecked Sendable {
        private let lock = NSLock()
        private let fallback = PreviewGoatCoreClient()
        private var currentSnapshot: WorkspaceSnapshot
        private var prRequests: [String] = []

        init(snapshot: WorkspaceSnapshot) {
            self.currentSnapshot = snapshot
        }

        func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol {
            fallback
        }

        var readyForwardingTarget: (any GoatCoreClientProtocol)? {
            fallback
        }

        func setSnapshot(_ next: WorkspaceSnapshot) {
            lock.withLock { currentSnapshot = next }
        }

        var recordedPRRequests: [String] {
            lock.withLock { prRequests }
        }

        func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
            lock.withLock { currentSnapshot }
        }

        func selectMachine(id: String) async throws -> WorkspaceSnapshot {
            lock.withLock { currentSnapshot }
        }

        func loadThreadLinkedPullRequests(thread: GoatThreadRef) async throws -> [ThreadLinkedPullRequestRecord] {
            lock.withLock { prRequests.append(thread.threadId) }
            return []
        }
    }

    private final class FleetSubscribeSpyBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _subscriptions: [(socketID: String, envID: String, topic: String, paramsJSON: String?, cursor: String?)] = []
        private var _sentRawTexts: [(socketID: String, text: String)] = []

        var subscriptions: [(socketID: String, envID: String, topic: String, paramsJSON: String?, cursor: String?)] {
            lock.withLock { _subscriptions }
        }

        var sentRawTexts: [(socketID: String, text: String)] {
            lock.withLock { _sentRawTexts }
        }

        func clearRecorded() {
            lock.withLock {
                _subscriptions.removeAll()
                _sentRawTexts.removeAll()
            }
        }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws {
            try inner.openManagedSocket(environmentID: environmentID, request: request)
        }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws {
            lock.withLock { _sentRawTexts.append((socketID, text)) }
            try inner.sendRawText(socketID: socketID, text: text)
        }
        func sendRpcRequest(
            socketID: String, environmentID: String, method: String,
            paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?
        ) throws -> String {
            try inner.sendRpcRequest(
                socketID: socketID, environmentID: environmentID, method: method,
                paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs
            )
        }
        func cancelRpcRequest(requestID: String) { inner.cancelRpcRequest(requestID: requestID) }
        func subscribeTopic(
            socketID: String, environmentID: String, topic: String,
            paramsJSON: String?, cursor: String?
        ) throws {
            lock.withLock { _subscriptions.append((socketID, environmentID, topic, paramsJSON, cursor)) }
            try inner.subscribeTopic(
                socketID: socketID, environmentID: environmentID, topic: topic,
                paramsJSON: paramsJSON, cursor: cursor
            )
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord {
            try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64)
        }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] {
            try inner.queryShellCards(environmentID: environmentID, limit: limit)
        }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] {
            try inner.listActivityItems(environmentID: environmentID)
        }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? {
            inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID)
        }
        func enqueueOutbox(
            entryID: String, clientRequestID: String, environmentID: String,
            scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]
        ) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(
                entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID,
                scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths
            )
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] {
            try inner.listOutbox(environmentID: environmentID, scopeID: scopeID)
        }
        func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }
        func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
            try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs)
        }
        func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
        func trimMemory() -> NativeTrimReport { inner.trimMemory() }
        func compiledRelays() -> [String] { inner.compiledRelays() }
        func shellSummary() -> NativeShellSummaryRecord? { inner.shellSummary() }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) {
            inner.setInboundFrameHandler(handler)
        }
        func setSocketCloseDetailHandler(_ handler: (@Sendable (String, String, UInt16, String, String?) -> Void)?) {
            inner.setSocketCloseDetailHandler(handler)
        }
    }

    private func makeLargeWorkspaceSnapshot(
        threadCount: Int,
        mutatedIndex: Int? = nil,
        mutatedPreview: String? = nil,
        mutatedTitle: String? = nil
    ) -> WorkspaceSnapshot {
        let machine = MachineSummary(
            id: "env-studio",
            name: "Mac Studio",
            transportLabel: "pen_relay",
            status: .online,
            activeThreadCount: threadCount,
            routeKind: .penRelay,
            hostAddress: "100.64.0.10"
        )
        let baseDate = Date(timeIntervalSince1970: 1_766_000_000)
        var threads: [ThreadSummary] = []
        threads.reserveCapacity(threadCount)
        for idx in 0..<threadCount {
            let isMutated = (idx == mutatedIndex)
            threads.append(
                ThreadSummary(
                    id: "env-studio::t-\(idx)",
                    title: (isMutated ? mutatedTitle : nil) ?? "Thread \(idx)",
                    projectName: "goat",
                    machineName: "Mac Studio",
                    previewText: (isMutated ? mutatedPreview : nil) ?? "Preview \(idx)",
                    runState: .idle,
                    unreadCount: 0,
                    isPinned: idx == 0,
                    isArchived: false,
                    isOwnedAgent: false,
                    machineID: "env-studio",
                    status: .ready,
                    projectID: "proj-goat",
                    projectTitle: "goat",
                    updatedAt: baseDate.addingTimeInterval(Double(-idx))
                )
            )
        }
        return WorkspaceSnapshot(
            accountInitials: "G2",
            activeMachine: machine,
            machines: [machine],
            bots: [],
            threads: threads,
            inboxItems: [],
            librarySections: []
        )
    }

    private func makeBootstrap(
        cacheDir: URL,
        keychain: InMemoryKeychainForRealHub,
        bridge: FakeNativeClientBridge
    ) -> GoatAppBootstrap {
        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        return GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: gate,
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: keychain,
            cacheDirectoryOverride: cacheDir,
            bridgeFactory: { _, _, _ in bridge }
        )
    }

    private final class NoopBackgroundTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
        func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
        func end(_ taskID: Int) {}
    }

    // MARK: - B18-PERF-01: Unified Canonical Hot-Shell Store Across Bootstrap, RootView & WorkspaceViewModel

    @MainActor
    func testB18Perf01_BootstrapWriterAndWorkspaceReaderShareCanonicalURLAndHydrateOnSecondColdLaunch() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-b18-hotshell-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        // 1. Canonical URL must match Application Support/goat-conversation-cache/goat-native-hot-shell.v1.json
        let defaultLiveURL = NativeHotShellSnapshotStore.liveDefault(bundleIdentifier: "si.goat.mobile.test").storageFileURL
        let canonicalURL = NativeHotShellSnapshotStore.canonicalFileURL(bundleIdentifier: "si.goat.mobile.test")
        XCTAssertEqual(defaultLiveURL, canonicalURL)
        XCTAssertEqual(canonicalURL.lastPathComponent, NativeHotShellSnapshotStore.canonicalFileName)
        XCTAssertTrue(
            canonicalURL.path.contains("goat-conversation-cache"),
            "Canonical hot-shell path must align with GoatAppBootstrap's Application Support/goat-conversation-cache directory, got \(canonicalURL.path)"
        )

        // 2. Launch 1: GoatAppBootstrap writes a hot-shell snapshot via its resolved LiveGoatCoreClient.
        let keychain = InMemoryKeychainForRealHub()
        let pairedStore = NativePairedMachineStore(
            backend: keychain,
            accessGroup: GoatAppIdentity.preview.keychainAccessGroup
        )
        pairedStore.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-studio",
                nodeID: "node-studio",
                displayName: "Mac Studio",
                remoteNoisePubB64: Data(repeating: 0x11, count: 32).base64EncodedString(),
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "100.64.0.10",
                routeKindRaw: "pen_relay"
            ),
        ])

        let bridge1 = FakeNativeClientBridge()
        let bootstrap1 = makeBootstrap(cacheDir: tempDir, keychain: keychain, bridge: bridge1)
        _ = await bootstrap1.awaitCutoverMigration(waitForUnlock: false)
        let resolved1 = bootstrap1.resolveLiveClientPostCutover()
        let live1 = try XCTUnwrap(resolved1 as? LiveGoatCoreClient)

        XCTAssertEqual(
            bootstrap1.hotShellStore.storageFileURL,
            live1.hotShellStore.storageFileURL,
            "Bootstrap and LiveGoatCoreClient must share the exact same canonical hot-shell file URL"
        )
        XCTAssertEqual(
            bootstrap1.cutoverGate.hotShellStore?.storageFileURL,
            live1.hotShellStore.storageFileURL,
            "BootstrapCutoverGate must expose the exact same hotShellStore to GoatAppRootView"
        )

        let seededSnapshot = makeLargeWorkspaceSnapshot(threadCount: 5)
        let hotShell = NativeHotShellSnapshot.build(from: seededSnapshot)
        live1.hotShellStore.writeSync(hotShell)
        XCTAssertTrue(
            FileManager.default.fileExists(atPath: try XCTUnwrap(live1.hotShellStore.storageFileURL?.path)),
            "Hot-shell file must be persisted on disk"
        )

        // 3. Launch 2 (fresh cold process): new GoatAppBootstrap + GoatAppRootView workspace factory
        //    WITHOUT passing an explicit hotShellStore override — must read the exact canonical store
        //    and hydrate `didHydrateFromHotShell == true` immediately BEFORE sockets connect!
        let bridge2 = FakeNativeClientBridge()
        let bootstrap2 = makeBootstrap(cacheDir: tempDir, keychain: keychain, bridge: bridge2)
        let vm = GoatAppRootView.makeWorkspaceViewModel(
            client: bootstrap2.coreClient,
            identity: bootstrap2.identity,
            protectedDataGate: bootstrap2.protectedDataGate,
            cutoverGate: bootstrap2.cutoverGate
        )
        await vm.waitForHotShellHydrationForTesting()

        XCTAssertEqual(vm.coldStartHotShellFileURLForTesting, bootstrap2.hotShellStore.storageFileURL)
        XCTAssertTrue(vm.didHydrateFromHotShell, "Second cold launch must hydrate from persisted hot-shell cache")
        XCTAssertEqual(vm.loadPhase, .loaded)
        XCTAssertEqual(vm.threads.count, 5, "Cached thread list must paint immediately on Frame 0/1 before sockets connect")
        XCTAssertEqual(vm.threads.first?.title, "Thread 0")
    }

    // MARK: - B18-PERF-05: Kill Triple O(9,639) MainActor Diff & Title Dict Rebuild

    @MainActor
    func testB18Perf05_IdenticalAndStreaming10kSnapshotsAvoidMainActorDiffAndTitleRebuild() async {
        let initial = makeLargeWorkspaceSnapshot(threadCount: 10_000)
        let client = StubSnapshotClient(snapshot: initial)
        let vm = WorkspaceViewModel(
            client: client,
            hotShellStore: .inMemory(),
            deferHotShellHydration: false
        )

        await vm.refresh()
        XCTAssertEqual(vm.threads.count, 10_000)
        XCTAssertEqual(vm.threadTitle(forID: "env-studio::t-0"), "Thread 0")
        XCTAssertEqual(vm.threadTitle(forID: "env-studio::t-9999"), "Thread 9999")
        XCTAssertEqual(vm.perfSnapshotApplyCount, 1)
        XCTAssertEqual(vm.perfMainActorThreadEqualityChecks, 0, "Initial apply must not run O(N) MainActor thread equality")
        XCTAssertEqual(vm.perfTitleIndexFullRebuilds, 0, "Title dictionary build must happen off MainActor, never rebuilding 10k entries on MainActor")

        // 1. Repeated identical 10,000-thread refreshes: O(1) CoW pointer identity skip!
        for _ in 0..<5 {
            await vm.refresh()
        }
        XCTAssertEqual(vm.perfSnapshotApplyCount, 1, "Identical snapshots must skip apply")
        XCTAssertEqual(vm.perfSnapshotSkippedIdenticalCount, 5)
        XCTAssertEqual(vm.perfMainActorThreadEqualityChecks, 0, "Identical refreshes must do O(1) check, zero MainActor thread diffs")
        XCTAssertEqual(vm.perfTitleIndexFullRebuilds, 0)

        // 2. Streaming preview update on 1 thread out of 10,000 (title UNCHANGED):
        //    must apply threads update WITHOUT rebuilding threadTitlesByID!
        let previewUpdated = makeLargeWorkspaceSnapshot(
            threadCount: 10_000,
            mutatedIndex: 42,
            mutatedPreview: "Streaming token delta..."
        )
        client.setSnapshot(previewUpdated)
        await vm.refresh()
        XCTAssertEqual(vm.perfSnapshotApplyCount, 2)
        XCTAssertEqual(vm.threads[42].previewText, "Streaming token delta...")
        XCTAssertEqual(vm.perfMainActorThreadEqualityChecks, 0)
        XCTAssertEqual(vm.perfTitleIndexFullRebuilds, 0)
        XCTAssertEqual(vm.perfTitleIndexIncrementalUpdates, 0, "Preview-only streaming tick must not touch threadTitlesByID at all")

        // 3. Single title rename out of 10,000 threads: incremental O(1) title update, NOT full 10k rebuild!
        let titleRenamed = makeLargeWorkspaceSnapshot(
            threadCount: 10_000,
            mutatedIndex: 42,
            mutatedPreview: "Streaming token delta...",
            mutatedTitle: "Renamed Thread 42"
        )
        client.setSnapshot(titleRenamed)
        await vm.refresh()
        XCTAssertEqual(vm.threadTitle(forID: "env-studio::t-42"), "Renamed Thread 42")
        XCTAssertEqual(vm.perfMainActorThreadEqualityChecks, 0)
        XCTAssertEqual(vm.perfTitleIndexFullRebuilds, 0)
        XCTAssertEqual(vm.perfTitleIndexIncrementalUpdates, 1, "Single title change must apply incremental delta instead of rebuilding 10,000 entries")

        // 4. Deleting a thread removes its stale entry from threadTitlesByID incrementally.
        let shrunk = makeLargeWorkspaceSnapshot(threadCount: 9_999)
        client.setSnapshot(shrunk)
        await vm.refresh()
        XCTAssertNil(vm.threadTitle(forID: "env-studio::t-9999"))
        XCTAssertEqual(vm.threadTitle(forID: "env-studio::t-0"), "Thread 0")
        XCTAssertEqual(vm.perfTitleIndexFullRebuilds, 0)

        // 5. Duplicate thread IDs preserve exact last-wins dictionary semantics (C-Gate R1 #9).
        let baseMachine = initial.activeMachine!
        let dupThreads = [
            ThreadSummary(
                id: "env-studio::dup", title: "First Duplicate", projectName: "goat", machineName: "Mac Studio",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, isArchived: false,
                isOwnedAgent: false, machineID: "env-studio", status: .ready, projectID: "proj-goat",
                projectTitle: "goat", updatedAt: nil
            ),
            ThreadSummary(
                id: "env-studio::dup", title: "Last Winner", projectName: "goat", machineName: "Mac Studio",
                previewText: "", runState: .idle, unreadCount: 0, isPinned: false, isArchived: false,
                isOwnedAgent: false, machineID: "env-studio", status: .ready, projectID: "proj-goat",
                projectTitle: "goat", updatedAt: nil
            ),
        ]
        client.setSnapshot(WorkspaceSnapshot(
            accountInitials: "G2", activeMachine: baseMachine, machines: [baseMachine],
            bots: [], threads: dupThreads, inboxItems: [], librarySections: []
        ))
        await vm.refresh()
        XCTAssertEqual(vm.threadTitle(forID: "env-studio::dup"), "Last Winner")
    }

    @MainActor
    func testB18Perf07_GateDeinitCancelsIdleTimerAndReleasesCleanly() async throws {
        var gate: ColdStartCriticalPathGate? = ColdStartCriticalPathGate(idleDelayNanoseconds: 10_000_000_000)
        weak let weakGate = gate
        gate?.markFirstFrameRendered()
        XCTAssertTrue(gate?.isFirstFrameReady == true)
        XCTAssertFalse(gate?.isDeferredWorkReleased == true)
        gate = nil
        await Task.yield()
        XCTAssertNil(weakGate, "Gate must deallocate cleanly and cancel its pending idle timer in deinit")
    }

    @MainActor
    func testB18Perf08_CleanCacheFirstFrameBeforeLazyResolveStillZeroesBotGrace() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-b18-clean-botgrace-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let keychain = InMemoryKeychainForRealHub()
        let bootstrap = makeBootstrap(cacheDir: tempDir, keychain: keychain, bridge: FakeNativeClientBridge())
        let vm = GoatAppRootView.makeWorkspaceViewModel(
            client: bootstrap.coreClient,
            identity: bootstrap.identity,
            protectedDataGate: bootstrap.protectedDataGate,
            cutoverGate: bootstrap.cutoverGate
        )
        // First frame paints BEFORE cutover / DeferredLiveGoatCoreClient resolves LiveGoatCoreClient.
        vm.markColdStartFirstFrameRendered()
        XCTAssertTrue(bootstrap.cutoverGate.isFirstFrameReadySync)

        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        let live = try XCTUnwrap(bootstrap.resolveLiveClientPostCutover() as? LiveGoatCoreClient)
        XCTAssertEqual(
            live.botHydrationGraceNanoseconds,
            0,
            "Clean-cache first launch with firstFrameReady before lazy resolve must still set botHydrationGraceNanoseconds = 0"
        )
    }

    @MainActor
    func testB18Perf07_FirstFrameIdleDelayReleasesDeferredPRRPCsAndCancellationIsSafe() async throws {
        let client = StubSnapshotClient(snapshot: makeLargeWorkspaceSnapshot(threadCount: 2))
        let vm = WorkspaceViewModel(
            client: client,
            hotShellStore: .inMemory(),
            deferHotShellHydration: false
        )
        vm.coldStartGate.configureIdleDelayNanoseconds(30_000_000) // 30ms deterministic idle window

        let refCancelled = GoatThreadRef(environmentId: "env-studio", threadId: "env-studio::t-cancel")
        let cancelTask = Task {
            try await vm.loadThreadLinkedPullRequestsDeferred(thread: refCancelled)
        }
        await Task.yield()
        cancelTask.cancel()
        do {
            _ = try await cancelTask.value
            XCTFail("Cancelled deferred PR request must throw CancellationError")
        } catch is CancellationError {
            // expected
        }
        XCTAssertTrue(client.recordedPRRequests.isEmpty)

        let refLive = GoatThreadRef(environmentId: "env-studio", threadId: "env-studio::t-1")
        let liveTask = Task {
            try await vm.loadThreadLinkedPullRequestsDeferred(thread: refLive)
        }
        vm.markColdStartFirstFrameRendered()
        _ = try await liveTask.value
        XCTAssertEqual(client.recordedPRRequests, ["env-studio::t-1"])
        XCTAssertTrue(vm.coldStartGate.isDeferredWorkReleased)
    }

    // MARK: - B18-PERF-07 & B18-PERF-08: Cold-Start Deferrals & Zero 250ms Bot Grace Stall

    @MainActor
    func testB18Perf07_DeferredPRRPCsWaitUntilFirstFrameOrUserInteraction() async throws {
        let initial = makeLargeWorkspaceSnapshot(threadCount: 3)
        let client = StubSnapshotClient(snapshot: initial)
        let vm = WorkspaceViewModel(
            client: client,
            hotShellStore: .inMemory(),
            deferHotShellHydration: false
        )
        vm.coldStartGate.configureIdleDelayNanoseconds(5_000_000_000) // 5s idle fallback so test controls release deterministically

        let ref = GoatThreadRef(environmentId: "env-studio", threadId: "env-studio::t-0")
        let deferredTask = Task {
            try await vm.loadThreadLinkedPullRequestsDeferred(thread: ref)
        }

        // Yield cooperatively — while still cold-starting (before first frame / user interaction), PR RPC must NOT fire eagerly!
        for _ in 0..<4 { await Task.yield() }
        XCTAssertTrue(client.recordedPRRequests.isEmpty, "Eager PR RPC must be deferred off cold-start critical path")

        // User interaction immediately releases deferred cold-start RPCs.
        vm.markColdStartUserInteraction()
        _ = try await deferredTask.value
        XCTAssertEqual(client.recordedPRRequests, ["env-studio::t-0"])
    }

    @MainActor
    func testB18Perf08_WarmCachedStateAndFirstFrameEliminate250msBotHydrationGraceStall() async throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-b18-botgrace-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let store = NativeHotShellSnapshotStore.liveDefault(
            bundleIdentifier: "si.goat.mobile.test",
            directoryOverride: tempDir
        )
        store.writeSync(NativeHotShellSnapshot.build(from: makeLargeWorkspaceSnapshot(threadCount: 2)))

        let keychain = InMemoryKeychainForRealHub()
        let bootstrap = makeBootstrap(cacheDir: tempDir, keychain: keychain, bridge: FakeNativeClientBridge())
        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        let live = try XCTUnwrap(bootstrap.resolveLiveClientPostCutover() as? LiveGoatCoreClient)

        XCTAssertEqual(
            live.botHydrationGraceNanoseconds,
            0,
            "Warm cached hot-shell state must eliminate the 250ms botHydrationGraceNanoseconds cold-start stall"
        )

        // Also verify fresh cold client drops grace to 0 once first frame paints.
        let freshClient = LiveGoatCoreClient(
            bridge: FakeNativeClientBridge(),
            identity: .preview,
            machineStore: NativePairedMachineStore(backend: InMemoryKeychainForRealHub()),
            enableNetworkMonitor: false,
            hotShellStore: .inMemory()
        )
        freshClient.applyColdStartBotHydrationTuning(hasCachedState: false, firstFrameReady: true)
        XCTAssertEqual(
            freshClient.botHydrationGraceNanoseconds,
            0,
            "Once fast first frame is ready, botHydrationGraceNanoseconds must be 0"
        )
    }

    // MARK: - B18-ILP-02: #6417 `fleet_thread_pages/1` Negotiation & `card_page` Frame Projection

    func testB18ILP02_FleetThreadPagesCapabilityNegotiationAndCardPageProjection() throws {
        let spy = FleetSubscribeSpyBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-hub",
                nodeID: "node-hub",
                displayName: "Hub Mac",
                remoteNoisePubB64: Data(repeating: 0x33, count: 32).base64EncodedString(),
                relays: ["https://relay.example"],
                direct: [],
                hostAddress: "100.64.0.10",
                routeKindRaw: "pen_relay"
            ),
        ])
        let client = LiveGoatCoreClient(
            bridge: spy,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: .inMemory(),
            cardCursorStore: .inMemory()
        )

        // 1. Before negotiation, fleet_thread_pages/1 is NOT supported and fleet list request declines without sending a frame.
        XCTAssertFalse(client.supportsFleetThreadPages(for: "env-hub"))
        spy.clearRecorded()
        let declined = client.requestFleetThreadListPage(
            environmentID: "env-hub",
            query: LiveFleetThreadListQuery(nodeID: "machine-100", limit: 50)
        )
        XCTAssertNil(declined, "Must refuse fleet list request without sending frames when host does not advertise fleet_thread_pages/1")
        XCTAssertTrue(spy.subscriptions.isEmpty)

        // 2. Receive phone_hello advertising fleet_thread_pages/1, launch_pages/1, launch_pages/2.
        let helloJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello",
            "environmentId": "env-hub",
            "label": "Hub Mac",
            "hello": [
                "capabilities": [
                    "push/1",
                    "launch_pages/1",
                    "launch_pages/2",
                    "fleet_thread_pages/1",
                ],
            ],
        ])
        client.frames.handleInboundFrame(
            environmentID: "env-hub",
            socketID: "sock-hub",
            rawJSON: helloJSON,
            machineNameLookup: { $0 }
        )

        XCTAssertTrue(client.supportsFleetThreadPages(for: "env-hub"))
        XCTAssertTrue(client.frames.fleetPages.supportsLaunchPages(for: "env-hub"))
        XCTAssertTrue(client.frames.fleetPages.supportsCrossMachineLaunchPages(for: "env-hub"))

        // Initial subscribe_cards with launch_pages/2 negotiated includes crossMachineLaunchChildren: true.
        let subCards = spy.subscriptions.first(where: { $0.topic == "subscribe_cards" })
        let subParams = subCards?.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)
        let projectPage = subParams?["projectPage"] as? [String: Any]
        XCTAssertEqual(projectPage?["crossMachineLaunchChildren"] as? Bool, true)

        // 3. Receive `card_page` frame with project page, launch child page, and fleet list page (with omittedCount).
        let cardPageJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_page",
            "subId": "sub-1",
            "pages": [
                [
                    "projectId": "proj-alpha",
                    "nodeId": "machine-2",
                    "before": "cursor-proj-1",
                    "totalCount": 35,
                    "remaining": 15,
                    "omittedCount": 4,
                ],
                [
                    "projectId": NSNull(),
                    "parentThreadId": "launcher-1",
                    "before": "cursor-launch-1",
                    "totalCount": 120,
                    "remaining": 110,
                ],
                [
                    "projectId": NSNull(),
                    "nodeId": "machine-100",
                    "before": "cursor-list-1",
                    "totalCount": 200,
                    "remaining": 150,
                    "omittedCount": 12,
                ],
            ],
        ])
        client.frames.handleInboundFrame(
            environmentID: "env-hub",
            socketID: "sock-hub",
            rawJSON: cardPageJSON,
            machineNameLookup: { $0 }
        )

        XCTAssertTrue(client.frames.fleetPages.isPagingReady(for: "env-hub"))
        XCTAssertTrue(client.frames.fleetPages.hasPartialCoverage(for: "env-hub"))
        let projectPages = client.frames.fleetPages.projectPages(for: "env-hub")
        XCTAssertEqual(projectPages.count, 1)
        XCTAssertEqual(projectPages.first?.projectID, "proj-alpha")
        XCTAssertEqual(projectPages.first?.nodeID, "machine-2")
        XCTAssertEqual(projectPages.first?.before, "cursor-proj-1")
        XCTAssertEqual(projectPages.first?.remaining, 15)
        XCTAssertEqual(projectPages.first?.omittedCount, 4)

        let launchPages = client.frames.fleetPages.launchPages(for: "env-hub")
        XCTAssertEqual(launchPages.count, 1)
        XCTAssertEqual(launchPages.first?.parentThreadID, "launcher-1")
        XCTAssertEqual(launchPages.first?.totalCount, 120)
        XCTAssertEqual(launchPages.first?.remaining, 110)

        let listPage = client.frames.fleetPages.fleetListPage(for: "env-hub", nodeID: "machine-100")
        XCTAssertEqual(listPage?.before, "cursor-list-1")
        XCTAssertEqual(listPage?.totalCount, 200)
        XCTAssertEqual(listPage?.remaining, 150)
        XCTAssertEqual(listPage?.omittedCount, 12)

        // 4. Requesting a fleet list page dispatches a raw `subscribe_cards` frame via `bridge.sendRawText`
        //    (NOT `bridge.subscribeTopic`, which rejects `subId` in Rust and leaks permanent replay state).
        spy.clearRecorded()
        let sentSubID = try XCTUnwrap(client.requestFleetThreadListPage(
            environmentID: "env-hub",
            query: LiveFleetThreadListQuery(
                nodeID: "machine-100",
                status: "needs_you",
                query: "deploy",
                sort: "updated_at",
                limit: 50,
                before: "cursor-list-1"
            )
        ))
        XCTAssertTrue(spy.subscriptions.isEmpty, "One-shot fleet list read must NOT use permanent bridge.subscribeTopic")
        let rawListFrame = try XCTUnwrap(spy.sentRawTexts.last)
        let listFrameObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(rawListFrame.text))
        XCTAssertEqual(listFrameObj["type"] as? String, "subscribe_cards")
        XCTAssertEqual(listFrameObj["subId"] as? String, sentSubID)
        XCTAssertTrue(listFrameObj["after"] is NSNull)
        XCTAssertEqual(listFrameObj["includeRemote"] as? Bool, true)
        let listPageReq = try XCTUnwrap(listFrameObj["projectPage"] as? [String: Any])
        XCTAssertEqual(listPageReq["kind"] as? String, "list")
        XCTAssertEqual(listPageReq["nodeId"] as? String, "machine-100")
        XCTAssertEqual(listPageReq["status"] as? String, "needs_you")
        XCTAssertEqual(listPageReq["query"] as? String, "deploy")
        XCTAssertEqual(listPageReq["limit"] as? Int, 50)
        XCTAssertEqual(listPageReq["before"] as? String, "cursor-list-1")
        XCTAssertEqual(client.frames.fleetPages.activeOneShotReadCount(for: "env-hub"), 1)

        // 4b. Empty one-shot `card_page` reply completes the one-shot read, sends `unsubscribe`, and
        //     NEVER wipes existing live project/launch pages (C-Gate R1 #1 & #5).
        spy.clearRecorded()
        let emptyOneShotReply = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_page",
            "subId": sentSubID,
            "pages": [],
        ])
        client.frames.handleInboundFrame(
            environmentID: "env-hub",
            socketID: "sock-hub",
            rawJSON: emptyOneShotReply,
            machineNameLookup: { $0 }
        )
        XCTAssertEqual(client.frames.fleetPages.activeOneShotReadCount(for: "env-hub"), 0)
        XCTAssertEqual(client.frames.fleetPages.projectPages(for: "env-hub").count, 1, "Empty one-shot reply must preserve live project pages")
        XCTAssertEqual(client.frames.fleetPages.launchPages(for: "env-hub").count, 1, "Empty one-shot reply must preserve live launch pages")
        let unsubRaw = try XCTUnwrap(spy.sentRawTexts.last)
        let unsubObj = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(unsubRaw.text))
        XCTAssertEqual(unsubObj["type"] as? String, "unsubscribe")
        XCTAssertEqual(unsubObj["subId"] as? String, sentSubID)

        // 4c. `cards_caught_up` arriving while partial coverage is active must NOT persist a full-sync cursor (C-Gate R1 #5).
        let caughtUpJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "cards_caught_up",
            "cursor": ["epoch": "e-partial", "cardSeq": 99],
            "delta": false,
        ])
        client.frames.handleInboundFrame(
            environmentID: "env-hub",
            socketID: "sock-hub",
            rawJSON: caughtUpJSON,
            machineNameLookup: { $0 }
        )
        XCTAssertNil(
            client.frames.cardCursorStore.cursor(for: "env-hub"),
            "Partial card_page coverage must prevent cards_caught_up from persisting a full-sync cursor"
        )

        // 5. Scoped remote `cards_reset` clears only that remote node's pages while preserving local pages.
        let scopedResetJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "cards_reset",
            "machine": ["nodeId": "machine-2"],
        ])
        client.frames.handleInboundFrame(
            environmentID: "env-hub",
            socketID: "sock-hub",
            rawJSON: scopedResetJSON,
            machineNameLookup: { $0 }
        )
        XCTAssertTrue(client.frames.fleetPages.projectPages(for: "env-hub").isEmpty)
        XCTAssertEqual(client.frames.fleetPages.launchPages(for: "env-hub").count, 1)

        // 6. Explicit `host_status` with `fleetThreadPages: false` revokes capability cleanly.
        let statusOffJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "host_status",
            "fleetThreadPages": false,
        ])
        client.frames.handleInboundFrame(
            environmentID: "env-hub",
            socketID: "sock-hub",
            rawJSON: statusOffJSON,
            machineNameLookup: { $0 }
        )
        XCTAssertFalse(client.supportsFleetThreadPages(for: "env-hub"))

        // 7. A `phone_hello` after the wait for it is over upgrades `crossMachineLaunchChildren` via raw
        //    `sendRawText` (no duplicate `bridge.subscribeTopic` / Rust replay entry), and stale frames from the
        //    superseded earlier `subId` are ignored and lazily unsubscribed (C-Gate R2 #1).
        let spy2 = FleetSubscribeSpyBridge()
        let client2 = LiveGoatCoreClient(
            bridge: spy2,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: .inMemory(),
            cardCursorStore: .inMemory()
        )
        spy2.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-hub", socketID: "sock-early", state: "connected", detail: nil)],
            hasMore: false
        ))
        let drained = expectation(description: "drain")
        Task {
            await client2.waitForDrainIdle()
            drained.fulfill()
        }
        wait(for: [drained], timeout: 2.0)
        XCTAssertTrue(client2.sendHeldFirstCards(environmentID: "env-hub", socketID: "sock-early"), "what the end of the wait does")
        spy2.clearRecorded()
        client2.frames.handleInboundFrame(
            environmentID: "env-hub",
            socketID: "sock-early",
            rawJSON: helloJSON,
            machineNameLookup: { $0 }
        )
        XCTAssertTrue(spy2.subscriptions.isEmpty, "Post-hello cross-machine upgrade must not add a second bridge.subscribeTopic")
        let upgradedRaw = try XCTUnwrap(spy2.sentRawTexts.last(where: { $0.text.contains("crossMachineLaunchChildren") }))
        let upgradedFrame = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(upgradedRaw.text))
        XCTAssertEqual(upgradedFrame["type"] as? String, "subscribe_cards")
        let upgradedPage = try XCTUnwrap(upgradedFrame["projectPage"] as? [String: Any])
        XCTAssertEqual(upgradedPage["crossMachineLaunchChildren"] as? Bool, true)

        // Stale frame arriving on superseded earlier subId is ignored and lazily unsubscribed once.
        spy2.clearRecorded()
        let staleCardJSON = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_changed",
            "subId": "old-sub-0",
            "card": ["id": "stale-thr", "title": "Stale Duplicate", "status": "idle"],
        ])
        client2.frames.handleInboundFrame(
            environmentID: "env-hub",
            socketID: "sock-early",
            rawJSON: staleCardJSON,
            machineNameLookup: { $0 }
        )
        XCTAssertTrue(client2.frames.liveThreads(environmentID: "env-hub").isEmpty, "Stale subId card must be ignored")
        let staleUnsub = try XCTUnwrap(spy2.sentRawTexts.last.flatMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) })
        XCTAssertEqual(staleUnsub["type"] as? String, "unsubscribe")
        XCTAssertEqual(staleUnsub["subId"] as? String, "old-sub-0")

        // 8. One-shot fleet list page with remaining > 0 does NOT wipe live CardCursor, and malformed/invalid
        //    `card_page` entries (terminal with cursor, bool/fractional counts, all-invalid frame) never wipe live pages (C-Gate R2 #2 & #3).
        let cursorSpy = FleetSubscribeSpyBridge()
        let client3 = LiveGoatCoreClient(
            bridge: cursorSpy,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false,
            hotShellStore: .inMemory(),
            cardCursorStore: .inMemory()
        )
        client3.frames.handleInboundFrame(
            environmentID: "env-hub",
            socketID: "sock-c3",
            rawJSON: helloJSON,
            machineNameLookup: { $0 }
        )
        // Live page is complete (remaining == 0, before == null) -> cards_caught_up persists cursor cleanly.
        let completeLivePage = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_page",
            "subId": "sub-live",
            "pages": [[
                "projectId": "proj-complete",
                "before": NSNull(),
                "totalCount": 5,
                "remaining": 0,
            ]],
        ])
        client3.frames.handleInboundFrame(environmentID: "env-hub", socketID: "sock-c3", rawJSON: completeLivePage, machineNameLookup: { $0 })
        let fullCaughtUp = LiveGoatCoreClientProjections.encodeJSON([
            "type": "cards_caught_up",
            "cursor": ["epoch": "e-full", "cardSeq": 42],
            "delta": false,
        ])
        client3.frames.handleInboundFrame(environmentID: "env-hub", socketID: "sock-c3", rawJSON: fullCaughtUp, machineNameLookup: { $0 })
        XCTAssertNotNil(client3.frames.cardCursorStore.cursor(for: "env-hub"))

        // One-shot fleet list page with remaining > 0 must NOT invalidate the live CardCursor!
        let oneShotSub = try XCTUnwrap(client3.requestFleetThreadListPage(
            environmentID: "env-hub",
            query: LiveFleetThreadListQuery(nodeID: "machine-100", limit: 50)
        ))
        let oneShotReply = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_page",
            "subId": oneShotSub,
            "pages": [[
                "projectId": NSNull(),
                "nodeId": "machine-100",
                "before": "cur-next",
                "totalCount": 200,
                "remaining": 150,
            ]],
        ])
        client3.frames.handleInboundFrame(environmentID: "env-hub", socketID: "sock-c3", rawJSON: oneShotReply, machineNameLookup: { $0 })
        XCTAssertFalse(client3.frames.fleetPages.hasPartialCoverage(for: "env-hub"), "One-shot fleet list must not mark live coverage partial")
        XCTAssertNotNil(client3.frames.cardCursorStore.cursor(for: "env-hub"), "One-shot fleet list must not clear live CardCursor")

        // All-invalid `card_page` frame (terminal page with non-null cursor, Bool count, fractional count) must be rejected without wiping live pages!
        let allInvalidFrame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "card_page",
            "subId": "sub-live",
            "pages": [
                ["projectId": "proj-bad-term", "before": "stale-cursor", "totalCount": 5, "remaining": 0],
                ["projectId": "proj-bad-bool", "before": NSNull(), "totalCount": true, "remaining": 0],
                ["projectId": "proj-bad-frac", "before": NSNull(), "totalCount": 5.5, "remaining": 0],
            ],
        ])
        client3.frames.handleInboundFrame(environmentID: "env-hub", socketID: "sock-c3", rawJSON: allInvalidFrame, machineNameLookup: { $0 })
        XCTAssertEqual(
            client3.frames.fleetPages.projectPages(for: "env-hub").map(\.projectID),
            ["proj-complete"],
            "All-invalid card_page frame must not wipe valid live project pages"
        )
    }

    // MARK: - B18-UX-01: #6373 Status-Bar `scrollsToTop = false` Policy

    @MainActor
    func testB18UX01_StatusBarScrollsToTopPolicyDisablesYankOnThreadAndBotFeedsOnly() {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry())

        // Root list tabs allow standard iOS status-bar scroll-to-top.
        navigator.selectTab(.threads)
        XCTAssertTrue(GoatStatusBarScrollPolicy.shouldAllowStatusBarScrollToTop(navigator: navigator))
        navigator.selectTab(.inbox)
        XCTAssertTrue(GoatStatusBarScrollPolicy.shouldAllowStatusBarScrollToTop(navigator: navigator))
        navigator.selectTab(.bots)
        XCTAssertTrue(GoatStatusBarScrollPolicy.shouldAllowStatusBarScrollToTop(navigator: navigator))

        // Pushing a Thread detail (bottom-anchored feed) disables status-bar scroll-to-top.
        navigator.path.append(.thread(.existing(GoatThreadRef(environmentId: "env-studio", threadId: "t-1"))))
        XCTAssertFalse(
            GoatStatusBarScrollPolicy.shouldAllowStatusBarScrollToTop(navigator: navigator),
            "Active Thread feed must set scrollsToTop = false so tapping status bar does not yank to oldest row"
        )

        // Popping back restores scroll-to-top on the list tab.
        navigator.popToWorkspace()
        XCTAssertTrue(GoatStatusBarScrollPolicy.shouldAllowStatusBarScrollToTop(navigator: navigator))

        // Pushing a GoatBot chat feed also disables status-bar scroll-to-top.
        navigator.path.append(.goatBot(botId: "bot-1", rosterEnvironmentId: "env-studio"))
        XCTAssertFalse(
            GoatStatusBarScrollPolicy.shouldAllowStatusBarScrollToTop(navigator: navigator),
            "Active GoatBot chat feed must set scrollsToTop = false"
        )

        // Returning to workspace and presenting a modal Thread route also disables status-bar scroll-to-top.
        navigator.popToWorkspace()
        XCTAssertTrue(GoatStatusBarScrollPolicy.shouldAllowStatusBarScrollToTop(navigator: navigator))
        navigator.presentations.append(
            GoatPresentedLayer(
                root: .thread(.existing(GoatThreadRef(environmentId: "env-studio", threadId: "t-modal")))
            )
        )
        XCTAssertFalse(
            GoatStatusBarScrollPolicy.shouldAllowStatusBarScrollToTop(navigator: navigator),
            "Modal Thread feed must also disable status-bar scroll-to-top"
        )
    }
}
