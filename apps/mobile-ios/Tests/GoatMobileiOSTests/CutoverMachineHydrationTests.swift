import Foundation
import SQLite3
import XCTest
@testable import GoatMobileiOSCore

/// Real-RN-fixture tests for post-cutover paired-machine hydration (`P0` cutover gap).
///
/// Fixture payloads below were generated verbatim by executing real RN modules
/// (`CatalogStore.make`, `createPenMachines`, `penPairingRecords`, and
/// `migrateLegacyHotShellToRust`) against an in-memory legacy `goat-hot-shell.db`
/// and Rust KV adapter — zero hand-crafted catalog envelopes.
final class CutoverMachineHydrationTests: XCTestCase {

    // MARK: - Verbatim Real-RN Fixture (CatalogStore.make + createPenMachines + migrateLegacyHotShellToRust)

    private static let rnNodeA = "aaaaaaaaaaaaaaaaaaaaaaaaaa"
    private static let rnNodeB = "bbbbbbbbbbbbbbbbbbbbbbbbbe"
    private static let rnPubA = "pubKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
    private static let rnPrivA = "privKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
    private static let rnPubB = "pubKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"
    private static let rnPrivB = "privKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"

    private static let rnKeychainItems: [String: String] = [
        "goat.pen.key.\(rnPubA)": rnPrivA,
        "goat.pen.key.\(rnPubB)": rnPrivB,
        "goat.pen.pairings": #"["aaaaaaaaaaaaaaaaaaaaaaaaaa","bbbbbbbbbbbbbbbbbbbbbbbbbe"]"#,
        "goat.pen.pairing.\(rnNodeA)": #"{"current":{"key":{"publicKey":"pubKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","privateKeyRef":"goat.pen.key.pubKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"},"server":{"nodeId":"aaaaaaaaaaaaaaaaaaaaaaaaaa","noisePub":"serverNoisePubA0000000000000000000000000000","relays":["wss://158-180-76-7.sslip.io"],"direct":["100.64.1.10:47021"]},"deviceId":"dev-phone-a","pairedAt":1766100000000}}"#,
        "goat.pen.pairing.\(rnNodeB)": #"{"current":{"key":{"publicKey":"pubKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB","privateKeyRef":"goat.pen.key.pubKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"},"server":{"nodeId":"bbbbbbbbbbbbbbbbbbbbbbbbbe","noisePub":"serverNoisePubB0000000000000000000000000000","relays":["wss://158-180-76-7.sslip.io"]},"deviceId":"dev-phone-b","pairedAt":1766100005000}}"#,
        "goat.pen.machines": #"["aaaaaaaaaaaaaaaaaaaaaaaaaa","bbbbbbbbbbbbbbbbbbbbbbbbbe"]"#,
        "goat.pen.machine.\(rnNodeA)": #"{"nodeId":"aaaaaaaaaaaaaaaaaaaaaaaaaa","noisePub":"serverNoisePubA0000000000000000000000000000","relays":["wss://158-180-76-7.sslip.io"],"direct":["100.64.1.10:47021"],"manualDirect":["100.64.1.11:47021"],"phoneKeyRef":"goat.pen.key.pubKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","pairedAt":1766100000000,"deviceId":"dev-phone-a","environmentId":"env-mac-studio","label":"Mac Studio"}"#,
        "goat.pen.machine.\(rnNodeB)": #"{"nodeId":"bbbbbbbbbbbbbbbbbbbbbbbbbe","noisePub":"serverNoisePubB0000000000000000000000000000","relays":["wss://158-180-76-7.sslip.io"],"phoneKeyRef":"goat.pen.key.pubKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB","pairedAt":1766100005000,"deviceId":"dev-phone-b","environmentId":"env-mbp-hub","label":"Demo Mac"}"#,
    ]

