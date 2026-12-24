import Foundation
import Security
import XCTest
@testable import GoatMobileiOSCore

/// Comprehensive regression suite for combined lane iOS-Perf-A + iOS-TF5-E:
/// 1. Cold start cutover completion sentinel, zero `DispatchQueue.main.sync` in `ProtectedDataGate`,
///    deduplicated `CutoverMachineHydrator` Keychain reads, and deferred `SettingsPreferenceStore` JSON decode.
/// 2. `applicationDidReceiveMemoryWarning` -> `bridge.trimMemory()` + `URLCache` cap/evict + parser cache clears,
///    plus `GoatSuspensionDriver` 10s/30s quiesce marks & Low Power Mode callbacks.
/// 3. Priority Inbox (`status`, `clamped`, `acceptAlways`, `externalSendWarning`, `canOperate`/`isPaused`),
///    APNs push lifecycle (pre-cutover replay, entitlement preference, `unregisterPushDevice` on removal),
///    scoped/deduped presence, bot deep links, and Keychain `-34018` fail-closed hardening.
/// 4. Google OAuth `invalid OAuth callback URL` root fix in `LiveCloudAccountClient.swift` (`CloudOAuthCallbackVerifier`).
final class LiveTF5PerfAAndInboxTests: XCTestCase {
    // MARK: - Test Doubles

    private final class CountingKeychainBackend: KeychainStorageBackend, @unchecked Sendable {
        private let lock = NSLock()
        private var store: [String: Data] = [:]
        private var readsByKey: [String: Int] = [:]
        private var _totalReads = 0
        private var _totalWrites = 0
        var failExplicitGroupWithStatus: OSStatus?
        var failAllWithStatus: OSStatus?

        var totalReads: Int { lock.withLock { _totalReads } }
        var totalWrites: Int { lock.withLock { _totalWrites } }

        func readCount(forLogicalKey key: String) -> Int {
            lock.withLock { readsByKey[key] ?? 0 }
        }

        private func slot(service: String, logicalKey: String, accessGroup: String?) -> String {
            "\(service)|\(accessGroup ?? "<default>")|\(logicalKey)"
        }

        func seed(service: String, logicalKey: String, value: String, accessGroup: String?) {
            lock.withLock {
                store[slot(service: service, logicalKey: logicalKey, accessGroup: accessGroup)] = Data(value.utf8)
            }
        }

        func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome {
            let logicalKey = String(decoding: query.accountData, as: UTF8.self)
            return lock.withLock {
                _totalReads += 1
                readsByKey[logicalKey, default: 0] += 1
                if let err = failAllWithStatus {
                    return err == errSecInteractionNotAllowed ? .interactionNotAllowed : .osError(err)
                }
                if let err = failExplicitGroupWithStatus, query.accessGroup != nil {
                    return err == errSecInteractionNotAllowed ? .interactionNotAllowed : .osError(err)
                }
                if let data = store[slot(service: query.service, logicalKey: logicalKey, accessGroup: query.accessGroup)] {
                    return .found(data)
                }
                return .notFound
            }
        }

        func upsert(_ item: NativeKeychainWriteItem) -> OSStatus {
            let logicalKey = String(decoding: item.accountData, as: UTF8.self)
            return lock.withLock {
                _totalWrites += 1
                if let err = failAllWithStatus { return err }
                if let err = failExplicitGroupWithStatus, item.accessGroup != nil { return err }
                store[slot(service: item.service, logicalKey: logicalKey, accessGroup: item.accessGroup)] = item.valueData
                return errSecSuccess
            }
        }

        func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus {
            let logicalKey = String(decoding: item.accountData, as: UTF8.self)
            return lock.withLock {
                _totalWrites += 1
                if let err = failAllWithStatus { return err }
                if let err = failExplicitGroupWithStatus, item.accessGroup != nil { return err }
                let s = slot(service: item.service, logicalKey: logicalKey, accessGroup: item.accessGroup)
                if store[s] != nil { return errSecDuplicateItem }
                store[s] = item.valueData
                return errSecSuccess
            }
        }

        func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus {
            let logicalKey = String(decoding: query.accountData, as: UTF8.self)
            return lock.withLock {
                if let err = failAllWithStatus { return err }
                if let err = failExplicitGroupWithStatus, query.accessGroup != nil { return err }
                let s = slot(service: query.service, logicalKey: logicalKey, accessGroup: query.accessGroup)
                return store.removeValue(forKey: s) != nil ? errSecSuccess : errSecItemNotFound
            }
        }
    }

    private final class CountingCatalogProvider: LocalCatalogMetadataProvider, @unchecked Sendable {
        private let lock = NSLock()
        private var _reads = 0
        let json: String?

        init(json: String? = nil) { self.json = json }
        var readCount: Int { lock.withLock { _reads } }

        func readCatalogMetadataEnvelopeJSON() throws -> String? {
            lock.withLock { _reads += 1 }
            return json
        }
    }

    private final class SpyPreferenceStorage: SettingsPreferenceStorage {
        var data: Data?
        private(set) var loadCount = 0
        private(set) var saveCount = 0

        init(data: Data?) { self.data = data }

        func loadData() -> Data? {
            loadCount += 1
            return data
        }

        func saveData(_ data: Data) {
            saveCount += 1
            self.data = data
        }
    }

    private final class ManualTimerScheduler: SuspensionTimerScheduler, @unchecked Sendable {
        final class Entry: SuspensionCancellable, @unchecked Sendable {
            let delaySeconds: TimeInterval
            private let lock = NSLock()
            private var cancelled = false
            private let action: @Sendable () -> Void

            init(delaySeconds: TimeInterval, action: @escaping @Sendable () -> Void) {
                self.delaySeconds = delaySeconds
                self.action = action
            }

            func cancel() { lock.withLock { cancelled = true } }

            func fireIfActive() {
                let run = lock.withLock { !cancelled }
                if run { action() }
            }
        }

        private let lock = NSLock()
        private var entries: [Entry] = []

        func schedule(after delaySeconds: TimeInterval, execute: @escaping @Sendable () -> Void) -> any SuspensionCancellable {
            let entry = Entry(delaySeconds: delaySeconds, action: execute)
            lock.withLock { entries.append(entry) }
            return entry
        }

        func fire(matchingDelay delaySeconds: TimeInterval) {
            let snapshot = lock.withLock { entries }
            for entry in snapshot where abs(entry.delaySeconds - delaySeconds) < 0.001 {
                entry.fireIfActive()
            }
        }
    }

