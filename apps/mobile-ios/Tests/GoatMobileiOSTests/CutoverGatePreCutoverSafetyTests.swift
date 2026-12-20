import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// P0 Class C4 regression suite verifying that NO synchronous capability getter, property, or
/// helper on `CutoverGatedGoatCoreClient`, `DeferredLiveGoatCoreClient`, `GoatAppBootstrap`, or
/// `CutoverMachineHydrator` can construct `LiveGoatCoreClient`, open SQLite, read catalog DBs,
/// or write Keychain before `BootstrapCutoverGate` has reached `.completed` or `.noLegacyData`.
final class CutoverGatePreCutoverSafetyTests: XCTestCase {

    private final class SpyCatalogProvider: LocalCatalogMetadataProvider, @unchecked Sendable {
        private let lock = NSLock()
        private var _readCount = 0
        let envelopeJSON: String?

        init(envelopeJSON: String?) {
            self.envelopeJSON = envelopeJSON
        }

        var readCount: Int { lock.withLock { _readCount } }

        func readCatalogMetadataEnvelopeJSON() throws -> String? {
            lock.withLock { _readCount += 1 }
            return envelopeJSON
        }
    }

    private final class SpyKeychainBackend: KeychainStorageBackend, @unchecked Sendable {
        private let lock = NSLock()
        private var items: [String: Data] = [:]
        var simulateInteractionNotAllowed = false
        var simulateWriteError: OSStatus?
        private var _readCount = 0
        private var _writeCount = 0
        private var _writtenKeys: [String] = []

        var readCount: Int { lock.withLock { _readCount } }
        var writeCount: Int { lock.withLock { _writeCount } }
        var writtenKeys: [String] { lock.withLock { _writtenKeys } }

        private func slot(_ service: String, _ account: Data) -> String {
            "\(service)::\(String(decoding: account, as: UTF8.self))"
        }

        func seed(service: String, account: String, value: String) {
            lock.withLock {
                items["\(service)::\(account)"] = Data(value.utf8)
            }
        }

        func seedLegacyExpo(service: String, logicalKey: String, value: String) {
            seed(service: service, account: logicalKey, value: value)
        }

        func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome {
            lock.withLock {
                _readCount += 1
                if simulateInteractionNotAllowed { return .interactionNotAllowed }
                if let data = items[slot(query.service, query.accountData)] {
                    return .found(data)
                }
                return .notFound
            }
        }

        func upsert(_ item: NativeKeychainWriteItem) -> OSStatus {
            lock.withLock {
                _writeCount += 1
                let k = String(decoding: item.accountData, as: UTF8.self)
                _writtenKeys.append(k)
                if let err = simulateWriteError { return err }
                items[slot(item.service, item.accountData)] = item.valueData
                return errSecSuccess
            }
        }

        func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus {
            lock.withLock {
                _writeCount += 1
                let k = String(decoding: item.accountData, as: UTF8.self)
                _writtenKeys.append(k)
                if let err = simulateWriteError { return err }
                let s = slot(item.service, item.accountData)
                if items[s] != nil { return errSecDuplicateItem }
                items[s] = item.valueData
                return errSecSuccess
            }
        }

        func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus {
            lock.withLock {
                _ = items.removeValue(forKey: slot(query.service, query.accountData))
                return errSecSuccess
            }
        }
    }

    private final class AtomicCounter: @unchecked Sendable {
        private let lock = NSLock()
        private var _value = 0
        var value: Int { lock.withLock { _value } }
        func increment() { lock.withLock { _value += 1 } }
    }

    private func makeTempCacheDir() -> URL {
        FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-p0-cutover-\(UUID().uuidString)", isDirectory: true)
    }

    private static let sampleNodeID = "aaaaaaaaaaaaaaaaaaaaaaaaaa"
    private static let samplePubKey = "pubKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"