    private static let rnCatalogMetadataV2Value = #"{"schemaVersion":2,"metadataDocumentRaw":"{\"schemaVersion\":1,\"hub\":{\"environmentId\":\"env-mbp-hub\"},\"targets\":[{\"_tag\":\"Goat2PenConnectionTarget\",\"environmentId\":\"env-mac-studio\",\"label\":\"Mac Studio\",\"connectionId\":\"pen:aaaaaaaaaaaaaaaaaaaaaaaaaa\",\"nodeId\":\"aaaaaaaaaaaaaaaaaaaaaaaaaa\",\"noisePub\":\"serverNoisePubA0000000000000000000000000000\",\"relays\":[\"wss://158-180-76-7.sslip.io\"],\"direct\":[\"100.64.1.11:47021\",\"100.64.1.10:47021\"],\"phoneKeyRef\":\"goat.pen.key.pubKeyAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\"},{\"_tag\":\"Goat2PenConnectionTarget\",\"environmentId\":\"env-mbp-hub\",\"label\":\"Demo Mac\",\"connectionId\":\"pen:bbbbbbbbbbbbbbbbbbbbbbbbbe\",\"nodeId\":\"bbbbbbbbbbbbbbbbbbbbbbbbbe\",\"noisePub\":\"serverNoisePubB0000000000000000000000000000\",\"relays\":[\"wss://158-180-76-7.sslip.io\"],\"phoneKeyRef\":\"goat.pen.key.pubKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB\"}],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[],\"disabledEnvironmentIds\":[],\"hubProxyTargets\":[],\"hubProxyProfiles\":[]}","credentialIds":[],"remoteDpopEnvironmentIds":[],"lastSeenByEnvironmentId":{}}"#

    private static let rnMigrationSentinelValue = #"{"v":1,"migratedAtMs":1766100100000,"importedCount":1,"skippedCount":0}"#

    // MARK: - Helpers

