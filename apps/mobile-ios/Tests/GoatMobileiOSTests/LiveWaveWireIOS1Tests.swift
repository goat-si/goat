import Foundation
#if canImport(SwiftUI)
import SwiftUI
#endif
import XCTest
@testable import GoatMobileiOSCore

/// Focused verification suite for Wave-Wire-iOS-1 (`RS-1`, `RS-3`, `RS-5`):
/// 1. `RS-1`: `shellSummary()` wired to Rust `handle.shellCardsSummary()`, dead local
///    `ActiveMarkdownScope` / `nonAssistantStreamKeys` state machine deleted in favor of Rust
///    `activeMarkdownSnapshotForThread` + `VisibleThreadDelta.{streamKind, replace, machineNodeId}`,
///    and `conversationsDbPath` passed into `FfiLegacyImportSources`.
/// 2. `RS-3`: `directHintsPath(channel:)` wired into `FfiNativeClientConfig.directHintsPath`,
///    `PenHttpMedia` shares `handle.penTransport().directHintCache()`, and zero `< 64` socket-cap overrides.
/// 3. `RS-5`: `GoatAppBootstrap` `scenePhase` / `UIApplication` transitions route exclusively through
///    Rust `NativeClientHandle::{pauseWrites, quiesceAndClose, willEnterForeground, trimMemory}`.
final class LiveWaveWireIOS1Tests: XCTestCase {
    private final class NoOpTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
        func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
        func end(_ taskID: Int) {}
    }

    private final class LifecycleSpyBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _pauseWritesCalls = 0
        private var _quiesceCalls: [(generation: UInt64, deadlineMs: UInt32)] = []
        private var _willEnterForegroundCalls = 0
        private var _didBecomeActiveCalls = 0
        private var _trimMemoryCalls = 0
        private var _surfaces: [NativeClientSurface] = []

        var pauseWritesCalls: Int { lock.withLock { _pauseWritesCalls } }
        var quiesceCalls: [(generation: UInt64, deadlineMs: UInt32)] { lock.withLock { _quiesceCalls } }
        var willEnterForegroundCalls: Int { lock.withLock { _willEnterForegroundCalls } }
        var didBecomeActiveCalls: Int { lock.withLock { _didBecomeActiveCalls } }
        var trimMemoryCalls: Int { lock.withLock { _trimMemoryCalls } }
        var surfaces: [NativeClientSurface] { lock.withLock { _surfaces } }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) {
            lock.withLock { _surfaces.append(surface) }
            inner.setActiveSurface(surface)
        }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try inner.openManagedSocket(environmentID: environmentID, request: request) }
        func closeManagedSocket(socketID: String, reason: String) { inner.closeManagedSocket(socketID: socketID, reason: reason) }
        func sendRawText(socketID: String, text: String) throws { try inner.sendRawText(socketID: socketID, text: text) }
        func sendRpcRequest(socketID: String, environmentID: String, method: String, paramsJSON: String, clientRequestID: String?, timeoutMs: UInt64?) throws -> String {
            try inner.sendRpcRequest(socketID: socketID, environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: clientRequestID, timeoutMs: timeoutMs)
        }
        func subscribeTopic(socketID: String, environmentID: String, topic: String, paramsJSON: String?, cursor: String?) throws {
            try inner.subscribeTopic(socketID: socketID, environmentID: environmentID, topic: topic, paramsJSON: paramsJSON, cursor: cursor)
        }
        func newPhoneIdentity() throws -> PenPhoneIdentityRecord { try inner.newPhoneIdentity() }
        func phoneIdentity(fromNoiseKeyB64 noiseKeyB64: String) throws -> PenPhoneIdentityRecord { try inner.phoneIdentity(fromNoiseKeyB64: noiseKeyB64) }
        func pairOpen(request: PenPairingDialRequest) throws -> PenPairingOpenedRecord { try inner.pairOpen(request: request) }
        func pairHttp(handleID: String, method: String, path: String, bodyText: String?, timeoutMs: UInt32) throws -> PenPairingHttpResponse {
            try inner.pairHttp(handleID: handleID, method: method, path: path, bodyText: bodyText, timeoutMs: timeoutMs)
        }
        func pairClose(handleID: String) { inner.pairClose(handleID: handleID) }
        func queryShellCards(environmentID: String?, limit: UInt32) throws -> [NativeShellCardRecord] { try inner.queryShellCards(environmentID: environmentID, limit: limit) }
        func listActivityItems(environmentID: String?) throws -> [NativeActivityItemRecord] { try inner.listActivityItems(environmentID: environmentID) }
        func activeMarkdownSnapshot(environmentID: String, threadID: String) -> String? { inner.activeMarkdownSnapshot(environmentID: environmentID, threadID: threadID) }
        func enqueueOutbox(entryID: String, clientRequestID: String, environmentID: String, scopeID: String, kind: NativeOutboxKind, payloadJSON: String, attachmentPaths: [String]) throws -> NativeOutboxEntryRecord {
            try inner.enqueueOutbox(entryID: entryID, clientRequestID: clientRequestID, environmentID: environmentID, scopeID: scopeID, kind: kind, payloadJSON: payloadJSON, attachmentPaths: attachmentPaths)
        }
        func listOutbox(environmentID: String, scopeID: String) throws -> [NativeOutboxEntryRecord] { try inner.listOutbox(environmentID: environmentID, scopeID: scopeID) }
        func ackOutboxDelivered(clientRequestID: String) throws { try inner.ackOutboxDelivered(clientRequestID: clientRequestID) }
        func cancelOutbox(entryID: String) throws -> Bool { try inner.cancelOutbox(entryID: entryID) }
        func retryOutbox(entryID: String) throws -> Bool { try inner.retryOutbox(entryID: entryID) }

        func pauseWrites() -> NativeLifecycleReport {
            lock.withLock { _pauseWritesCalls += 1 }
            return NativeLifecycleReport(lifecycleGeneration: 1, openConnections: 1)
        }

        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport {
            lock.withLock { _quiesceCalls.append((generation, deadlineMs)) }
            return NativeQuiesceReport(totalOpenConnectionsAfter: 0, safeToSuspend: true)
        }

        func willEnterForeground() -> NativeLifecycleReport {
            lock.withLock { _willEnterForegroundCalls += 1 }
            return NativeLifecycleReport(lifecycleGeneration: 2, openConnections: 1)
        }

        func didBecomeActive() -> NativeLifecycleReport {
            lock.withLock { _didBecomeActiveCalls += 1 }
            return NativeLifecycleReport(lifecycleGeneration: 3, openConnections: 1)
        }

        func trimMemory() -> NativeTrimReport {
            lock.withLock { _trimMemoryCalls += 1 }
            return NativeTrimReport(freedBytes: 2_048)
        }
    }

    private func sourcesRoot() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)
    }

    // MARK: - RS-1: Hot Shell & VisibleThreadDelta

    func testRS1BuildShellSummaryAggregatesGlobalAndPerEnvironmentCounts() {
        let singleEnv = UniFFINativeClientBridge.buildShellSummary(
            total: 9,
            byStatus: [
                .init(key: "running", count: 2),
                .init(key: "needs_you", count: 1),
                .init(key: "needs_approval", count: 2),
                .init(key: "waiting", count: 1),
                .init(key: "archived", count: 2),
                .init(key: "idle", count: 1),
            ],
            byEnvironment: [
                .init(
                    environmentID: "env-solo",
                    total: 9,
                    byStatus: [
                        .init(key: "running", count: 2),
                        .init(key: "needs_you", count: 1),
                        .init(key: "needs_approval", count: 2),
                        .init(key: "waiting", count: 1),
                        .init(key: "archived", count: 2),
                        .init(key: "idle", count: 1),
                    ]
                ),
            ]
        )
        XCTAssertEqual(singleEnv.totalCards, 9)
        XCTAssertEqual(singleEnv.archivedCards, 2)
        XCTAssertEqual(singleEnv.totalRunning, 2)
        XCTAssertEqual(singleEnv.totalNeedsYou, 4)
        XCTAssertEqual(singleEnv.machines.count, 1)
        XCTAssertEqual(singleEnv.machines[0].machineID, "env-solo")
        XCTAssertEqual(singleEnv.machines[0].totalCards, 9)
        XCTAssertEqual(singleEnv.machines[0].archivedCards, 2)
        XCTAssertEqual(singleEnv.machines[0].runningCards, 2)
        XCTAssertEqual(singleEnv.machines[0].needsYouCards, 4)

        let multiEnv = UniFFINativeClientBridge.buildShellSummary(
            total: 10,
            byStatus: [
                .init(key: "RUNNING", count: 3),
                .init(key: "NEEDS_YOU", count: 2),
                .init(key: "ARCHIVED", count: 1),
            ],
            byEnvironment: [
                .init(
                    environmentID: "env-a",
                    total: 6,
                    byStatus: [
                        .init(key: "running", count: 2),
                        .init(key: "needs_you", count: 1),
                        .init(key: "archived", count: 1),
                    ]
                ),
                .init(
                    environmentID: "env-b",
                    total: 4,
                    byStatus: [
                        .init(key: "running", count: 1),
                        .init(key: "needs_you", count: 1),
                    ]
                ),
            ]
        )
        XCTAssertEqual(multiEnv.totalCards, 10)
        XCTAssertEqual(multiEnv.archivedCards, 1)
        XCTAssertEqual(multiEnv.totalRunning, 3)
        XCTAssertEqual(multiEnv.totalNeedsYou, 2)
        XCTAssertEqual(multiEnv.machines.map(\.machineID), ["env-a", "env-b"])
        XCTAssertEqual(multiEnv.machines[0].runningCards, 2)
        XCTAssertEqual(multiEnv.machines[0].needsYouCards, 1)
        XCTAssertEqual(multiEnv.machines[0].archivedCards, 1)
        XCTAssertEqual(multiEnv.machines[1].runningCards, 1)
        XCTAssertEqual(multiEnv.machines[1].needsYouCards, 1)
        XCTAssertEqual(multiEnv.machines[1].archivedCards, 0)
    }

    func testRS1BridgeUsesShellCardsSummaryAndDeletesLocalActiveMarkdownScopeStateMachine() throws {
        XCTAssertTrue(UniFFINativeClientBridge.isAssistantTextStreamKind(nil))
        XCTAssertTrue(UniFFINativeClientBridge.isAssistantTextStreamKind(""))
        XCTAssertTrue(UniFFINativeClientBridge.isAssistantTextStreamKind("assistant_text"))
        XCTAssertTrue(UniFFINativeClientBridge.isAssistantTextStreamKind("assistant"))
        XCTAssertTrue(UniFFINativeClientBridge.isAssistantTextStreamKind("plan_text"))
        XCTAssertFalse(UniFFINativeClientBridge.isAssistantTextStreamKind("reasoning"))
        XCTAssertFalse(UniFFINativeClientBridge.isAssistantTextStreamKind("command_output"))
        XCTAssertFalse(UniFFINativeClientBridge.isAssistantTextStreamKind("widget_html"))

        let bridgeSource = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Core/FFI/UniFFINativeClientBridge.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(bridgeSource.contains("handle.shellCardsSummary()"))
        XCTAssertFalse(bridgeSource.contains("cache.shellSummary("))
        XCTAssertTrue(bridgeSource.contains("handle.activeMarkdownSnapshotForThread("))
        XCTAssertFalse(bridgeSource.contains("struct ActiveMarkdownScope"))
        XCTAssertFalse(bridgeSource.contains("enum ActiveMarkdownScopeIntent"))
        XCTAssertFalse(bridgeSource.contains("updateActiveMarkdownScope"))
        XCTAssertFalse(bridgeSource.contains("nonAssistantStreamKeys"))
        XCTAssertFalse(bridgeSource.contains("resolveNonAssistantStreamUpdate"))
        XCTAssertFalse(bridgeSource.contains("resolveActiveMarkdownScope"))
        XCTAssertTrue(bridgeSource.contains("var conversationCache: ConversationCache"))
        XCTAssertTrue(bridgeSource.contains("var shellCache: CacheShellHandle"))
    }

    func testRS1SQLiteCutoverDescriptorPassesConversationsDbPathToFfiLegacyImportSources() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-wave-wire-1-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let convPath = tempDir.appendingPathComponent("conversations.sqlite").path
        let hotShellPath = tempDir.appendingPathComponent("goat-hot-shell.db").path
        let clientPath = tempDir.appendingPathComponent("goat-client.db").path
        FileManager.default.createFile(atPath: convPath, contents: Data())
        FileManager.default.createFile(atPath: hotShellPath, contents: Data())
        FileManager.default.createFile(atPath: clientPath, contents: Data())

        let provider = SQLiteHotShellCatalogMetadataProvider(
            conversationsDatabasePath: convPath,
            databasePath: hotShellPath
        )
        let descriptor = provider.legacyImportDescriptor()
        XCTAssertEqual(descriptor.conversationsDBPath, convPath)
        XCTAssertEqual(descriptor.hotShellDBPath, hotShellPath)
        XCTAssertEqual(descriptor.clientDBPath, clientPath)

        let cutoverSource = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Core/Storage/SQLiteHotShellCatalogMetadataProvider.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(cutoverSource.contains("FfiLegacyImportSources("))
        XCTAssertTrue(cutoverSource.contains("conversationsDbPath:"))
    }

    // MARK: - RS-3: Direct Hints & 64-Socket Cap

    func testRS3DirectHintsPathAndSharedDirectHintCacheAndNoSub64SocketCap() throws {
        let tempDir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-direct-hints-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let releasePath = try XCTUnwrap(
            UniFFINativeClientBridge.directHintsPath(channel: .release, cachesDirectory: tempDir)
        )
        let devPath = try XCTUnwrap(
            UniFFINativeClientBridge.directHintsPath(channel: .dev, cachesDirectory: tempDir)
        )
        XCTAssertTrue(releasePath.hasSuffix("/goat-pen-direct-hints/direct-hints-release.json"))
        XCTAssertTrue(devPath.hasSuffix("/goat-pen-direct-hints/direct-hints-dev.json"))
        XCTAssertNotEqual(releasePath, devPath)

        let bridgeSource = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Core/FFI/UniFFINativeClientBridge.swift"),
            encoding: .utf8
        )
        let uploadSource = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Core/FFI/UniFFINativeClientBridge+HttpUpload.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(bridgeSource.contains("config.directHintsPath = directHintsPath"))
        XCTAssertTrue(uploadSource.contains("handle.penTransport().directHintCache()"))
        XCTAssertFalse(
            uploadSource.contains("penDirectHintCacheOpen("),
            "PenHttpMedia must reuse transport's shared directHintCache() instead of opening a second handle"
        )
        XCTAssertFalse(bridgeSource.contains("maxActiveSockets"))
        XCTAssertFalse(bridgeSource.contains("maxPendingOpens"))
    }

    // MARK: - RS-5: Lifecycle Quiesce/Resume

    func testRS5BootstrapScenePhaseAndExpirationRouteExclusivelyThroughRustLifecycleBridge() async throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-rs5-bootstrap-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        final class CounterBox: @unchecked Sendable {
            private let lock = NSLock()
            private var _value = 0
            var value: Int { lock.withLock { _value } }
            func increment() { lock.withLock { _value += 1 } }
        }
        let spyBridge = LifecycleSpyBridge()
        let createdCount = CounterBox()
        let queue = DispatchQueue(label: "test.wave-wire-ios-1.suspension")
        let coordinator = SerialSuspensionCoordinator(queue: queue)
        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: InMemoryKeychainBackend(),
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(
                conversationsDatabasePath: dir.appendingPathComponent("missing-conv.sqlite").path
            ),
            suspensionCoordinator: coordinator,
            cacheDirectoryOverride: dir,
            bridgeFactory: { _, _, _ in
                createdCount.increment()
                return spyBridge
            }
        )
        bootstrap.suspensionDriver.handleDidFinishLaunching(inBackground: false)
        defer { bootstrap.suspensionDriver.stopObservingLifecycle() }

        func flushCoordinator() async {
            await withCheckedContinuation { cont in
                coordinator.afterQueuedCalls { cont.resume() }
            }
        }

        // Pre-cutover scene transitions must NOT lazily instantiate SQLite/FFI bridge.
        bootstrap.handleScenePhaseTransition(.inactive)
        bootstrap.handleScenePhaseTransition(.background)
        bootstrap.handleScenePhaseTransition(.active)
        await flushCoordinator()
        XCTAssertEqual(createdCount.value, 0)
        XCTAssertEqual(spyBridge.pauseWritesCalls, 0)
        XCTAssertEqual(spyBridge.quiesceCalls.count, 0)

        // Complete cutover and resolve live client.
        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        _ = try await bootstrap.coreClient.loadWorkspaceSnapshot()
        XCTAssertEqual(createdCount.value, 1)

        // 1. .inactive -> Rust pauseWrites()
        bootstrap.handleScenePhaseTransition(.inactive)
        await flushCoordinator()
        XCTAssertEqual(spyBridge.pauseWritesCalls, 1)

        // 2. .background -> Rust quiesceAndClose(deadlineMs: 1500); duplicate .background is deduplicated.
        bootstrap.handleScenePhaseTransition(.background)
        bootstrap.handleScenePhaseTransition(.background)
        await flushCoordinator()
        XCTAssertEqual(spyBridge.quiesceCalls.count, 1)
        XCTAssertEqual(spyBridge.quiesceCalls[0].deadlineMs, UInt32(SQLiteSuspensionPolicy.default.backgroundQuiesceDeadlineMs))

        // 3. Background time expiring -> Rust quiesceAndClose(deadlineMs: 0 -> backgroundTimeExpiring)
        //    (SerialSuspensionCoordinator invokes interruptActiveDrain(deadlineMs: 0) synchronously
        //    plus a queued deadlineMs: 0 fence on its serial queue).
        bootstrap.handleBackgroundTimeExpiring()
        await flushCoordinator()
        XCTAssertGreaterThanOrEqual(spyBridge.quiesceCalls.count, 2)
        XCTAssertTrue(spyBridge.quiesceCalls.dropFirst().allSatisfy { $0.deadlineMs == 0 })

        // 4. .active -> Rust willEnterForeground() + didBecomeActive(); duplicate .active is deduplicated.
        bootstrap.handleScenePhaseTransition(.active)
        bootstrap.handleScenePhaseTransition(.active)
        await flushCoordinator()
        XCTAssertEqual(spyBridge.willEnterForegroundCalls, 1)
        XCTAssertEqual(spyBridge.didBecomeActiveCalls, 1)

        #if canImport(SwiftUI)
        // 4b. SwiftUI ScenePhase overload routes cleanly through the exact same lifecycle driver.
        bootstrap.handleScenePhase(ScenePhase.inactive)
        bootstrap.handleScenePhase(ScenePhase.background)
        bootstrap.handleScenePhase(ScenePhase.active)
        await flushCoordinator()
        XCTAssertEqual(spyBridge.pauseWritesCalls, 2)
        XCTAssertEqual(spyBridge.willEnterForegroundCalls, 2)
        XCTAssertEqual(spyBridge.didBecomeActiveCalls, 2)
        #endif

        // 5. Memory warning -> Rust trimMemory()
        let trim = bootstrap.handleMemoryWarning()
        XCTAssertEqual(trim.freedBytes, 2_048)
        XCTAssertEqual(spyBridge.trimMemoryCalls, 1)

        // 6. Verify UniFFINativeClientBridge delegates all lifecycle methods to NativeClientHandle.
        let bridgeSource = try String(
            contentsOf: sourcesRoot().appendingPathComponent("Core/FFI/UniFFINativeClientBridge.swift"),
            encoding: .utf8
        )
        XCTAssertTrue(bridgeSource.contains("handle.willResignActive(nowMs:"))
        XCTAssertTrue(bridgeSource.contains("handle.quiesceAndClose(deadlineMs:"))
        XCTAssertTrue(bridgeSource.contains("handle.backgroundTimeExpiring(nowMs:"))
        XCTAssertTrue(bridgeSource.contains("handle.resumeWrites(nowMs:"))
        XCTAssertTrue(bridgeSource.contains("handle.trimMemory(keepActiveSurface:"))
        XCTAssertTrue(bridgeSource.contains("handle.shutdown(nowMs:"))
    }

    func testRS1AndRS5LegacyShellImportDefersDuringBackgroundRunsAfterRegistrationAndRetriesOnForeground() async throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-rs1-rs5-bg-import-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }

        final class ImportSpy: @unchecked Sendable {
            private let lock = NSLock()
            private var _attempts: [(conversationsDBPath: String?, coordinatorState: SuspensionLifecycleState)] = []
            var failFirstAttempt = true
            var attempts: [(conversationsDBPath: String?, coordinatorState: SuspensionLifecycleState)] {
                lock.withLock { _attempts }
            }
            func run(
                descriptor: SQLiteHotShellCatalogMetadataProvider.LegacyImportDescriptor,
                coordinator: SerialSuspensionCoordinator
            ) -> Bool {
                lock.withLock {
                    _attempts.append((descriptor.conversationsDBPath, coordinator.currentState))
                    if failFirstAttempt && _attempts.count == 1 {
                        return false
                    }
                    return true
                }
            }
        }

        let spyBridge = LifecycleSpyBridge()
        let importSpy = ImportSpy()
        let suspensionQueue = DispatchQueue(label: "test.wave-wire-ios-1.bg-suspension")
        let importQueue = DispatchQueue(label: "test.wave-wire-ios-1.bg-import")
        let coordinator = SerialSuspensionCoordinator(queue: suspensionQueue)

        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: InMemoryKeychainBackend(),
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(
                conversationsDatabasePath: dir.appendingPathComponent("conversations.sqlite").path
            ),
            suspensionCoordinator: coordinator,
            cacheDirectoryOverride: dir,
            bridgeFactory: { _, _, _ in spyBridge },
            legacyShellImportRunner: { _, descriptor in
                importSpy.run(descriptor: descriptor, coordinator: coordinator)
            },
            legacyImportQueue: importQueue
        )

        // Launch in BACKGROUND (0xdead10cc safety): suspension participant must register and quiesce
        // immediately, while legacy SQLite import MUST NOT open any SQLite files while backgrounded.
        bootstrap.suspensionDriver.handleDidFinishLaunching(inBackground: true)
        defer { bootstrap.suspensionDriver.stopObservingLifecycle() }

        func flushQueues() async {
            await withCheckedContinuation { cont in
                coordinator.afterQueuedCalls { cont.resume() }
            }
            await withCheckedContinuation { cont in
                importQueue.async { cont.resume() }
            }
        }

        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        _ = try await bootstrap.coreClient.loadWorkspaceSnapshot()
        await flushQueues()

        XCTAssertEqual(
            spyBridge.quiesceCalls.count,
            1,
            "Registration during background launch must immediately quiesce the participant"
        )
        XCTAssertEqual(
            spyBridge.quiesceCalls[0].deadlineMs,
            0,
            "Background registration must quiesce with deadlineMs == 0"
        )
        XCTAssertEqual(
            importSpy.attempts.count,
            0,
            "Legacy SQLite import must NOT run while launched in .background (0xdead10cc)"
        )

        // Foreground transition #1: deferred import runs off-initLock on importQueue with conversationsDBPath;
        // first attempt simulates interruption (`false`), so it remains pending for retry.
        bootstrap.handleScenePhaseTransition(.active)
        await flushQueues()
        XCTAssertEqual(importSpy.attempts.count, 1)
        XCTAssertEqual(importSpy.attempts[0].coordinatorState, .active)
        XCTAssertEqual(
            importSpy.attempts[0].conversationsDBPath,
            dir.appendingPathComponent("conversations.sqlite").path
        )

        // Cycle background -> foreground #2: retries once and succeeds (`true`).
        bootstrap.handleScenePhaseTransition(.background)
        bootstrap.handleScenePhaseTransition(.active)
        await flushQueues()
        XCTAssertEqual(importSpy.attempts.count, 2)
        XCTAssertEqual(importSpy.attempts[1].coordinatorState, .active)

        // Cycle background -> foreground #3: completed import MUST NOT re-run.
        bootstrap.handleScenePhaseTransition(.background)
        bootstrap.handleScenePhaseTransition(.active)
        await flushQueues()
        XCTAssertEqual(importSpy.attempts.count, 2, "Completed legacy import must unregister and not re-run")
    }
}