    private final class NoOpTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
        func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
        func end(_ taskID: Int) {}
    }

    private final class PushAndTrimSpyBridge: NativeClientBridgeProtocol, @unchecked Sendable {
        struct Registered: Equatable {
            let baseUrl: String
            let accountId: String
            let deviceId: String
            let pushToken: String
            let environment: String
            let entitlement: String
        }

        struct Unregistered: Equatable {
            let baseUrl: String
            let accountId: String
            let deviceId: String
            let entitlement: String
        }

        let inner = FakeNativeClientBridge()
        private let lock = NSLock()
        private var _trimCount = 0
        private var _closedSockets: [(socketID: String, reason: String)] = []
        private var _registered: [Registered] = []
        private var _unregistered: [Unregistered] = []

        var trimCount: Int { lock.withLock { _trimCount } }
        var closedSockets: [(socketID: String, reason: String)] { lock.withLock { _closedSockets } }
        var registered: [Registered] { lock.withLock { _registered } }
        var unregistered: [Unregistered] { lock.withLock { _unregistered } }

        func subscribeWake(_ onWake: @escaping @Sendable () -> Void) throws -> UInt64 { try inner.subscribeWake(onWake) }
        func unsubscribeWake(token: UInt64) { inner.unsubscribeWake(token: token) }
        func drainChanges(maxItems: UInt32) -> NativeChangeBatch { inner.drainChanges(maxItems: maxItems) }
        func setActiveSurface(_ surface: NativeClientSurface) { inner.setActiveSurface(surface) }
        func metricsSnapshot() -> FfiBoundaryMetricsSnapshot { inner.metricsSnapshot() }
        func canonicalMethodName(_ method: String) -> String { inner.canonicalMethodName(method) }
        func openManagedSocket(environmentID: String, request: PenOpenSocketRequest) throws { try inner.openManagedSocket(environmentID: environmentID, request: request) }
        func closeManagedSocket(socketID: String, reason: String) {
            lock.withLock { _closedSockets.append((socketID, reason)) }
            inner.closeManagedSocket(socketID: socketID, reason: reason)
        }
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
        func pauseWrites() -> NativeLifecycleReport { inner.pauseWrites() }
        func quiesceAndClose(generation: UInt64, deadlineMs: UInt32) throws -> NativeQuiesceReport { try inner.quiesceAndClose(generation: generation, deadlineMs: deadlineMs) }
        func willEnterForeground() -> NativeLifecycleReport { inner.willEnterForeground() }
        func didBecomeActive() -> NativeLifecycleReport { inner.didBecomeActive() }
        func trimMemory() -> NativeTrimReport {
            lock.withLock { _trimCount += 1 }
            return NativeTrimReport(freedBytes: 4_096)
        }
        func setInboundFrameHandler(_ handler: (@Sendable (String, String, String) -> Void)?) { inner.setInboundFrameHandler(handler) }

        func registerPushDevice(
            noiseKeyB64: String,
            baseUrl: String,
            accountId: String,
            deviceId: String,
            platform: String,
            pushToken: String,
            environment: String,
            entitlement: String,
            timeoutMs: UInt64
        ) throws {
            lock.withLock {
                _registered.append(Registered(
                    baseUrl: baseUrl,
                    accountId: accountId,
                    deviceId: deviceId,
                    pushToken: pushToken,
                    environment: environment,
                    entitlement: entitlement
                ))
            }
        }

        func unregisterPushDevice(
            noiseKeyB64: String,
            baseUrl: String,
            accountId: String,
            deviceId: String,
            entitlement: String,
            timeoutMs: UInt64
        ) throws {
            lock.withLock {
                _unregistered.append(Unregistered(
                    baseUrl: baseUrl,
                    accountId: accountId,
                    deviceId: deviceId,
                    entitlement: entitlement
                ))
            }
        }
    }

    private final class SendableBox<Value>: @unchecked Sendable {
        private let lock = NSLock()
        private var storage: Value
        init(_ initial: Value) { self.storage = initial }
        var value: Value { lock.withLock { storage } }
        func set(_ next: Value) { lock.withLock { storage = next } }
        func mutate(_ body: (inout Value) -> Void) { lock.withLock { body(&storage) } }
    }

    private static let sampleNodeA = "aaaaaaaaaaaaaaaaaaaaaaaaaa"
    private static let sampleNodeB = "bbbbbbbbbbbbbbbbbbbbbbbbbe"
    private static let samplePubA = "pubKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"

    private func sourcesRoot() -> URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources", isDirectory: true)
    }

    private func parseJSON(_ raw: String?) -> [String: Any]? {
        guard let raw, let data = raw.data(using: .utf8) else { return nil }
        return try? JSONSerialization.jsonObject(with: data) as? [String: Any]
    }

    private func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-tf5-perf-a-e-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    // MARK: - 1. Cold Start Cutover Sentinel & Zero DispatchQueue.main.sync (Cat 1 P0)

    func testProtectedDataGateHasZeroMainSyncAndNotificationCacheTracksUnlockAndRelock() throws {
        let sourceURL = sourcesRoot().appendingPathComponent("App/ProtectedDataGate.swift")
        let source = try String(contentsOf: sourceURL, encoding: .utf8)
        let executableLines = source.components(separatedBy: .newlines).filter { line in
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            return !trimmed.hasPrefix("//") && !trimmed.hasPrefix("/*") && !trimmed.hasPrefix("*")
        }
        XCTAssertFalse(
            executableLines.contains(where: { $0.contains("DispatchQueue.main.sync") }),
            "ProtectedDataGate.swift must not execute DispatchQueue.main.sync (Cat 1 P0)"
        )

        let center = NotificationCenter()
        let didUnlock = Notification.Name("test.protected.didUnlock")
        let willLock = Notification.Name("test.protected.willLock")
        let didBecomeActive = Notification.Name("test.protected.didBecomeActive")

        let provider = NotificationCachedProtectedDataProvider(
            initialAvailable: false,
            notificationCenter: center,
            didBecomeAvailableNotification: didUnlock,
            willBecomeUnavailableNotification: willLock,
            didBecomeActiveNotification: didBecomeActive
        )
        let gate = ProtectedDataGate(provider: provider)
        XCTAssertFalse(gate.isAvailableNow)
        XCTAssertFalse(gate.isCurrentlyUnlockedNow)

        // Unlock notification flips cached state to true and notifies observers off main thread.
        let woke = expectation(description: "protected data observer fired")
        let wakeCount = SendableBox(0)
        var token: AnyObject? = provider.observeAvailability {
            let count: Int = {
                wakeCount.mutate { $0 += 1 }
                return wakeCount.value
            }()
            if count == 1 { woke.fulfill() }
        }
        center.post(name: didUnlock, object: nil)
        wait(for: [woke], timeout: 2.0)
        token = nil
        _ = token

        // Verify off-main read does not block even while the main thread is waiting on a semaphore.
        let bgRead = expectation(description: "off-main cached read")
        DispatchQueue.global(qos: .userInitiated).async {
            XCTAssertTrue(gate.isCurrentlyUnlockedNow)
            XCTAssertTrue(gate.isAvailableNow)
            bgRead.fulfill()
        }
        wait(for: [bgRead], timeout: 2.0)

        // Relock notification flips live `isCurrentlyUnlockedNow` back to false while keeping
        // launch-cached `isAvailableNow` true (matching ProtectedDataGate contract).
        center.post(name: willLock, object: nil)
        XCTAssertFalse(gate.isCurrentlyUnlockedNow, "Relock notification must immediately flip isCurrentlyUnlockedNow to false")
        XCTAssertTrue(gate.isAvailableNow, "Launch-cached isAvailableNow must remain true after initial unlock")

        // didBecomeActive flips unlocked state back to true.
        center.post(name: didBecomeActive, object: nil)
        XCTAssertTrue(gate.isCurrentlyUnlockedNow)

        // C-Gate P1-2 regression proof: main-thread live reads must NEVER re-fire observers or recurse.
        let liveCenter = NotificationCenter()
        let liveFlag = SendableBox(true)
        let liveProvider = NotificationCachedProtectedDataProvider(
            notificationCenter: liveCenter,
            didBecomeAvailableNotification: didUnlock,
            willBecomeUnavailableNotification: willLock,
            didBecomeActiveNotification: didBecomeActive,
            mainThreadLiveReader: { liveFlag.value }
        )
        let observerFires = SendableBox(0)
        let reentrantToken = liveProvider.observeAvailability {
            observerFires.mutate { $0 += 1 }
            // Re-reading isProtectedDataAvailable inside observer on main thread must not recurse!
            _ = liveProvider.isProtectedDataAvailable
        }
        XCTAssertTrue(liveProvider.isProtectedDataAvailable)
        XCTAssertTrue(liveProvider.isProtectedDataAvailable)
        XCTAssertEqual(observerFires.value, 0, "Repeated main-thread reads when already available must not fire observers")

        // Transition false -> true fires observer once, without infinite recursion on re-read.
        liveCenter.post(name: willLock, object: nil)
        liveFlag.set(true)
        XCTAssertTrue(liveProvider.isProtectedDataAvailable)
        XCTAssertEqual(observerFires.value, 1)
        _ = reentrantToken
    }

    func testCutoverSentinelSkipsSubsequentLaunchScansAndNeverPersistsOnLockedOrFailedRuns() async {
        let suiteName = "goat-tf5-sentinel-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suiteName)!
        defer { UserDefaults().removePersistentDomain(forName: suiteName) }

        let sentinelStore = UserDefaultsCutoverCompletionSentinelStore(
            bundleIdentifier: GoatAppIdentity.productionCutover.bundleIdentifier,
            defaults: defaults
        )

        // 1. Locked launch must NEVER persist sentinel.
        let lockedBackend = CountingKeychainBackend()
        let lockedBoot = GoatAppBootstrap(
            identity: .productionCutover,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: false)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: lockedBackend,
            localCatalogMetadataProvider: CountingCatalogProvider(),
            cutoverSentinelStore: sentinelStore
        )
        let lockedState = await lockedBoot.awaitCutoverMigration(waitForUnlock: false)
        XCTAssertFalse(lockedState.allowsClientStartup)
        XCTAssertNil(sentinelStore.readCompletion(), "Locked cutover must not persist completion sentinel")

        // 2. Failed launch (-34018 on legacy Keychain read) must NEVER persist sentinel.
        let failingBackend = CountingKeychainBackend()
        failingBackend.failAllWithStatus = errSecMissingEntitlement
        let failingBoot = GoatAppBootstrap(
            identity: .productionCutover,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: failingBackend,
            localCatalogMetadataProvider: CountingCatalogProvider(),
            cutoverSentinelStore: sentinelStore
        )
        let failedState = await failingBoot.awaitCutoverMigration(waitForUnlock: false)
        guard case .failed = failedState else {
            return XCTFail("Expected .failed on -34018 cutover, got \(failedState)")
        }
        XCTAssertNil(sentinelStore.readCompletion(), "Failed cutover must not persist completion sentinel")

        // 3. Successful Launch 1 with legacy data persists sentinel (`hadLegacyData == true`).
        let backend = CountingKeychainBackend()
        backend.seed(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.phoneIdentityV1,
            value: "legacy-phone-noise-key",
            accessGroup: GoatAppIdentity.productionCutover.keychainAccessGroup
        )
        let catalog1 = CountingCatalogProvider()
        let boot1 = GoatAppBootstrap(
            identity: .productionCutover,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: catalog1,
            cutoverSentinelStore: sentinelStore
        )
        let state1 = await boot1.awaitCutoverMigration(waitForUnlock: false)
        guard case .completed(let report1) = state1 else {
            return XCTFail("Expected .completed on first launch with legacy data, got \(state1)")
        }
        XCTAssertEqual(report1.migratedKeys, [LegacyExpoSecureStoreKeys.phoneIdentityV1])
        XCTAssertEqual(sentinelStore.readCompletion()?.hadLegacyData, true)
        XCTAssertGreaterThan(backend.totalReads, 0)
        XCTAssertEqual(catalog1.readCount, 1)

        // 4. Launch 2 sees persisted sentinel -> ZERO Keychain reads, ZERO SQLite catalog opens, ZERO Keychain writes!
        let readsBefore = backend.totalReads
        let writesBefore = backend.totalWrites
        let catalog2 = CountingCatalogProvider()
        let boot2 = GoatAppBootstrap(
            identity: .productionCutover,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: catalog2,
            cutoverSentinelStore: sentinelStore
        )
        let state2 = await boot2.awaitCutoverMigration(waitForUnlock: false)
        guard case .completed = state2 else {
            return XCTFail("Expected .completed via sentinel on launch 2, got \(state2)")
        }
        XCTAssertEqual(backend.totalReads, readsBefore, "Sentinel fast-path must perform ZERO Keychain reads")
        XCTAssertEqual(backend.totalWrites, writesBefore, "Sentinel fast-path must perform ZERO Keychain writes")
        XCTAssertEqual(catalog2.readCount, 0, "Sentinel fast-path must perform ZERO SQLite catalog opens")

        // 5. Clean install sentinel preserves `.noLegacyData`.
        let cleanSentinel = InMemoryCutoverCompletionSentinelStore()
        let cleanBackend = CountingKeychainBackend()
        let cleanBoot1 = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: cleanBackend,
            localCatalogMetadataProvider: CountingCatalogProvider(),
            cutoverSentinelStore: cleanSentinel
        )
        let cleanState1 = await cleanBoot1.awaitCutoverMigration(waitForUnlock: false)
        XCTAssertEqual(cleanState1, .noLegacyData)
        XCTAssertEqual(cleanSentinel.readCompletion()?.hadLegacyData, false)

        let cleanReadsBefore = cleanBackend.totalReads
        let cleanBoot2 = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: cleanBackend,
            localCatalogMetadataProvider: CountingCatalogProvider(),
            cutoverSentinelStore: cleanSentinel
        )
        let cleanState2 = await cleanBoot2.awaitCutoverMigration(waitForUnlock: false)
        XCTAssertEqual(cleanState2, .noLegacyData)
        XCTAssertEqual(cleanBackend.totalReads, cleanReadsBefore)
    }

    func testCutoverMachineHydratorDeduplicatesKeychainReads() throws {
        let nativeService = LegacyExpoSecureStoreReader.defaultNativeService
        let completedState = CutoverMigrationState.completed(KeychainCutoverReport(
            migratedKeys: [LegacyExpoSecureStoreKeys.penMachinesIndex],
            postponedKeys: [],
            skippedNotPresentCount: 0,
            protectedDataReady: true
        ))

        // Case A: Already initialized native store -> single Keychain read for `paired-machines.v1` (never 2).
        let existingBackend = CountingKeychainBackend()
        let sampleRecord = PersistedPairedMachineRecord(
            environmentID: "env-studio",
            nodeID: Self.sampleNodeA,
            displayName: "Studio",
            remoteNoisePubB64: Self.samplePubA,
            relays: ["wss://relay.goat.si"],
            direct: [],
            hostAddress: "wss://relay.goat.si",
            routeKindRaw: ConnectionRouteKind.penRelay.rawValue
        )
        let encoded = String(decoding: try JSONEncoder().encode([sampleRecord]), as: UTF8.self)
        existingBackend.seed(service: nativeService, logicalKey: "goat.native.ios.paired-machines.v1", value: encoded, accessGroup: nil)
        existingBackend.seed(service: nativeService, logicalKey: "goat.native.ios.active-machine-id.v1", value: "env-studio", accessGroup: nil)

        let existingStore = NativePairedMachineStore(backend: existingBackend)
        let resA = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState: completedState,
            store: existingStore,
            localCatalogMetadataProvider: nil
        )
        XCTAssertEqual(resA.source, "already_initialized")
        XCTAssertEqual(resA.machines.map(\.environmentID), ["env-studio"])
        XCTAssertEqual(
            existingBackend.readCount(forLogicalKey: "goat.native.ios.paired-machines.v1"),
            1,
            "Already-initialized hydration must read nativeMachinesKey once, not twice"
        )

        // Case B: v1 catalog with empty targets falling back to `goat.pen.machines` index -> each migrated key read once.
        let freshBackend = CountingKeychainBackend()
        let keyRef = LegacyExpoSecureStoreKeys.penNoisePrivateKey(publicKey: Self.samplePubA)
        freshBackend.seed(
            service: nativeService,
            logicalKey: LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1,
            value: #"{"schemaVersion":1,"targets":[],"profiles":[],"credentials":[],"remoteDpopTokens":[]}"#,
            accessGroup: nil
        )
        freshBackend.seed(service: nativeService, logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex, value: #"["\#(Self.sampleNodeA)"]"#, accessGroup: nil)
        freshBackend.seed(
            service: nativeService,
            logicalKey: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: Self.sampleNodeA),
            value: """
            {"nodeId":"\(Self.sampleNodeA)","environmentId":"env-alpha","label":"Alpha","noisePub":"\(Self.samplePubA)","relays":["wss://relay.goat.si"],"direct":[],"phoneKeyRef":"\(keyRef)"}
            """,
            accessGroup: nil
        )
        freshBackend.seed(
            service: nativeService,
            logicalKey: LegacyExpoSecureStoreKeys.penPairingKey(nodeID: Self.sampleNodeA),
            value: """
            {"current":{"key":{"publicKey":"\(Self.samplePubA)","privateKeyRef":"\(keyRef)"}}}
            """,
            accessGroup: nil
        )
        freshBackend.seed(service: nativeService, logicalKey: keyRef, value: "c2VjcmV0LW5vaXNlLWtleQ==", accessGroup: nil)

        let freshStore = NativePairedMachineStore(backend: freshBackend)
        let resB = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState: completedState,
            store: freshStore,
            localCatalogMetadataProvider: nil
        )
        XCTAssertEqual(resB.source, "pen_machines_index")
        XCTAssertEqual(resB.machines.map(\.environmentID), ["env-alpha"])
        XCTAssertEqual(
            freshBackend.readCount(forLogicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex),
            1,
            "penMachinesIndex must be read at most once even when falling back from empty v1 catalog"
        )
        XCTAssertEqual(freshBackend.readCount(forLogicalKey: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: Self.sampleNodeA)), 1)
        XCTAssertEqual(freshBackend.readCount(forLogicalKey: LegacyExpoSecureStoreKeys.penPairingKey(nodeID: Self.sampleNodeA)), 1)
        XCTAssertEqual(freshBackend.readCount(forLogicalKey: keyRef), 1)

        // Case C (C-Gate P2-1): cache misses (`nil`) are also memoized so empty v1 catalog + missing
        // `goat.pen.machines` queries `penMachinesIndex` once, not twice.
        let missBackend = CountingKeychainBackend()
        missBackend.seed(
            service: nativeService,
            logicalKey: LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1,
            value: #"{"schemaVersion":1,"targets":[],"profiles":[],"credentials":[],"remoteDpopTokens":[]}"#,
            accessGroup: nil
        )
        let missStore = NativePairedMachineStore(backend: missBackend)
        let resC = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState: completedState,
            store: missStore,
            localCatalogMetadataProvider: nil
        )
        XCTAssertEqual(resC.source, "catalog_v1")
        XCTAssertEqual(
            missBackend.readCount(forLogicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex),
            1,
            "Missing penMachinesIndex must be negative-cached and read at most once"
        )
    }

    @MainActor
    func testSettingsPreferencesDefersInitialDecodeOffFrameZeroAndHydratesBeforeEarlyWrite() async {
        let initialJSON = Data(#"{"language":"ko","themeId":"ocean","syncHostTheme":true}"#.utf8)
        let storage1 = SpyPreferenceStorage(data: initialJSON)
        let deferred = SettingsPreferences(storage: storage1, deferInitialDecode: true)

        // Frame 0: ZERO synchronous storage read or JSON decode.
        XCTAssertFalse(deferred.isHydrated)
        XCTAssertEqual(storage1.loadCount, 0, "Deferred SettingsPreferences must not decode synchronously on Frame 0")
        XCTAssertNil(deferred.document.language)

        await deferred.waitUntilHydrated()
        XCTAssertTrue(deferred.isHydrated)
        XCTAssertEqual(storage1.loadCount, 1)
        XCTAssertEqual(deferred.document.language, "ko")
        XCTAssertEqual(deferred.document.themeId, "ocean")

        // Early write before async hydration completes must hydrate synchronously first and preserve existing keys.
        let storage2 = SpyPreferenceStorage(data: initialJSON)
        let earlyWritePrefs = SettingsPreferences(storage: storage2, deferInitialDecode: true)
        XCTAssertEqual(storage2.loadCount, 0)
        earlyWritePrefs.update { $0.syncHostTheme = false }
        await earlyWritePrefs.waitUntilHydrated()

        XCTAssertTrue(earlyWritePrefs.isHydrated)
        XCTAssertEqual(earlyWritePrefs.document.language, "ko", "Early write must preserve persisted language")
        XCTAssertEqual(earlyWritePrefs.document.themeId, "ocean", "Early write must preserve persisted themeId")
        XCTAssertEqual(earlyWritePrefs.document.syncHostTheme, false)
    }

    // MARK: - 2. Memory Warning & Suspension (Cat 7 & 10 P0)

    func testMemoryWarningTrimsBridgeEvictsURLCacheAndClearsParserCachesAndNeverInitsPreCutover() async throws {
        // Verify GoatAppDelegate wires applicationDidReceiveMemoryWarning and URLCache cap.
        let delegateURL = sourcesRoot().appendingPathComponent("App/GoatAppDelegate.swift")
        let delegateSource = try String(contentsOf: delegateURL, encoding: .utf8)
        XCTAssertTrue(delegateSource.contains("applicationDidReceiveMemoryWarning"))
        XCTAssertTrue(
            delegateSource.contains("bootstrap.scheduleMemoryWarningTrim()")
                || delegateSource.contains("bootstrap.handleMemoryWarning()")
        )
        XCTAssertTrue(delegateSource.contains("GoatAppBootstrap.configureSharedURLCache()"))

        final class SpyURLCache: URLCache, @unchecked Sendable {
            private let lock = NSLock()
            private var _removeAllCount = 0
            var removeAllCount: Int { lock.withLock { _removeAllCount } }
            override func removeAllCachedResponses() {
                lock.withLock { _removeAllCount += 1 }
                super.removeAllCachedResponses()
            }
        }
        let testCache = SpyURLCache(memoryCapacity: 4 * 1024 * 1024, diskCapacity: 0, directory: nil)
        GoatAppBootstrap.configureSharedURLCache(testCache)
        XCTAssertEqual(testCache.memoryCapacity, GoatAppBootstrap.defaultURLCacheMemoryCapacity)
        XCTAssertEqual(testCache.diskCapacity, GoatAppBootstrap.defaultURLCacheDiskCapacity)

        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let spyBridge = PushAndTrimSpyBridge()
        let bridgeCreatedCount = SendableBox(0)
        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: CountingKeychainBackend(),
            localCatalogMetadataProvider: CountingCatalogProvider(),
            cacheDirectoryOverride: dir,
            bridgeFactory: { _, _, _ in
                bridgeCreatedCount.mutate { $0 += 1 }
                return spyBridge
            }
        )

        // Populate parser caches and URLCache.
        _ = InlineMarkdownParser.parseCached("Check **bold** and `code`")
        _ = MarkdownBlockParser.parseCached("# Heading\n\nParagraph text")
        _ = ThreadInlineMarkdownRenderer.attributedString(for: "Hello **world**", palette: .dark)
        XCTAssertGreaterThan(InlineMarkdownParser.cacheStats().count, 0)
        XCTAssertGreaterThan(MarkdownBlockParser.cacheStats().count, 0)
        XCTAssertGreaterThan(ThreadInlineMarkdownRenderer.attributedCacheStats().count, 0)

        // Pre-cutover memory warning must clear URLCache & parser caches WITHOUT initializing LiveGoatCoreClient.
        _ = bootstrap.handleMemoryWarning(urlCache: testCache)
        XCTAssertEqual(bridgeCreatedCount.value, 0, "Pre-cutover memory warning must not lazily initialize LiveGoatCoreClient")
        XCTAssertEqual(spyBridge.trimCount, 0)
        XCTAssertEqual(testCache.removeAllCount, 1)
        XCTAssertEqual(InlineMarkdownParser.cacheStats().count, 0)
        XCTAssertEqual(MarkdownBlockParser.cacheStats().count, 0)
        XCTAssertEqual(ThreadInlineMarkdownRenderer.attributedCacheStats().count, 0)

        // Post-cutover memory warning trims Rust bridge + evicts URLCache + clears parser caches.
        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        _ = try await bootstrap.coreClient.loadWorkspaceSnapshot()
        XCTAssertEqual(bridgeCreatedCount.value, 1)

        _ = InlineMarkdownParser.parseCached("Another **cached** line")
        _ = MarkdownBlockParser.parseCached("## Subheading")

        let trimReport = bootstrap.handleMemoryWarning(urlCache: testCache)
        XCTAssertEqual(trimReport.freedBytes, 4_096)
        XCTAssertEqual(spyBridge.trimCount, 1)
        XCTAssertEqual(testCache.removeAllCount, 2)
        XCTAssertEqual(InlineMarkdownParser.cacheStats().count, 0)
        XCTAssertEqual(MarkdownBlockParser.cacheStats().count, 0)
    }

    func testSuspensionDriverWiresTenSecondPeerReleaseThirtySecondDirectCloseAndLowPowerMode() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let backend = CountingKeychainBackend()
        let nativeStore = NativePairedMachineStore(backend: backend, accessGroup: GoatAppIdentity.preview.keychainAccessGroup)
        nativeStore.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-active",
                nodeID: Self.sampleNodeA,
                displayName: "Active Mac",
                remoteNoisePubB64: Self.samplePubA,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
            PersistedPairedMachineRecord(
                environmentID: "env-secondary",
                nodeID: Self.sampleNodeB,
                displayName: "Secondary Mac",
                remoteNoisePubB64: Self.samplePubA,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        nativeStore.saveActiveMachineID("env-active")

        let center = NotificationCenter()
        let powerNotification = Notification.Name("test.suspension.powerStateDidChange")
        let names = SuspensionLifecycleNotifications(
            willResignActive: Notification.Name("test.suspension.willResignActive"),
            didEnterBackground: Notification.Name("test.suspension.didEnterBackground"),
            willEnterForeground: Notification.Name("test.suspension.willEnterForeground"),
            didBecomeActive: Notification.Name("test.suspension.didBecomeActive"),
            powerStateDidChange: powerNotification
        )
        let graceScheduler = ManualTimerScheduler()
        let marksScheduler = ManualTimerScheduler()
        let lowPowerFlag = SendableBox(false)
        let observedMarks = SendableBox<[(Int, Bool)]>([])
        let observedPower = SendableBox<[Bool]>([])

        let spyBridge = PushAndTrimSpyBridge()
        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: CountingCatalogProvider(),
            cacheDirectoryOverride: dir,
            bridgeFactory: { _, _, _ in spyBridge },
            graceScheduler: graceScheduler,
            marksScheduler: marksScheduler,
            notificationCenter: center,
            suspensionNotifications: names,
            lowPowerModeProvider: { lowPowerFlag.value },
            onQuiesceMark: { markMs, lowPower in
                observedMarks.mutate { $0.append((markMs, lowPower)) }
            },
            onLowPowerModeChanged: { lowPower in
                observedPower.mutate { $0.append(lowPower) }
            }
        )
        bootstrap.suspensionDriver.handleDidFinishLaunching(inBackground: false)
        defer { bootstrap.suspensionDriver.stopObservingLifecycle() }

        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        _ = try await bootstrap.coreClient.loadWorkspaceSnapshot()
        let liveClient = try XCTUnwrap(bootstrap.existingLiveClientIfInitialized() as? LiveGoatCoreClient)
        // Only the home machine dials on load (two-socket governor); connecting another one is an explicit user action.
        _ = try await liveClient.reconnectMachine(id: "env-secondary")

        let sockActive = try XCTUnwrap(spyBridge.inner.openedSockets.first(where: { $0.socketID.contains("env-active") })?.socketID)
        let sockSecondary = try XCTUnwrap(spyBridge.inner.openedSockets.first(where: { $0.socketID.contains("env-secondary") })?.socketID)
        spyBridge.inner.triggerWake(with: NativeChangeBatch(changes: [
            .socketStateChanged(environmentID: "env-active", socketID: sockActive, state: "connected", detail: nil),
            .socketStateChanged(environmentID: "env-secondary", socketID: sockSecondary, state: "connected", detail: nil),
        ], hasMore: false))
        await liveClient.waitForDrainIdle()
        XCTAssertEqual(Set(liveClient.connectedEnvironmentIDs()), Set(["env-active", "env-secondary"]))

        // Enter background -> fire 10s peer-release mark: closes secondary socket only, keeps active socket, trims memory.
        center.post(name: names.willResignActive, object: nil)
        center.post(name: names.didEnterBackground, object: nil)
        marksScheduler.fire(matchingDelay: 10.0)

        XCTAssertEqual(observedMarks.value.map(\.0), [10_000])
        XCTAssertEqual(liveClient.connectedEnvironmentIDs(), ["env-active"])
        XCTAssertTrue(spyBridge.closedSockets.contains(where: { $0.socketID == sockSecondary && $0.reason == "background-peer-release" }))
        XCTAssertEqual(spyBridge.trimCount, 1)

        // Fire 30s direct-close mark: closes remaining active socket and trims memory again.
        marksScheduler.fire(matchingDelay: 30.0)
        XCTAssertEqual(observedMarks.value.map(\.0), [10_000, 30_000])
        XCTAssertTrue(liveClient.connectedEnvironmentIDs().isEmpty)
        XCTAssertTrue(spyBridge.closedSockets.contains(where: { $0.socketID == sockActive && $0.reason == "background-direct-close" }))
        XCTAssertEqual(spyBridge.trimCount, 2)

        // Low Power Mode toggle fires wired callback and trims memory when enabled.
        lowPowerFlag.set(true)
        center.post(name: powerNotification, object: nil)
        XCTAssertEqual(observedPower.value, [true])
        XCTAssertEqual(spyBridge.trimCount, 3)

        lowPowerFlag.set(false)
        center.post(name: powerNotification, object: nil)
        XCTAssertEqual(observedPower.value, [true, false])
        XCTAssertEqual(spyBridge.trimCount, 3)
    }

    // MARK: - 3. Priority Inbox, APNs Push Lifecycle, Presence, Bot Deep Links & Keychain -34018

    @MainActor
    func testPriorityInboxFiltersNonOpenClampedAcceptAlwaysAndExternalSendWarning() async throws {
        let spyBridge = PushAndTrimSpyBridge()
        let store = NativePairedMachineStore(backend: CountingKeychainBackend())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-hub",
                nodeID: Self.sampleNodeA,
                displayName: "Hub",
                remoteNoisePubB64: Self.samplePubA,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(bridge: spyBridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        let socketID = try XCTUnwrap(spyBridge.inner.openedSockets.first?.socketID)
        spyBridge.inner.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: "env-hub", socketID: socketID, state: "connected", detail: nil)],
            hasMore: false
        ))
        await client.waitForDrainIdle()

        let inboxFrame = """
        {
          "type": "inbox",
          "items": [
            {
              "id": "answered-item",
              "source": "pending_request",
              "kind": "approval",
              "status": "answered",
              "title": "Already answered",
              "from": { "threadId": "thr-1" },
              "pending": { "threadId": "thr-1", "requestId": "req-old", "questions": [] }
            },
            {
              "id": "expired-item",
              "source": "decision",
              "kind": "decision",
              "status": "expired",
              "title": "Expired decision",
              "from": { "threadId": "thr-1" }
            },
            {
              "id": "open-approval-always",
              "source": "pending_request",
              "kind": "approval",
              "status": "open",
              "title": "Send external email",
              "externalSendWarning": "Sends outside your workspace",
              "from": { "threadId": "thr-2" },
              "options": [
                { "id": "accept", "label": "Allow once" },
                { "id": "accept_always", "label": "Always allow" },
                { "id": "decline", "label": "Decline" }
              ],
              "pending": { "threadId": "thr-2", "requestId": "req-ext", "questions": [] }
            },
            {
              "id": "truncated-decision",
              "source": "decision",
              "kind": "decision",
              "status": "open",
              "truncated": true,
              "title": "Truncated decision",
              "context": "Cut on wire",
              "options": [{ "id": "opt-1", "label": "Option 1" }],
              "from": { "threadId": "thr-3" }
            },
            {
              "id": "clamped-approval",
              "source": "pending_request",
              "kind": "approval",
              "status": "open",
              "clamped": true,
              "title": "Legacy clamped approval",
              "from": { "threadId": "thr-3" },
              "pending": { "threadId": "thr-3", "requestId": "req-clamped", "questions": [] }
            }
          ]
        }
        """
        spyBridge.inner.inboundFrameHandler?("env-hub", socketID, inboxFrame)
        let snapshot = try await client.loadWorkspaceSnapshot()

        XCTAssertNil(snapshot.inboxItems.first(where: { $0.id == "answered-item" }))
        XCTAssertNil(snapshot.inboxItems.first(where: { $0.id == "expired-item" }))

        let approval = try XCTUnwrap(snapshot.inboxItems.first(where: { $0.id == "open-approval-always" }))
        XCTAssertTrue(approval.canOperate)
        XCTAssertEqual(approval.approval?.externalSendWarning, "Sends outside your workspace")
        XCTAssertEqual(approval.approval?.options.map(\.decision), [.accept, .decline], "the host refuses acceptAlways for an approval")

        let truncated = try XCTUnwrap(snapshot.inboxItems.first(where: { $0.id == "truncated-decision" }))
        XCTAssertFalse(truncated.canOperate, "Wire-truncated (`truncated: true`) inbox items must disable inline operation")
        let clampedApproval = try XCTUnwrap(snapshot.inboxItems.first(where: { $0.id == "clamped-approval" }))
        XCTAssertFalse(clampedApproval.canOperate, "Legacy `clamped: true` inbox items must also disable inline operation")

        let vm = InboxViewModel()
        let submittedTruncated = await vm.submitDecision(item: truncated, using: client)
        XCTAssertFalse(submittedTruncated, "InboxViewModel must refuse submitting a non-operable/truncated item")
        vm.stageApproval(item: clampedApproval, action: .approve, queue: [clampedApproval], client: client)
        XCTAssertTrue(vm.stagedUndoLabels.isEmpty, "stageApproval must refuse non-operable/truncated items")
        XCTAssertTrue(spyBridge.inner.recordedRPCs.filter { $0.method == "resolve_request" }.isEmpty)

        // Paused secret & handoff items must also fail closed in InboxViewModel.
        let pausedSecret = InboxDecisionItem(
            id: "sec-paused",
            threadID: "env-hub::thr-4",
            kind: .secret,
            title: "Token",
            summary: "Need token",
            requiresBiometricApproval: false,
            machineID: "env-hub",
            secret: InboxSecretRequest(label: "API Key", reason: "Auth", requestKind: .value),
            canOperate: true,
            isPaused: true
        )
        let pausedHandoff = InboxDecisionItem(
            id: "ho-paused",
            threadID: "env-hub::thr-4",
            kind: .handoff,
            title: "Browser step",
            summary: "Complete login",
            requiresBiometricApproval: false,
            machineID: "env-hub",
            handoff: InboxHandoffRequest(title: "Login", reason: "2FA", target: .browser, kindLabel: "handoff", stateLabel: "waiting", canCancel: true),
            canOperate: false,
            isPaused: false
        )
        var secretCalls = 0
        var handoffCalls = 0
        let routes = InboxRoutes(
            openDecisionInbox: nil,
            openMachines: nil,
            openAddEnvironment: nil,
            openThread: { _, _ in },
            machineFilterID: { nil },
            answerUserInput: nil,
            answerSecretRequest: { _, _ in secretCalls += 1 },
            respondHandoff: { _, _ in handoffCalls += 1 }
        )
        vm.secretValues[pausedSecret.id] = "secret-val"
        let secretSent = await vm.submitSecret(item: pausedSecret, routes: routes, declined: false)
        let handoffSent = await vm.respondHandoff(item: pausedHandoff, response: .review, routes: routes)
        XCTAssertFalse(secretSent)
        XCTAssertFalse(handoffSent)
        XCTAssertEqual(secretCalls, 0)
        XCTAssertEqual(handoffCalls, 0)
    }

    func testApnsPushLifecycleReplaysPreCutoverTokenPrefersEntitlementAndUnregistersOnRemoval() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let backend = CountingKeychainBackend()
        let nativeStore = NativePairedMachineStore(backend: backend, accessGroup: GoatAppIdentity.preview.keychainAccessGroup)
        nativeStore.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-a",
                nodeID: Self.sampleNodeA,
                displayName: "Host A",
                remoteNoisePubB64: Self.samplePubA,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
            PersistedPairedMachineRecord(
                environmentID: "env-b",
                nodeID: Self.sampleNodeB,
                displayName: "Host B",
                remoteNoisePubB64: Self.samplePubA,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])

        let spyBridge = PushAndTrimSpyBridge()
        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoOpTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: CountingCatalogProvider(),
            cacheDirectoryOverride: dir,
            bridgeFactory: { _, _, _ in spyBridge }
        )

        // APNs token + presence arrive BEFORE cutover completes; must replay when LiveGoatCoreClient resolves.
        bootstrap.recordPendingApnsToken(hex: "AABBCCDD00112233", environment: "sandbox")
        bootstrap.recordPendingPresence(ClientPresenceState(focused: true, visible: true, mode: "inbox"))
        XCTAssertNil(bootstrap.existingLiveClientIfInitialized())

        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        _ = try await bootstrap.coreClient.loadWorkspaceSnapshot()
        let liveClient = try XCTUnwrap(bootstrap.existingLiveClientIfInitialized() as? LiveGoatCoreClient)
        // Only the home machine dials on load (two-socket governor); connecting another one is an explicit user action.
        _ = try await liveClient.reconnectMachine(id: "env-b")

        let sockA = try XCTUnwrap(spyBridge.inner.openedSockets.first(where: { $0.socketID.contains("env-a") })?.socketID)
        let sockB = try XCTUnwrap(spyBridge.inner.openedSockets.first(where: { $0.socketID.contains("env-b") })?.socketID)
        spyBridge.inner.triggerWake(with: NativeChangeBatch(changes: [
            .socketStateChanged(environmentID: "env-a", socketID: sockA, state: "connected", detail: nil),
            .socketStateChanged(environmentID: "env-b", socketID: sockB, state: "connected", detail: nil),
        ], hasMore: false))
        await liveClient.waitForDrainIdle()

        // Replayed pre-cutover presence mode="inbox" must be sent on initial socket connect!
        let presenceFrames = spyBridge.inner.rawFramesSent.compactMap { parseJSON($0.text) }
            .filter { ($0["type"] as? String) == "set_client_presence" }
        XCTAssertTrue(presenceFrames.contains(where: { ($0["mode"] as? String) == "inbox" }))

        // env-a advertises empty entitlement while env-b for same push account advertises non-empty entitlement.
        spyBridge.inner.inboundFrameHandler?("env-a", sockA, """
        {
          "type": "phone_hello",
          "environmentId": "env-a",
          "label": "Host A",
          "push": { "baseUrl": "https://push.trygoat.ai", "accountId": "acct-shared", "entitlement": "" }
        }
        """)
        spyBridge.inner.inboundFrameHandler?("env-b", sockB, """
        {
          "type": "phone_hello",
          "environmentId": "env-b",
          "label": "Host B",
          "push": { "baseUrl": "https://push.trygoat.ai", "accountId": "acct-shared", "entitlement": "ent-live-token" }
        }
        """)
        await liveClient.waitForPushRegistrationIdle()
        XCTAssertFalse(spyBridge.registered.isEmpty)
        XCTAssertEqual(spyBridge.registered.first?.pushToken, "aabbccdd00112233")
        XCTAssertEqual(spyBridge.registered.first?.environment, "sandbox")

        // Remove env-a -> env-b still references acct-shared, so NO unregistration yet.
        _ = try await liveClient.removeMachine(id: "env-a")
        await liveClient.waitForPushRegistrationIdle()
        XCTAssertTrue(spyBridge.unregistered.isEmpty, "Must not unregister shared push account while another paired machine uses it")

        // Remove env-b (last machine for acct-shared) -> MUST call unregisterPushDevice!
        _ = try await liveClient.removeMachine(id: "env-b")
        await liveClient.waitForPushRegistrationIdle()
        XCTAssertEqual(spyBridge.unregistered.count, 1)
        XCTAssertEqual(spyBridge.unregistered.first?.baseUrl, "https://push.trygoat.ai")
        XCTAssertEqual(spyBridge.unregistered.first?.accountId, "acct-shared")
    }

    func testPresenceScopesActiveThreadsPerEnvironmentClearsWhenUnfocusedAndDeduplicates() async throws {
        let spyBridge = PushAndTrimSpyBridge()
        let store = NativePairedMachineStore(backend: CountingKeychainBackend())
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-a",
                nodeID: Self.sampleNodeA,
                displayName: "Host A",
                remoteNoisePubB64: Self.samplePubA,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
            PersistedPairedMachineRecord(
                environmentID: "env-b",
                nodeID: Self.sampleNodeB,
                displayName: "Host B",
                remoteNoisePubB64: Self.samplePubA,
                relays: ["wss://relay.goat.si"],
                direct: [],
                hostAddress: "wss://relay.goat.si",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])
        let client = LiveGoatCoreClient(bridge: spyBridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        // Only the home machine dials on load (two-socket governor); connecting another one is an explicit user action.
        _ = try await client.reconnectMachine(id: "env-b")
        let sockA = try XCTUnwrap(spyBridge.inner.openedSockets.first(where: { $0.socketID.contains("env-a") })?.socketID)
        let sockB = try XCTUnwrap(spyBridge.inner.openedSockets.first(where: { $0.socketID.contains("env-b") })?.socketID)
        spyBridge.inner.triggerWake(with: NativeChangeBatch(changes: [
            .socketStateChanged(environmentID: "env-a", socketID: sockA, state: "connected", detail: nil),
            .socketStateChanged(environmentID: "env-b", socketID: sockB, state: "connected", detail: nil),
        ], hasMore: false))
        await client.waitForDrainIdle()

        // Presence with thread belonging to env-a must ONLY report activeThreadIds on sockA (never sockB).
        let stateOnA = ClientPresenceState(
            focused: true,
            visible: true,
            mode: "threads",
            activeThreadIDs: ["env-a::thr-42"]
        )
        client.updateClientPresence(stateOnA)
        let sentCountAfterFirst = spyBridge.inner.rawFramesSent.count
        // Identical duplicate presence must be deduplicated cleanly (zero extra frames).
        client.updateClientPresence(stateOnA)
        XCTAssertEqual(spyBridge.inner.rawFramesSent.count, sentCountAfterFirst, "Duplicate identical presence must not re-send")

        let lastA = spyBridge.inner.rawFramesSent.last(where: { $0.socketID == sockA && ($0.text.contains("set_client_presence")) })
        let lastB = spyBridge.inner.rawFramesSent.last(where: { $0.socketID == sockB && ($0.text.contains("set_client_presence")) })
        XCTAssertEqual(parseJSON(lastA?.text)?["activeThreadIds"] as? [String], ["thr-42"])
        XCTAssertNil(parseJSON(lastB?.text)?["activeThreadIds"], "Thread from env-a must not leak into env-b presence")

        // Unfocused/backgrounded presence must drop activeThreadIds so host push alerts are not suppressed.
        client.updateClientPresence(ClientPresenceState(
            focused: false,
            visible: false,
            mode: "threads",
            activeThreadIDs: ["env-a::thr-42"]
        ))
        let bgA = spyBridge.inner.rawFramesSent.last(where: { $0.socketID == sockA && ($0.text.contains("set_client_presence")) })
        XCTAssertNil(parseJSON(bgA?.text)?["activeThreadIds"], "Unfocused presence must omit activeThreadIds")
        XCTAssertEqual(parseJSON(bgA?.text)?["focused"] as? Bool, false)
    }

    func testBotDeepLinksPreserveBotIdAndEnvironmentIdFromURLsAndNotifications() throws {
        XCTAssertEqual(GoatDeepLink.parse(URL(string: "goat2://bot")!), .detail(.goatBot()))
        XCTAssertEqual(GoatDeepLink.parse(URL(string: "goat2://bots")!), .tab(.bots))
        XCTAssertEqual(
            GoatDeepLink.parse(URL(string: "goat2://bot/env-studio/researcher")!),
            .detail(.goatBot(botId: "researcher", rosterEnvironmentId: "env-studio"))
        )
        XCTAssertEqual(
            GoatDeepLink.parse(URL(string: "goat2://bots/env-studio/researcher")!),
            .detail(.goatBot(botId: "researcher", rosterEnvironmentId: "env-studio"))
        )
        XCTAssertEqual(
            GoatDeepLink.parse(URL(string: "goat2://bot?botId=researcher&environmentId=env-studio")!),
            .detail(.goatBot(botId: "researcher", rosterEnvironmentId: "env-studio"))
        )
        XCTAssertEqual(
            GoatDeepLink.parse(URL(string: "goat2://bot?bot_id=ops&rosterEnvironmentId=env-mbp")!),
            .detail(.goatBot(botId: "ops", rosterEnvironmentId: "env-mbp"))
        )
        // Incomplete bot links fall back safely to the Bots tab.
        XCTAssertEqual(GoatDeepLink.parse(URL(string: "goat2://bots/env-studio")!), .tab(.bots))
        XCTAssertEqual(GoatDeepLink.parse(URL(string: "goat2://bot//researcher")!), .tab(.bots))

        // Notification userInfo carrying botId preserves both botId and environmentId.
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo([
                "botId": "researcher",
                "environmentId": "env-studio",
                "kind": "bot_reply",
            ]),
            .detail(.goatBot(botId: "researcher", rosterEnvironmentId: "env-studio"))
        )
        XCTAssertEqual(
            GoatDeepLink.fromNotificationUserInfo(["bot_id": "goat"]),
            .detail(.goatBot(botId: "goat", rosterEnvironmentId: nil))
        )
    }

    func testKeychainMinus34018ExplicitGroupFallbackAndPersistentFailClosedHardening() {
        let sampleRecord = PersistedPairedMachineRecord(
            environmentID: "env-alpha",
            nodeID: Self.sampleNodeA,
            displayName: "Alpha",
            remoteNoisePubB64: Self.samplePubA,
            relays: ["wss://relay.goat.si"],
            direct: [],
            hostAddress: "wss://relay.goat.si",
            routeKindRaw: ConnectionRouteKind.penRelay.rawValue
        )

        // 1. Explicit accessGroup returns -34018, default accessGroup succeeds -> falls back cleanly.
        let fallbackBackend = CountingKeychainBackend()
        fallbackBackend.failExplicitGroupWithStatus = errSecMissingEntitlement
        let fallbackStore = NativePairedMachineStore(
            backend: fallbackBackend,
            accessGroup: GoatAppIdentity.preview.keychainAccessGroup
        )
        XCTAssertTrue(fallbackStore.savePairedMachinesIfAbsent([sampleRecord]))
        XCTAssertTrue(fallbackStore.isUsingDefaultAccessGroupFallback)
        XCTAssertTrue(fallbackStore.savePhoneNoiseKeyB64("noise-priv-key", forKeyRef: "goat.native.cloud.identity.1"))
        XCTAssertTrue(fallbackStore.deletePhoneNoiseKey(forKeyRef: "goat.native.cloud.identity.1"))

        // 2. Persistent -34018 on BOTH explicit and default access groups -> FAIL CLOSED!
        let hardFailBackend = CountingKeychainBackend()
        hardFailBackend.failAllWithStatus = errSecMissingEntitlement
        let hardFailStore = NativePairedMachineStore(
            backend: hardFailBackend,
            accessGroup: GoatAppIdentity.preview.keychainAccessGroup
        )
        XCTAssertFalse(
            hardFailStore.savePairedMachinesIfAbsent([sampleRecord]),
            "savePairedMachinesIfAbsent must fail closed on persistent -34018"
        )
        XCTAssertTrue(
            hardFailStore.loadPairedMachines().isEmpty,
            "Failed savePairedMachinesIfAbsent must not poison memoryCache"
        )
        XCTAssertFalse(hardFailStore.saveActiveMachineIDIfAbsent("env-alpha"))
        XCTAssertFalse(hardFailStore.savePhoneNoiseKeyB64("noise-priv-key", forKeyRef: "goat.native.cloud.identity.1"))
        XCTAssertFalse(hardFailStore.deletePhoneNoiseKey(forKeyRef: "goat.native.cloud.identity.1"))
        XCTAssertEqual(hardFailStore.persistedMachinesKeyLookup(), .osError(errSecMissingEntitlement))

        let hydration = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState: .noLegacyData,
            store: hardFailStore,
            localCatalogMetadataProvider: nil
        )
        XCTAssertEqual(hydration.source, "keychain_error")
        XCTAssertFalse(hydration.didPersist)
        XCTAssertTrue(hydration.machines.isEmpty)
    }

    // MARK: - 4. Google OAuth Invalid Callback URL Root Fix (`LiveCloudAccountClient.swift`)

    func testCloudOAuthCallbackVerifierCanonicalizesBenignArtifactsCrossChecksFFIAndFailsClosed() throws {
        let state = "abcdefghijklmnop12345678"
        let redirect = "goat2-native://oauth/callback"

        enum MockFFIError: Error {
            case invalidCallback
            case locked
        }

        // Strict mock mirroring Rust `crates/goat2-client-core/src/cloud_auth/validator.rs`:
        // rejects `#` (even empty), rejects `/callback/`, and optionally simulates older xcframework
        // allowlist lacking `goat2-native`.
        func runMockRustValidator(
            callbackURL: String,
            expectedRedirectURI: String,
            expectedState: String,
            allowNativeSchemes: Bool
        ) throws -> String {
            let allowed = allowNativeSchemes
                ? Set(["goat2", "goat2-dev", "goat2-preview", "goat2-native", "goat2-native-dev"])
                : Set(["goat2", "goat2-dev", "goat2-preview"])
            guard let exp = URLComponents(string: expectedRedirectURI),
                  let expScheme = exp.scheme?.lowercased(),
                  allowed.contains(expScheme),
                  let parsed = URLComponents(string: callbackURL),
                  parsed.scheme?.lowercased() == expScheme,
                  parsed.host?.lowercased() == "oauth",
                  parsed.path == "/callback",
                  parsed.fragment == nil else {
                throw MockFFIError.invalidCallback
            }
            let items = parsed.queryItems ?? []
            let st = items.first(where: { $0.name == "state" })?.value ?? ""
            guard st == expectedState else { throw MockFFIError.invalidCallback }
            guard let code = items.first(where: { $0.name == "handoff" || $0.name == "code" || $0.name == "handoff_code" })?.value,
                  !code.isEmpty else {
                throw MockFFIError.invalidCallback
            }
            return code
        }

        // 1. Bare trailing `#` fragment from Google OAuth / Safari redirect (previously hit Rust InvalidCallback!)
        let trailingHashURL = "goat2-native://oauth/callback?state=\(state)&handoff=g2h_trailing_hash#"
        XCTAssertThrowsError(
            try runMockRustValidator(callbackURL: trailingHashURL, expectedRedirectURI: redirect, expectedState: state, allowNativeSchemes: true),
            "Baseline Rust validator rejects bare trailing #"
        )
        let codeFromHash = try CloudOAuthCallbackVerifier.verifyWithFFIBridge(
            callbackURL: trailingHashURL,
            expectedRedirectURI: redirect,
            expectedState: state,
            isInvalidCallbackError: { ($0 as? MockFFIError) == .invalidCallback },
            ffiVerify: { cb, redir, st in
                try runMockRustValidator(callbackURL: cb, expectedRedirectURI: redir, expectedState: st, allowNativeSchemes: true)
            }
        )
        XCTAssertEqual(codeFromHash, "g2h_trailing_hash")

        // 2. Trailing slash `/callback/` + uppercase scheme/host + bare `#`
        let trailingSlashURL = "GOAT2-NATIVE://OAUTH/callback/?state=\(state)&handoff=g2h_slash_ok#"
        let codeFromSlash = try CloudOAuthCallbackVerifier.verifyWithFFIBridge(
            callbackURL: trailingSlashURL,
            expectedRedirectURI: redirect,
            expectedState: state,
            isInvalidCallbackError: { ($0 as? MockFFIError) == .invalidCallback },
            ffiVerify: { cb, redir, st in
                try runMockRustValidator(callbackURL: cb, expectedRedirectURI: redir, expectedState: st, allowNativeSchemes: true)
            }
        )
        XCTAssertEqual(codeFromSlash, "g2h_slash_ok")

        // 3. Stale xcframework lacking `goat2-native` in ALLOWED_OAUTH_SCHEMES succeeds via canonical parity check
        let codeFromStaleFFI = try CloudOAuthCallbackVerifier.verifyWithFFIBridge(
            callbackURL: "goat2-native://oauth/callback?state=\(state)&handoff=g2h_stale_ffi",
            expectedRedirectURI: redirect,
            expectedState: state,
            isInvalidCallbackError: { ($0 as? MockFFIError) == .invalidCallback },
            ffiVerify: { cb, redir, st in
                try runMockRustValidator(callbackURL: cb, expectedRedirectURI: redir, expectedState: st, allowNativeSchemes: false)
            }
        )
        XCTAssertEqual(codeFromStaleFFI, "g2h_stale_ffi")

        // 4. Negative fail-closed security proofs: non-empty fragment, extra path, wrong scheme, bad state, error, duplicates, mismatch.
        XCTAssertThrowsError(try CloudOAuthCallbackVerifier.verify(
            callbackURL: "goat2-native://oauth/callback?state=\(state)&handoff=g2h_ok#nonempty",
            expectedRedirectURI: redirect,
            expectedState: state
        )) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "unexpected URL fragment"))
        }

        XCTAssertThrowsError(try CloudOAuthCallbackVerifier.verify(
            callbackURL: "goat2-native://oauth/callback/extra?state=\(state)&handoff=g2h_ok",
            expectedRedirectURI: redirect,
            expectedState: state
        )) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "redirect URI mismatch"))
        }

        XCTAssertThrowsError(try CloudOAuthCallbackVerifier.verify(
            callbackURL: "goat2-dev://oauth/callback?state=\(state)&handoff=g2h_ok",
            expectedRedirectURI: redirect,
            expectedState: state
        )) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "redirect URI mismatch"))
        }

        XCTAssertThrowsError(try CloudOAuthCallbackVerifier.verify(
            callbackURL: "goat2-native://oauth/callback?state=wrong-state-value-123456&handoff=g2h_secret_never_echo",
            expectedRedirectURI: redirect,
            expectedState: state
        )) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "state mismatch"))
            XCTAssertFalse(error.localizedDescription.contains("g2h_secret_never_echo"))
        }

        XCTAssertThrowsError(try CloudOAuthCallbackVerifier.verify(
            callbackURL: "goat2-native://oauth/callback?state=\(state)&error=access_denied",
            expectedRedirectURI: redirect,
            expectedState: state
        )) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "sign-in was declined"))
        }

        XCTAssertThrowsError(try CloudOAuthCallbackVerifier.verify(
            callbackURL: "goat2-native://oauth/callback?state=\(state)&handoff=a&handoff=b",
            expectedRedirectURI: redirect,
            expectedState: state
        )) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "duplicate handoff parameter"))
        }

        XCTAssertThrowsError(try CloudOAuthCallbackVerifier.verify(
            callbackURL: "goat2-native://oauth/callback?state=\(state)",
            expectedRedirectURI: redirect,
            expectedState: state
        )) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "missing handoff code"))
        }

        // Unicode C1 control / line-separator characters in handoff code must fail closed (matching Rust validator.rs).
        XCTAssertThrowsError(try CloudOAuthCallbackVerifier.verify(
            callbackURL: "goat2-native://oauth/callback?state=\(state)&handoff=g2h_%C2%85bad",
            expectedRedirectURI: redirect,
            expectedState: state
        )) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "invalid handoff code format"))
        }

        // FFI returning a mismatched code must fail closed!
        XCTAssertThrowsError(try CloudOAuthCallbackVerifier.verifyWithFFIBridge(
            callbackURL: "goat2-native://oauth/callback?state=\(state)&handoff=g2h_real",
            expectedRedirectURI: redirect,
            expectedState: state,
            isInvalidCallbackError: { ($0 as? MockFFIError) == .invalidCallback },
            ffiVerify: { _, _, _ in "g2h_tampered" }
        )) { error in
            XCTAssertEqual(error as? MobileLoginError, .callbackVerificationFailed(reason: "callback code mismatch"))
        }

        // Non-InvalidCallback FFI errors (e.g. SecretStoreLocked) must propagate without fallback.
        XCTAssertThrowsError(try CloudOAuthCallbackVerifier.verifyWithFFIBridge(
            callbackURL: "goat2-native://oauth/callback?state=\(state)&handoff=g2h_real",
            expectedRedirectURI: redirect,
            expectedState: state,
            isInvalidCallbackError: { ($0 as? MockFFIError) == .invalidCallback },
            ffiVerify: { _, _, _ in throw MockFFIError.locked }
        )) { error in
            XCTAssertEqual(error as? MockFFIError, .locked)
        }
    }
}