    private final class NoopBackgroundTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
        func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? { 1 }
        func end(_ taskID: Int) {}
    }

    private func makeTempDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("goat-cutover-hydrate-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        return dir
    }

    private func createPost6443ConversationsDB(at path: String, rows: [(key: String, value: String, version: Int64, updatedAtMs: Int64)]) throws {
        var db: OpaquePointer?
        XCTAssertEqual(sqlite3_open(path, &db), SQLITE_OK)
        defer { if let db { sqlite3_close(db) } }
        XCTAssertEqual(sqlite3_exec(db, "PRAGMA journal_mode=WAL;", nil, nil, nil), SQLITE_OK)
        let ddl = """
        CREATE TABLE kv_entries (
            key TEXT PRIMARY KEY NOT NULL,
            value BLOB NOT NULL,
            version INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER
        ) WITHOUT ROWID;
        """
        XCTAssertEqual(sqlite3_exec(db, ddl, nil, nil, nil), SQLITE_OK)
        let insertSQL = "INSERT INTO kv_entries (key, value, version, updated_at_ms, expires_at_ms) VALUES (?1, ?2, ?3, ?4, NULL);"
        let transient = unsafeBitCast(-1, to: sqlite3_destructor_type.self)
        for row in rows {
            var stmt: OpaquePointer?
            XCTAssertEqual(sqlite3_prepare_v2(db, insertSQL, -1, &stmt, nil), SQLITE_OK)
            sqlite3_bind_text(stmt, 1, row.key, -1, transient)
            let bytes = Array(row.value.utf8)
            bytes.withUnsafeBytes { buf in
                _ = sqlite3_bind_blob(stmt, 2, buf.baseAddress, Int32(buf.count), transient)
            }
            sqlite3_bind_int64(stmt, 3, row.version)
            sqlite3_bind_int64(stmt, 4, row.updatedAtMs)
            XCTAssertEqual(sqlite3_step(stmt), SQLITE_DONE)
            sqlite3_finalize(stmt)
        }
    }

    private func seedLegacyRNState(
        backend: InMemoryKeychainBackend,
        accessGroup: String?,
        overrides: [String: String?] = [:]
    ) {
        var items: [String: String] = Self.rnKeychainItems
        for (key, value) in overrides {
            if let value {
                items[key] = value
            } else {
                items.removeValue(forKey: key)
            }
        }
        for (key, value) in items {
            backend.seedLegacy(service: "app:no-auth", logicalKey: key, value: value, accessGroup: accessGroup)
        }
    }

    override func tearDown() {
        GoatCoreLog.setTestSink(nil)
        super.tearDown()
    }

    // MARK: - Tests

    func testRealRNCutoverHydratesMachinesSetsActiveHubAndConnectsWithPerMachinePhoneKey() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        try createPost6443ConversationsDB(at: convPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: Self.rnCatalogMetadataV2Value, version: 1, updatedAtMs: 1_797_682_462_956),
            (key: SQLiteHotShellCatalogMetadataProvider.rustMigrationSentinelKey, value: Self.rnMigrationSentinelValue, version: 2, updatedAtMs: 1_766_100_100_000),
        ])

        let identity = GoatAppIdentity.devCutover
        let backend = InMemoryKeychainBackend()
        seedLegacyRNState(backend: backend, accessGroup: identity.keychainAccessGroup)

        let bridge = FakeNativeClientBridge()
        let bootstrap = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(
                conversationsDatabasePath: convPath,
                databasePath: dir.appendingPathComponent("missing.db").path
            ),
            cacheDirectoryOverride: dir.appendingPathComponent("cache", isDirectory: true),
            bridgeFactory: { _, _, _ in bridge }
        )

        let cutoverState = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        guard case .completed = cutoverState else {
            return XCTFail("Expected .completed cutover, got \(cutoverState)")
        }

        let snapshot = try await bootstrap.coreClient.loadWorkspaceSnapshot()
        XCTAssertEqual(snapshot.machines.map(\.id), ["env-mac-studio", "env-mbp-hub"])
        XCTAssertEqual(snapshot.machines.map(\.name), ["Mac Studio", "Demo Mac"])
        XCTAssertEqual(snapshot.activeMachine?.id, "env-mbp-hub", "Active machine must match RN hub.environmentId")
        XCTAssertEqual(snapshot.machines[0].routeKind, .tailscaleDirect)
        XCTAssertEqual(snapshot.machines[0].hostAddress, "100.64.1.11:47021", "manualDirect must precede QR direct")
        XCTAssertEqual(snapshot.machines[1].routeKind, .penRelay)

        // The migrated hub connects by itself; the other machine connects on request. Neither needs re-pairing, and each
        // uses its migrated per-machine Noise key.
        XCTAssertEqual(bridge.openedSockets.map(\.nodeID), [Self.rnNodeB], "Only the hub dials on load")
        _ = try await bootstrap.coreClient.reconnectMachine(id: "env-mac-studio")
        let sockA = bridge.openedSockets.first { $0.socketID.contains("env-mac-studio") }
        let sockB = bridge.openedSockets.first { $0.socketID.contains("env-mbp-hub") }
        XCTAssertNotNil(sockA, "Migrated Mac Studio must open a managed socket without re-pairing")
        XCTAssertNotNil(sockB, "Migrated Demo Mac must open a managed socket automatically")
        XCTAssertEqual(sockA?.localNoiseKeyB64, Self.rnPrivA, "Mac Studio socket must use migrated goat.pen.key.<pubA>")
        XCTAssertEqual(sockB?.localNoiseKeyB64, Self.rnPrivB, "Demo Mac socket must use migrated goat.pen.key.<pubB>")
        XCTAssertEqual(sockA?.direct, ["100.64.1.11:47021", "100.64.1.10:47021"])
        XCTAssertEqual(sockA?.nodeID, Self.rnNodeA)
        XCTAssertEqual(sockB?.nodeID, Self.rnNodeB)
    }

    func testRelaunchIsIdempotentWithZeroKeychainWritesAndPreservesActiveMachine() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        try createPost6443ConversationsDB(at: convPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: Self.rnCatalogMetadataV2Value, version: 1, updatedAtMs: 1_797_682_462_956),
            (key: SQLiteHotShellCatalogMetadataProvider.rustMigrationSentinelKey, value: Self.rnMigrationSentinelValue, version: 2, updatedAtMs: 1_766_100_100_000),
        ])

        let identity = GoatAppIdentity.devCutover
        let backend = InMemoryKeychainBackend()
        seedLegacyRNState(backend: backend, accessGroup: identity.keychainAccessGroup)

        let provider = SQLiteHotShellCatalogMetadataProvider(
            conversationsDatabasePath: convPath,
            databasePath: dir.appendingPathComponent("missing.db").path
        )

        // Launch 1: cutover + hydration
        let bridge1 = FakeNativeClientBridge()
        let boot1 = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: provider,
            cacheDirectoryOverride: dir.appendingPathComponent("cache", isDirectory: true),
            bridgeFactory: { _, _, _ in bridge1 }
        )
        _ = await boot1.awaitCutoverMigration(waitForUnlock: false)
        let snap1 = try await boot1.coreClient.loadWorkspaceSnapshot()
        XCTAssertEqual(snap1.machines.map(\.id), ["env-mac-studio", "env-mbp-hub"])
        XCTAssertEqual(snap1.activeMachine?.id, "env-mbp-hub")

        let writesAfterLaunch1 = backend.recordedWrites.count
        XCTAssertGreaterThan(writesAfterLaunch1, 0)

        // Launch 2 (relaunch): zero Keychain writes, same machines, same active machine, zero duplication.
        let bridge2 = FakeNativeClientBridge()
        let boot2 = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: provider,
            cacheDirectoryOverride: dir.appendingPathComponent("cache", isDirectory: true),
            bridgeFactory: { _, _, _ in bridge2 }
        )
        _ = await boot2.awaitCutoverMigration(waitForUnlock: false)
        let snap2 = try await boot2.coreClient.loadWorkspaceSnapshot()
        XCTAssertEqual(backend.recordedWrites.count, writesAfterLaunch1, "Relaunch must perform ZERO Keychain writes")
        XCTAssertEqual(snap2.machines.map(\.id), ["env-mac-studio", "env-mbp-hub"])
        XCTAssertEqual(snap2.activeMachine?.id, "env-mbp-hub")
    }

    func testExistingNativePairedMachinesAreNotOverwrittenByRNHydration() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        try createPost6443ConversationsDB(at: convPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: Self.rnCatalogMetadataV2Value, version: 1, updatedAtMs: 1_797_682_462_956),
            (key: SQLiteHotShellCatalogMetadataProvider.rustMigrationSentinelKey, value: Self.rnMigrationSentinelValue, version: 2, updatedAtMs: 1_766_100_100_000),
        ])

        let identity = GoatAppIdentity.devCutover
        let backend = InMemoryKeychainBackend()
        seedLegacyRNState(backend: backend, accessGroup: identity.keychainAccessGroup)

        // Pre-populate native store as if user already paired a machine natively.
        let nativeStore = NativePairedMachineStore(backend: backend, accessGroup: identity.keychainAccessGroup)
        nativeStore.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-native-only",
                nodeID: "cccccccccccccccccccccccccq",
                displayName: "Native Mac",
                remoteNoisePubB64: "nativePub",
                relays: ["wss://158-180-76-7.sslip.io"],
                direct: [],
                hostAddress: "wss://158-180-76-7.sslip.io",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            ),
        ])

        let bridge = FakeNativeClientBridge()
        let boot = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(
                conversationsDatabasePath: convPath,
                databasePath: dir.appendingPathComponent("missing.db").path
            ),
            cacheDirectoryOverride: dir.appendingPathComponent("cache", isDirectory: true),
            bridgeFactory: { _, _, _ in bridge }
        )
        _ = await boot.awaitCutoverMigration(waitForUnlock: false)
        let snap = try await boot.coreClient.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.machines.map(\.id), ["env-native-only"], "Existing natively paired store must never be overwritten by RN hydration")
    }

    func testIncompleteAndRefusedRNMachinesFailClosedWithoutDroppingHealthySibling() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        try createPost6443ConversationsDB(at: convPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: Self.rnCatalogMetadataV2Value, version: 1, updatedAtMs: 1_797_682_462_956),
            (key: SQLiteHotShellCatalogMetadataProvider.rustMigrationSentinelKey, value: Self.rnMigrationSentinelValue, version: 2, updatedAtMs: 1_766_100_100_000),
        ])

        // Case 1: Machine B is refused (`refusedAt` set) -> omitted, Machine A survives and becomes active.
        let identity = GoatAppIdentity.devCutover
        let backendRefused = InMemoryKeychainBackend()
        let refusedMachineB = #"{"nodeId":"bbbbbbbbbbbbbbbbbbbbbbbbbe","noisePub":"serverNoisePubB0000000000000000000000000000","relays":["wss://158-180-76-7.sslip.io"],"phoneKeyRef":"goat.pen.key.pubKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB","pairedAt":1766100005000,"deviceId":"dev-phone-b","environmentId":"env-mbp-hub","label":"Demo Mac","refusedAt":1766100099000}"#
        seedLegacyRNState(backend: backendRefused, accessGroup: identity.keychainAccessGroup, overrides: [
            "goat.pen.machine.\(Self.rnNodeB)": refusedMachineB,
        ])
        let boot1 = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: backendRefused,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(conversationsDatabasePath: convPath),
            cacheDirectoryOverride: dir.appendingPathComponent("cache1", isDirectory: true),
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        _ = await boot1.awaitCutoverMigration(waitForUnlock: false)
        let snap1 = try await boot1.coreClient.loadWorkspaceSnapshot()
        XCTAssertEqual(snap1.machines.map(\.id), ["env-mac-studio"])
        XCTAssertEqual(snap1.activeMachine?.id, "env-mac-studio")

        // Case 2: Machine B pairing record has ONLY a `pending` slot (half-paired, no `current`) -> fail closed for B.
        let backendPendingOnly = InMemoryKeychainBackend()
        let pendingOnlyPairingB = #"{"pending":{"stage":"post-202","key":{"publicKey":"pubKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB","privateKeyRef":"goat.pen.key.pubKeyBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"}}}"#
        seedLegacyRNState(backend: backendPendingOnly, accessGroup: identity.keychainAccessGroup, overrides: [
            "goat.pen.pairing.\(Self.rnNodeB)": pendingOnlyPairingB,
        ])
        let boot2 = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: backendPendingOnly,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(conversationsDatabasePath: convPath),
            cacheDirectoryOverride: dir.appendingPathComponent("cache2", isDirectory: true),
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        _ = await boot2.awaitCutoverMigration(waitForUnlock: false)
        let snap2 = try await boot2.coreClient.loadWorkspaceSnapshot()
        XCTAssertEqual(snap2.machines.map(\.id), ["env-mac-studio"], "Pending-only half-paired RN machine must fail closed")

        // Case 3: Machine B is missing `goat.pen.machine.<nodeB>` in native Keychain (e.g. removed on sign-out) -> fail closed for B.
        let backendMissingRecord = InMemoryKeychainBackend()
        let migratedStore = NativePairedMachineStore(backend: backendMissingRecord, accessGroup: identity.keychainAccessGroup)
        for (key, value) in Self.rnKeychainItems where key != "goat.pen.machine.\(Self.rnNodeB)" {
            backendMissingRecord.seedLegacy(
                service: LegacyExpoSecureStoreReader.defaultNativeService,
                logicalKey: key,
                value: value,
                accessGroup: identity.keychainAccessGroup
            )
        }
        let completedState = CutoverMigrationState.completed(
            KeychainCutoverReport(
                migratedKeys: [LegacyExpoSecureStoreKeys.penMachinesIndex],
                preservedExistingNativeKeys: [],
                postponedKeys: [],
                skippedNotPresentCount: 0,
                protectedDataReady: true
            )
        )
        let result3 = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState: completedState,
            store: migratedStore,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(conversationsDatabasePath: convPath)
        )
        XCTAssertEqual(result3.machines.map(\.environmentID), ["env-mac-studio"])
        XCTAssertEqual(result3.skippedIncompleteCount, 1)

        // Case 4: Locked Keychain (`.interactionNotAllowed`) must fail closed with zero writes.
        let lockedBackend = InMemoryKeychainBackend()
        lockedBackend.simulateInteractionNotAllowed = true
        let lockedStore = NativePairedMachineStore(backend: lockedBackend, accessGroup: identity.keychainAccessGroup)
        let lockedResult = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState: completedState,
            store: lockedStore,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(conversationsDatabasePath: convPath)
        )
        XCTAssertEqual(lockedResult.source, "keychain_locked")
        XCTAssertTrue(lockedResult.machines.isEmpty)
        XCTAssertTrue(lockedBackend.recordedWrites.isEmpty)

        // Case 5: Corrupt conversations.sqlite must fail closed without falling back to goat.pen.machines.
        let corruptConvPath = dir.appendingPathComponent("corrupt-conversations.sqlite").path
        try Data("not-a-sqlite-db".utf8).write(to: URL(fileURLWithPath: corruptConvPath))
        let corruptBackend = InMemoryKeychainBackend()
        for (key, value) in Self.rnKeychainItems {
            corruptBackend.seedLegacy(
                service: LegacyExpoSecureStoreReader.defaultNativeService,
                logicalKey: key,
                value: value,
                accessGroup: identity.keychainAccessGroup
            )
        }
        let corruptStore = NativePairedMachineStore(backend: corruptBackend, accessGroup: identity.keychainAccessGroup)
        let corruptResult = CutoverMachineHydrator.hydrateIfNeeded(
            cutoverState: completedState,
            store: corruptStore,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(conversationsDatabasePath: corruptConvPath)
        )
        XCTAssertEqual(corruptResult.source, "catalog_v2_error")
        XCTAssertTrue(corruptResult.machines.isEmpty)
        XCTAssertTrue(corruptBackend.recordedWrites.isEmpty)
    }

    func testCutoverLogsStartDiscoveryCountsAndOutcomeWithoutLeakingSecrets() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        try createPost6443ConversationsDB(at: convPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: Self.rnCatalogMetadataV2Value, version: 1, updatedAtMs: 1_797_682_462_956),
            (key: SQLiteHotShellCatalogMetadataProvider.rustMigrationSentinelKey, value: Self.rnMigrationSentinelValue, version: 2, updatedAtMs: 1_766_100_100_000),
        ])

        final class LogBox: @unchecked Sendable {
            private let lock = NSLock()
            private var entries: [String] = []
            func append(_ line: String) { lock.withLock { entries.append(line) } }
            func snapshot() -> [String] { lock.withLock { entries } }
        }
        let logBox = LogBox()
        GoatCoreLog.setTestSink { level, msg in
            logBox.append("[\(level)] \(msg)")
        }

        let identity = GoatAppIdentity.devCutover
        let backend = InMemoryKeychainBackend()
        seedLegacyRNState(backend: backend, accessGroup: identity.keychainAccessGroup)

        let boot = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(conversationsDatabasePath: convPath),
            cacheDirectoryOverride: dir.appendingPathComponent("cache", isDirectory: true),
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        _ = await boot.awaitCutoverMigration(waitForUnlock: false)
        _ = try await boot.coreClient.loadWorkspaceSnapshot()

        let captured = logBox.snapshot()
        XCTAssertTrue(captured.contains(where: { $0.contains("Keychain cutover starting") }), "Must log cutover start")
        XCTAssertTrue(captured.contains(where: { $0.contains("Keychain cutover discovery:") && $0.contains("penMachines=2") }), "Must log discovery counts")
        XCTAssertTrue(captured.contains(where: { $0.contains("Keychain cutover outcome=") && $0.contains("migrated=") }), "Must log cutover outcome")
        XCTAssertTrue(captured.contains(where: { $0.contains("Cutover machine hydration") && $0.contains("hydrated=2") }), "Must log hydration outcome")
        for line in captured {
            XCTAssertFalse(line.contains(Self.rnPrivA), "Cutover log must NEVER leak private key A: \(line)")
            XCTAssertFalse(line.contains(Self.rnPrivB), "Cutover log must NEVER leak private key B: \(line)")
        }
    }

    func testFallbackToPenMachinesIndexWhenCatalogMetadataIsAbsent() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let identity = GoatAppIdentity.devCutover
        let backend = InMemoryKeychainBackend()
        seedLegacyRNState(backend: backend, accessGroup: identity.keychainAccessGroup)

        let bridge = FakeNativeClientBridge()
        let boot = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(
                conversationsDatabasePath: dir.appendingPathComponent("missing-conv.sqlite").path,
                databasePath: dir.appendingPathComponent("missing-legacy.db").path
            ),
            cacheDirectoryOverride: dir.appendingPathComponent("cache", isDirectory: true),
            bridgeFactory: { _, _, _ in bridge }
        )
        _ = await boot.awaitCutoverMigration(waitForUnlock: false)
        let snap = try await boot.coreClient.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.machines.map(\.id), ["env-mac-studio", "env-mbp-hub"])
        XCTAssertEqual(snap.machines[0].hostAddress, "100.64.1.11:47021", "manualDirect must precede QR direct in index fallback")
        let sockA = bridge.openedSockets.first { $0.socketID.contains("env-mac-studio") }
        XCTAssertEqual(sockA?.localNoiseKeyB64, Self.rnPrivA)
    }

    func testUserRemovingAllMigratedMachinesDoesNotResurrectOnRelaunch() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let convPath = dir.appendingPathComponent("conversations.sqlite").path
        try createPost6443ConversationsDB(at: convPath, rows: [
            (key: SQLiteHotShellCatalogMetadataProvider.catalogMetadataKey, value: Self.rnCatalogMetadataV2Value, version: 1, updatedAtMs: 1_797_682_462_956),
            (key: SQLiteHotShellCatalogMetadataProvider.rustMigrationSentinelKey, value: Self.rnMigrationSentinelValue, version: 2, updatedAtMs: 1_766_100_100_000),
        ])

        let identity = GoatAppIdentity.devCutover
        let backend = InMemoryKeychainBackend()
        seedLegacyRNState(backend: backend, accessGroup: identity.keychainAccessGroup)
        let provider = SQLiteHotShellCatalogMetadataProvider(conversationsDatabasePath: convPath)

        // Launch 1: hydrate, then user explicitly removes both machines in native.
        let boot1 = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: provider,
            cacheDirectoryOverride: dir.appendingPathComponent("cache", isDirectory: true),
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        _ = await boot1.awaitCutoverMigration(waitForUnlock: false)
        _ = try await boot1.coreClient.loadWorkspaceSnapshot()
        _ = try await boot1.coreClient.removeMachine(id: "env-mac-studio")
        let afterRemove = try await boot1.coreClient.removeMachine(id: "env-mbp-hub")
        XCTAssertTrue(afterRemove.machines.isEmpty)

        // Launch 2: must NOT resurrect the deleted RN machines.
        let boot2 = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: provider,
            cacheDirectoryOverride: dir.appendingPathComponent("cache", isDirectory: true),
            bridgeFactory: { _, _, _ in FakeNativeClientBridge() }
        )
        _ = await boot2.awaitCutoverMigration(waitForUnlock: false)
        let snap2 = try await boot2.coreClient.loadWorkspaceSnapshot()
        XCTAssertTrue(snap2.machines.isEmpty, "Explicitly removed migrated machines must never resurrect on relaunch")
    }

    func testMissingMigratedPhoneKeyRefFailsClosedAtConnectWithoutGeneratingFreshIdentity() async throws {
        let backend = InMemoryKeychainBackend()
        let store = NativePairedMachineStore(backend: backend)
        store.savePairedMachines([
            PersistedPairedMachineRecord(
                environmentID: "env-broken-key",
                nodeID: Self.rnNodeA,
                displayName: "Broken Key Mac",
                remoteNoisePubB64: "serverNoisePubA0000000000000000000000000000",
                relays: ["wss://158-180-76-7.sslip.io"],
                direct: [],
                hostAddress: "wss://158-180-76-7.sslip.io",
                routeKindRaw: ConnectionRouteKind.penRelay.rawValue,
                phoneKeyRef: "goat.pen.key.missingPubKey"
            ),
        ])
        let bridge = FakeNativeClientBridge()
        let client = LiveGoatCoreClient(bridge: bridge, machineStore: store, enableNetworkMonitor: false)
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertTrue(bridge.openedSockets.isEmpty, "Machine with missing migrated phoneKeyRef must fail closed instead of opening socket with freshly generated key")
        XCTAssertNil(store.loadPhoneNoiseKeyB64(), "Must NOT generate or persist a fallback phone identity key")
    }

    func testCloudApprovedMachineHydratesWithoutPairingRecord() async throws {
        let dir = try makeTempDir()
        defer { try? FileManager.default.removeItem(at: dir) }

        let identity = GoatAppIdentity.devCutover
        let backend = InMemoryKeychainBackend()
        let cloudPriv = "cloudNoisePrivKey000000000000000000000000000"
        backend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.cloudNoiseKeyV1, value: cloudPriv, accessGroup: identity.keychainAccessGroup)
        backend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex, value: #"["\#(Self.rnNodeA)"]"#, accessGroup: identity.keychainAccessGroup)
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: Self.rnNodeA),
            value: #"{"nodeId":"\#(Self.rnNodeA)","noisePub":"serverNoisePubA0000000000000000000000000000","relays":["wss://158-180-76-7.sslip.io"],"phoneKeyRef":"goat.mobile.cloud.noiseKey.v1","pairedAt":1766100000000,"environmentId":"env-cloud-mac","label":"Cloud Mac"}"#,
            accessGroup: identity.keychainAccessGroup
        )

        let bridge = FakeNativeClientBridge()
        let boot = GoatAppBootstrap(
            identity: identity,
            protectedDataGate: ProtectedDataGate(provider: FakeProtectedDataProvider(available: true)),
            taskRunner: NoopBackgroundTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(
                conversationsDatabasePath: dir.appendingPathComponent("missing.sqlite").path
            ),
            cacheDirectoryOverride: dir.appendingPathComponent("cache", isDirectory: true),
            bridgeFactory: { _, _, _ in bridge }
        )
        _ = await boot.awaitCutoverMigration(waitForUnlock: false)
        let snap = try await boot.coreClient.loadWorkspaceSnapshot()
        XCTAssertEqual(snap.machines.map(\.id), ["env-cloud-mac"])
        XCTAssertEqual(bridge.openedSockets.first?.localNoiseKeyB64, cloudPriv)
    }
}