    private func seedSampleLegacyMachine(in backend: SpyKeychainBackend, identity: GoatAppIdentity) {
        let legacyService = "app:no-auth"
        let pubKey = Self.samplePubKey
        let keyRef = LegacyExpoSecureStoreKeys.penNoisePrivateKey(publicKey: pubKey)
        backend.seedLegacyExpo(service: legacyService, logicalKey: LegacyExpoSecureStoreKeys.penPairingsIndex, value: #"["\#(Self.sampleNodeID)"]"#)
        backend.seedLegacyExpo(service: legacyService, logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex, value: #"["\#(Self.sampleNodeID)"]"#)
        backend.seedLegacyExpo(
            service: legacyService,
            logicalKey: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: Self.sampleNodeID),
            value: """
            {"nodeId":"\(Self.sampleNodeID)","environmentId":"env-alpha","label":"Alpha Mac","noisePub":"\(pubKey)","relays":["wss://relay.goat.si"],"direct":[],"phoneKeyRef":"\(keyRef)"}
            """
        )
        backend.seedLegacyExpo(
            service: legacyService,
            logicalKey: LegacyExpoSecureStoreKeys.penPairingKey(nodeID: Self.sampleNodeID),
            value: """
            {"current":{"key":{"publicKey":"\(pubKey)","privateKeyRef":"\(keyRef)"}}}
            """
        )
        backend.seedLegacyExpo(service: legacyService, logicalKey: keyRef, value: "c2VjcmV0LW5vaXNlLWtleQ==")
    }

    /// Exercises EVERY synchronous capability getter and sync property/method on BOTH
    /// `CutoverGatedGoatCoreClient` and `DeferredLiveGoatCoreClient` while the cutover gate is
    /// `.pending`, `.incomplete`, and `.failed`, asserting ZERO live clients created, ZERO stores
    /// opened, ZERO catalog reads, and ZERO Keychain writes.
    func testAllCapabilityGettersAndSyncPropertiesFailClosedAcrossPendingIncompleteAndFailedCutover() async throws {
        let scenarios: [(name: String, configure: (SpyKeychainBackend, MutableProtectedDataProvider, GoatAppBootstrap) async -> CutoverMigrationState)] = [
            ("pending", { _, _, bootstrap in
                await bootstrap.currentCutoverMigrationState()
            }),
            ("incomplete", { _, protectedData, bootstrap in
                _ = protectedData
                return await bootstrap.awaitCutoverMigration(waitForUnlock: false)
            }),
            ("failed", { backend, _, bootstrap in
                backend.simulateWriteError = errSecAuthFailed
                return await bootstrap.awaitCutoverMigration(waitForUnlock: false)
            }),
        ]

        for scenario in scenarios {
            let cacheDir = makeTempCacheDir()
            defer { try? FileManager.default.removeItem(at: cacheDir) }

            let identity = GoatAppIdentity.dev
            let backend = SpyKeychainBackend()
            seedSampleLegacyMachine(in: backend, identity: identity)

            let initiallyUnlocked = (scenario.name != "incomplete")
            let protectedData = MutableProtectedDataProvider(initial: initiallyUnlocked)
            let gate = ProtectedDataGate(provider: protectedData)
            let catalogSpy = SpyCatalogProvider(envelopeJSON: nil)
            let bridgeCreatedCount = AtomicCounter()

            let bootstrap = GoatAppBootstrap(
                identity: identity,
                protectedDataGate: gate,
                taskRunner: NoOpBgTaskRunner(),
                keychainBackend: backend,
                localCatalogMetadataProvider: catalogSpy,
                cacheDirectoryOverride: cacheDir,
                bridgeFactory: { _, _, _ in
                    bridgeCreatedCount.increment()
                    return FakeNativeClientBridge()
                }
            )

            let state = await scenario.configure(backend, protectedData, bootstrap)
            XCTAssertFalse(
                state.allowsClientStartup,
                "Scenario '\(scenario.name)' must keep allowsClientStartup == false (got \(state))"
            )

            let writesBefore = backend.writeCount
            let readsBefore = backend.readCount
            let catalogReadsBefore = catalogSpy.readCount

            let gatedClient = try XCTUnwrap(bootstrap.coreClient as? CutoverGatedGoatCoreClient)
            let deferredClient = try XCTUnwrap(gatedClient.underlying as? DeferredLiveGoatCoreClient)

            // 1. CutoverGatedGoatCoreClient synchronous capability getters & methods
            XCTAssertFalse(gatedClient.canLoadProjectOverview, "[\(scenario.name)] gated.canLoadProjectOverview must be false")
            XCTAssertFalse(gatedClient.canEditNotes, "[\(scenario.name)] gated.canEditNotes must be false")
            XCTAssertFalse(gatedClient.canLoadWorkspaceMedia, "[\(scenario.name)] gated.canLoadWorkspaceMedia must be false")
            XCTAssertFalse(gatedClient.canLoadMemory, "[\(scenario.name)] gated.canLoadMemory must be false")
            XCTAssertFalse(gatedClient.canLoadProviderAccounts, "[\(scenario.name)] gated.canLoadProviderAccounts must be false")
            XCTAssertFalse(gatedClient.supportsPullRequestRoutingVerification, "[\(scenario.name)] gated.supportsPullRequestRoutingVerification must be false")
            let previewGated = CutoverGatedGoatCoreClient(underlying: PreviewGoatCoreClient(), cutoverGate: gatedClient.cutoverGate)
            XCTAssertFalse(previewGated.supportsPullRequestRoutingVerification, "[\(scenario.name)] gated wrapper must answer false before cutover regardless of underlying client")
            XCTAssertNil(gatedClient.projectsManagerClient, "[\(scenario.name)] gated.projectsManagerClient must be nil")
            XCTAssertNil(gatedClient.fleetTarget(environmentId: "env-alpha"), "[\(scenario.name)] gated.fleetTarget must be nil")
            gatedClient.handleSceneDidBecomeActive()
            gatedClient.cancelActivePenPairing()

            // 2. DeferredLiveGoatCoreClient synchronous capability getters & methods directly
            XCTAssertFalse(deferredClient.canLoadProjectOverview, "[\(scenario.name)] deferred.canLoadProjectOverview must be false")
            XCTAssertFalse(deferredClient.canEditNotes, "[\(scenario.name)] deferred.canEditNotes must be false")
            XCTAssertFalse(deferredClient.canLoadWorkspaceMedia, "[\(scenario.name)] deferred.canLoadWorkspaceMedia must be false")
            XCTAssertFalse(deferredClient.canLoadMemory, "[\(scenario.name)] deferred.canLoadMemory must be false")
            XCTAssertFalse(deferredClient.canLoadProviderAccounts, "[\(scenario.name)] deferred.canLoadProviderAccounts must be false")
            XCTAssertFalse(deferredClient.supportsPullRequestRoutingVerification, "[\(scenario.name)] deferred.supportsPullRequestRoutingVerification must be false")
            XCTAssertNil(deferredClient.projectsManagerClient, "[\(scenario.name)] deferred.projectsManagerClient must be nil")
            XCTAssertNil(deferredClient.fleetTarget(environmentId: "env-alpha"), "[\(scenario.name)] deferred.fleetTarget must be nil")
            XCTAssertNil(deferredClient.resolvedClientIfReady(), "[\(scenario.name)] deferred.resolvedClientIfReady must be nil")
            deferredClient.handleSceneDidBecomeActive()
            deferredClient.cancelActivePenPairing()

            // 3. Even a direct call to resolveLiveClientPostCutover() must refuse while gate is blocked
            let refusedClient = bootstrap.resolveLiveClientPostCutover()
            XCTAssertTrue(refusedClient is UnconfiguredGoatCoreClient, "[\(scenario.name)] resolveLiveClientPostCutover must refuse")

            // Assert ZERO side effects: no bridge/client created, no SQLite directory created, no catalog read, no Keychain writes.
            XCTAssertEqual(bridgeCreatedCount.value, 0, "[\(scenario.name)] must never construct LiveGoatCoreClient/bridge")
            XCTAssertNil(bootstrap.existingLiveClientIfInitialized(), "[\(scenario.name)] must not cache any resolved client")
            XCTAssertFalse(FileManager.default.fileExists(atPath: cacheDir.path), "[\(scenario.name)] must not create SQLite cache dir")
            XCTAssertEqual(catalogSpy.readCount, catalogReadsBefore, "[\(scenario.name)] must not read catalog metadata")
            XCTAssertEqual(backend.writeCount, writesBefore, "[\(scenario.name)] must perform zero Keychain writes")
            XCTAssertEqual(backend.readCount, readsBefore, "[\(scenario.name)] must perform zero Keychain reads")
        }
    }

    /// Second lock: `CutoverMachineHydrator.hydrateIfNeeded` refuses to run unless the explicitly
    /// passed `cutoverState` is `.completed` or `.noLegacyData`.
    func testCutoverMachineHydratorRefusesNonCompletedStatesWithZeroReadsOrWrites() {
        let identity = GoatAppIdentity.dev
        let backend = SpyKeychainBackend()
        let pubKey = "pubKeyHydrate123"
        let keyRef = LegacyExpoSecureStoreKeys.penNoisePrivateKey(publicKey: pubKey)
        let nativeService = LegacyExpoSecureStoreReader.defaultNativeService
        backend.seed(service: nativeService, account: LegacyExpoSecureStoreKeys.penMachinesIndex, value: #"["\#(Self.sampleNodeID)"]"#)
        backend.seed(
            service: nativeService,
            account: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: Self.sampleNodeID),
            value: """
            {"nodeId":"\(Self.sampleNodeID)","environmentId":"env-alpha","label":"Alpha Mac","noisePub":"\(pubKey)","relays":["wss://relay.goat.si"],"direct":[],"phoneKeyRef":"\(keyRef)"}
            """
        )
        backend.seed(
            service: nativeService,
            account: LegacyExpoSecureStoreKeys.penPairingKey(nodeID: Self.sampleNodeID),
            value: """
            {"current":{"key":{"publicKey":"\(pubKey)","privateKeyRef":"\(keyRef)"}}}
            """
        )
        backend.seed(service: nativeService, account: keyRef, value: "c2VjcmV0LW5vaXNlLWtleQ==")

        let store = NativePairedMachineStore(backend: backend, accessGroup: identity.keychainAccessGroup)
        let catalogSpy = SpyCatalogProvider(envelopeJSON: nil)

        let incompleteReport = KeychainCutoverReport(
            migratedKeys: [],
            preservedExistingNativeKeys: [],
            postponedKeys: [LegacyExpoSecureStoreKeys.penMachinesIndex],
            skippedNotPresentCount: 0,
            protectedDataReady: false
        )
        let blockedStates: [CutoverMigrationState] = [
            .pending,
            .running,
            .incomplete(incompleteReport),
            .failed("errSecAuthFailed"),
        ]

        for blocked in blockedStates {
            let result = CutoverMachineHydrator.hydrateIfNeeded(
                cutoverState: blocked,
                store: store,
                localCatalogMetadataProvider: catalogSpy
            )
            XCTAssertEqual(result.source, "cutover_not_completed")
            XCTAssertTrue(result.machines.isEmpty)
            XCTAssertFalse(result.didPersist)
            XCTAssertEqual(backend.readCount, 0, "Blocked state \(blocked) must not read Keychain")
            XCTAssertEqual(backend.writeCount, 0, "Blocked state \(blocked) must not write Keychain")
            XCTAssertEqual(catalogSpy.readCount, 0, "Blocked state \(blocked) must not read SQLite catalog")
        }

        // Now pass `.completed` -> hydration succeeds and persists once.
        let completedReport = KeychainCutoverReport(
            migratedKeys: [LegacyExpoSecureStoreKeys.penMachinesIndex],
            preservedExistingNativeKeys: [],
            postponedKeys: [],
            skippedNotPresentCount: 0,
            protectedDataReady: true
        )
        let ok = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState: .completed(completedReport),
            store: store,
            localCatalogMetadataProvider: catalogSpy
        )
        XCTAssertTrue(ok.didPersist)
        XCTAssertEqual(ok.machines.map(\.environmentID), ["env-alpha"])
    }

    /// Verifies `BootstrapCutoverGate.awaitMigration` serializes concurrent startup callers so
    /// the migrator runs once instead of re-entering on every concurrent caller.
    func testBootstrapCutoverGateCoalescesConcurrentStartupCallersToSingleMigrationRun() async {
        let identity = GoatAppIdentity.dev
        let backend = SpyKeychainBackend()
        seedSampleLegacyMachine(in: backend, identity: identity)
        let protectedData = MutableProtectedDataProvider(initial: true)
        let gate = ProtectedDataGate(provider: protectedData)
        let catalogSpy = SpyCatalogProvider(envelopeJSON: nil)

        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: catalogSpy
        )

        let states = await withTaskGroup(of: (CutoverMigrationState, Bool).self) { group in
            for _ in 0..<4 {
                group.addTask {
                    let s = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
                    // Every coalesced waiter must observe committed stateBox immediately upon waking.
                    let syncAllowed = bootstrap.cutoverGate.allowsClientStartupSync
                    return (s, syncAllowed)
                }
            }
            var collected: [(CutoverMigrationState, Bool)] = []
            for await item in group {
                collected.append(item)
            }
            return collected
        }

        XCTAssertEqual(states.count, 4)
        for (state, syncAllowed) in states {
            XCTAssertTrue(state.allowsClientStartup)
            XCTAssertTrue(syncAllowed, "Every coalesced waiter must observe committed allowsClientStartupSync == true on resume")
        }
        // Only a single migration pass should have written each of the 5 migrated keys (5 writes total, never 20).
        XCTAssertEqual(
            backend.writeCount,
            5,
            "Concurrent awaitMigration callers must coalesce to 1 migrator pass (5 Keychain writes), got \(backend.writeCount)"
        )
    }

    private final class SignalingProtectedDataProvider: ProtectedDataAvailabilityProvider, @unchecked Sendable {
        private let lock = NSLock()
        private var available: Bool
        private var handlers: [@Sendable () -> Void] = []
        private var observerRegisteredWaiter: CheckedContinuation<Void, Never>?
        private var observerCount = 0

        init(initial: Bool) { self.available = initial }

        var isProtectedDataAvailable: Bool {
            lock.withLock { available }
        }

        func waitUntilObserverRegistered() async {
            await withCheckedContinuation { continuation in
                let alreadyRegistered: Bool = lock.withLock {
                    if observerCount > 0 { return true }
                    observerRegisteredWaiter = continuation
                    return false
                }
                if alreadyRegistered {
                    continuation.resume()
                }
            }
        }

        func observeAvailability(_ handler: @escaping @Sendable () -> Void) -> AnyObject {
            let waiter: CheckedContinuation<Void, Never>? = lock.withLock {
                handlers.append(handler)
                observerCount += 1
                let w = observerRegisteredWaiter
                observerRegisteredWaiter = nil
                return w
            }
            waiter?.resume()
            return NSObject()
        }

        func unlock() {
            let callbacks = lock.withLock { () -> [@Sendable () -> Void] in
                available = true
                return handlers
            }
            for cb in callbacks { cb() }
        }

        func relock() {
            lock.withLock { available = false }
        }
    }

    /// Mixed `waitForUnlock: true` + `waitForUnlock: false` while locked: `waitForUnlock: false`
    /// fails fast without hanging behind the unlock waiter, and unlocking lets `waitForUnlock: true` finish.
    func testMixedWaitForUnlockFalseFailsFastWhileTrueWaitsForUnlock() async {
        let identity = GoatAppIdentity.dev
        let backend = SpyKeychainBackend()
        seedSampleLegacyMachine(in: backend, identity: identity)
        let protectedData = SignalingProtectedDataProvider(initial: false)
        let gate = ProtectedDataGate(provider: protectedData)
        let catalogSpy = SpyCatalogProvider(envelopeJSON: nil)

        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: catalogSpy
        )

        let waitingTask = Task {
            await bootstrap.awaitCutoverMigration(waitForUnlock: true)
        }
        await protectedData.waitUntilObserverRegistered()

        // waitForUnlock: false must return immediately with .incomplete instead of hanging behind waitingTask.
        let fastState = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        XCTAssertFalse(fastState.allowsClientStartup)
        XCTAssertEqual(backend.writeCount, 0)

        // Unlock device -> waitingTask wakes and completes migration once.
        protectedData.unlock()
        let finalState = await waitingTask.value
        XCTAssertTrue(finalState.allowsClientStartup)
        XCTAssertEqual(backend.writeCount, 5)
    }

    /// Relock after initial unlock (`ProtectedDataGate.hasBecomeAvailable == true`, `isCurrentlyUnlockedNow == false`):
    /// `awaitCutoverMigration(waitForUnlock: true)` must return `.incomplete` immediately instead of spinning.
    func testWaitForUnlockReturnsIncompleteWithoutSpinningAfterRelock() async {
        let identity = GoatAppIdentity.dev
        let backend = SpyKeychainBackend()
        seedSampleLegacyMachine(in: backend, identity: identity)
        let protectedData = SignalingProtectedDataProvider(initial: true)
        let gate = ProtectedDataGate(provider: protectedData)
        let catalogSpy = SpyCatalogProvider(envelopeJSON: nil)

        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: catalogSpy
        )

        // Device launched unlocked (latch tripped), then relocks before cutover runs.
        protectedData.relock()
        let state = await bootstrap.awaitCutoverMigration(waitForUnlock: true)
        XCTAssertFalse(state.allowsClientStartup)
        if case .incomplete = state {} else {
            XCTFail("Expected .incomplete after relock, got \(state)")
        }
        XCTAssertEqual(backend.writeCount, 0)
        XCTAssertEqual(backend.readCount, 0)
    }

    /// Keychain `errSecInteractionNotAllowed` while `isProtectedDataAvailableNow == true`:
    /// `awaitCutoverMigration(waitForUnlock: true)` must return `.incomplete` after one pass instead of looping.
    func testWaitForUnlockReturnsIncompleteAfterSingleAttemptOnInteractionNotAllowedWhileUnlocked() async {
        let identity = GoatAppIdentity.dev
        let backend = SpyKeychainBackend()
        seedSampleLegacyMachine(in: backend, identity: identity)
        backend.simulateInteractionNotAllowed = true
        let protectedData = SignalingProtectedDataProvider(initial: true)
        let gate = ProtectedDataGate(provider: protectedData)
        let catalogSpy = SpyCatalogProvider(envelopeJSON: nil)

        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: catalogSpy
        )

        let state = await bootstrap.awaitCutoverMigration(waitForUnlock: true)
        XCTAssertFalse(state.allowsClientStartup)
        if case .incomplete(let report) = state {
            XCTAssertFalse(report.protectedDataReady)
        } else {
            XCTFail("Expected .incomplete on errSecInteractionNotAllowed, got \(state)")
        }
        XCTAssertEqual(backend.writeCount, 0)
        XCTAssertGreaterThan(backend.readCount, 0)
    }

    /// Positive check: after cutover completes, `projectsManagerClient` and live hydration work normally.
    func testPostCutoverCapabilitiesAndHydrationWorkAfterGateCompletes() async throws {
        let cacheDir = makeTempCacheDir()
        defer { try? FileManager.default.removeItem(at: cacheDir) }

        let identity = GoatAppIdentity.dev
        let backend = SpyKeychainBackend()
        seedSampleLegacyMachine(in: backend, identity: identity)
        let protectedData = MutableProtectedDataProvider(initial: true)
        let gate = ProtectedDataGate(provider: protectedData)
        let catalogSpy = SpyCatalogProvider(envelopeJSON: nil)
        let bridgeCreatedCount = AtomicCounter()

        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: catalogSpy,
            cacheDirectoryOverride: cacheDir,
            bridgeFactory: { _, _, _ in
                bridgeCreatedCount.increment()
                return FakeNativeClientBridge()
            }
        )

        let state = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        XCTAssertTrue(state.allowsClientStartup)
        XCTAssertEqual(bridgeCreatedCount.value, 0, "Completing cutover alone does not eagerly create bridge")

        let gatedClient = try XCTUnwrap(bootstrap.coreClient as? CutoverGatedGoatCoreClient)
        let projectsClient = try XCTUnwrap(gatedClient.projectsManagerClient, "Post-cutover projectsManagerClient must be available")

        // Calling an async ProjectsManagerClient method on an UNRESOLVED DeferredLiveGoatCoreClient
        // must lazily resolve post-cutover via resolveProjectsManagerClientPostCutover().
        let envs = try await projectsClient.loadEnvironments()
        XCTAssertEqual(bridgeCreatedCount.value, 1)
        XCTAssertEqual(envs.map(\.id), ["env-alpha"])

        let snapshot = try await gatedClient.loadWorkspaceSnapshot()
        XCTAssertEqual(bridgeCreatedCount.value, 1)
        XCTAssertEqual(snapshot.machines.map(\.id), ["env-alpha"])
    }

    // MARK: - RN preferences cutover (LegacyPreferencesCutover)

    @MainActor
    func testPreferencesCutoverOpensNeitherTheRNDatabaseNorKeychainItemsBeforeTheGateCompletes() async throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("prefs-gate-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        FileManager.default.createFile(atPath: dir.appendingPathComponent("goat-client.db").path, contents: Data("db".utf8))
        let database = AtomicCounter(), secure = AtomicCounter(), sentinel = AtomicCounter()
        let cutover = LegacyPreferencesCutover(
            databaseDirectory: dir,
            readDatabaseRow: { _ in database.increment(); return nil },
            readSecureString: { key in
                secure.increment()
                return key == LegacyPreferencesCutover.legacyKey ? #"{"language":"ko"}"# : nil
            },
            isDone: { sentinel.increment(); return false },
            markDone: { sentinel.increment() }
        )
        let report = KeychainCutoverReport(
            migratedKeys: [], preservedExistingNativeKeys: [], postponedKeys: ["k"], skippedNotPresentCount: 0, protectedDataReady: false
        )
        let storage = MemoryPreferenceStorage()
        let preferences = SettingsPreferences(storage: storage)
        for state: CutoverMigrationState in [.pending, .running, .incomplete(report), .failed("boom"), .noLegacyData] {
            let outcome = await cutover.run(gateState: state, preferences: preferences)
            XCTAssertEqual(outcome, .notAllowed, "\(state)")
        }
        XCTAssertEqual(database.value, 0)
        XCTAssertEqual(secure.value, 0)
        XCTAssertEqual(sentinel.value, 0)
        XCTAssertNil(storage.data)

        let done = await cutover.run(gateState: .completed(KeychainCutoverReport(
            migratedKeys: ["k"], preservedExistingNativeKeys: [], postponedKeys: [], skippedNotPresentCount: 0, protectedDataReady: true
        )), preferences: preferences)
        XCTAssertEqual(done, .filled(source: .legacy, copiedKeys: 1, keptNativeKeys: 0), "The same spies are reached once the gate completes")
        XCTAssertEqual(database.value, 1)
    }

    func testPostCutoverHookRunsWithTheCompletedStateAndNeverGatesStartup() async {
        let identity = GoatAppIdentity.dev
        let backend = SpyKeychainBackend()
        seedSampleLegacyMachine(in: backend, identity: identity)
        let gate = ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true))
        let fired = expectation(description: "post-cutover hook")
        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: gate,
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: SpyCatalogProvider(envelopeJSON: nil),
            postCutoverHook: { state, _ in
                if case .completed = state { fired.fulfill() }
            }
        )
        let state = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        XCTAssertTrue(state.allowsClientStartup, "Startup is allowed whatever the hook does")
        await fulfillment(of: [fired], timeout: 5)
    }
}
