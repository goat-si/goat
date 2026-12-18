import Foundation
import SQLite3
import XCTest
@testable import GoatMobileiOSCore

private final class PausableBiometricAuthorizer: BiometricApprovalAuthorizer, @unchecked Sendable {
    private let lock = NSLock()
    private var pausedWaiter: CheckedContinuation<Void, Never>?
    private var resumeGate: CheckedContinuation<BiometricAuthorizationOutcome, Never>?
    private var isPaused: Bool = false

    func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome {
        await withCheckedContinuation { continuation in
            let waiter = lock.withLock { () -> CheckedContinuation<Void, Never>? in
                isPaused = true
                resumeGate = continuation
                let w = pausedWaiter
                pausedWaiter = nil
                return w
            }
            waiter?.resume()
        }
    }

    func waitUntilPromptShown() async {
        await withCheckedContinuation { continuation in
            let alreadyPaused = lock.withLock { () -> Bool in
                if isPaused { return true }
                pausedWaiter = continuation
                return false
            }
            if alreadyPaused {
                continuation.resume()
            }
        }
    }

    func finish(with outcome: BiometricAuthorizationOutcome) {
        let gate = lock.withLock { () -> CheckedContinuation<BiometricAuthorizationOutcome, Never>? in
            isPaused = false
            let g = resumeGate
            resumeGate = nil
            return g
        }
        gate?.resume(returning: outcome)
    }
}

private final class NoOpBackgroundTaskRunner: SuspensionBackgroundTaskRunner, @unchecked Sendable {
    func begin(name: String, expiration: @escaping @Sendable () -> Void) -> Int? {
        1
    }

    func end(_ taskID: Int) {}
}

final class CutoverSQLiteAndRaceTests: XCTestCase {
    func testSQLiteHotShellCatalogMetadataReadsRealDBRespectsRemovalsAndMigratesCloudV2PartsFirst() async throws {
        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("goat-hotshell-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tempDir) }

        let dbPath = tempDir.appendingPathComponent("goat-hot-shell.db").path
        var db: OpaquePointer?
        XCTAssertEqual(sqlite3_open(dbPath, &db), SQLITE_OK)
        let createSQL = """
        CREATE TABLE hot_shell_kv (
            key TEXT PRIMARY KEY NOT NULL,
            value TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        ) WITHOUT ROWID;
        INSERT INTO hot_shell_kv (key, value, updated_at) VALUES (
            'goat.catalog.metadata.v2',
            '{"schemaVersion":2,"metadataDocumentRaw":"{}","credentialIds":["conn:1"],"remoteDpopEnvironmentIds":["env/1"],"lastSeenByEnvironmentId":{}}',
            1700000000
        );
        """
        XCTAssertEqual(sqlite3_exec(db, createSQL, nil, nil, nil), SQLITE_OK)
        sqlite3_close(db)

        let backend = InMemoryKeychainBackend()
        let provider = FakeProtectedDataProvider(available: true)
        let gate = ProtectedDataGate(provider: provider)
        let accessGroup = GoatAppIdentity.productionCutover.keychainAccessGroup

        let credKey = LegacyExpoSecureStoreKeys.shardedCredentialKey(connectionID: "conn:1")
        let dpopKey = LegacyExpoSecureStoreKeys.shardedDpopKey(environmentID: "env/1")
        let removedKey = LegacyExpoSecureStoreKeys.shardedCredentialKey(connectionID: "removed-conn")

        backend.seedLegacy(service: "app:no-auth", logicalKey: credKey, value: "{\"token\":\"active\"}", accessGroup: accessGroup)
        backend.seedLegacy(service: "app:no-auth", logicalKey: dpopKey, value: "{\"dpop\":\"active\"}", accessGroup: accessGroup)
        // Stale monolith blob referencing a deleted connection that MUST NOT be merged when v2 SQLite envelope exists!
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1,
            value: "{\"credentialIds\":[\"removed-conn\"]}",
            accessGroup: accessGroup
        )
        backend.seedLegacy(service: "app:no-auth", logicalKey: removedKey, value: "{\"token\":\"deleted\"}", accessGroup: accessGroup)

        // Chunked Cloud v2 header + 2 parts
        let part0 = LegacyExpoSecureStoreKeys.cloudMetaPartKey(slot: 1, index: 0)
        let part1 = LegacyExpoSecureStoreKeys.cloudMetaPartKey(slot: 1, index: 1)
        backend.seedLegacy(service: "app:no-auth", logicalKey: part0, value: "{\"accountId\":\"a1\",", accessGroup: accessGroup)
        backend.seedLegacy(service: "app:no-auth", logicalKey: part1, value: "\"email\":\"j@goat.si\"}", accessGroup: accessGroup)
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.cloudMetaV1,
            value: "{\"v\":2,\"slot\":1,\"parts\":2}",
            accessGroup: accessGroup
        )

        let bootstrap = GoatAppBootstrap(
            identity: .productionCutover,
            protectedDataGate: gate,
            taskRunner: NoOpBackgroundTaskRunner(),
            keychainBackend: backend,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: dbPath)
        )

        let initialState = await bootstrap.currentCutoverMigrationState()
        XCTAssertEqual(initialState, .pending)

        let result = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        guard case .completed(let report) = result else {
            return XCTFail("Expected .completed cutover state, got \(result)")
        }
        XCTAssertTrue(report.migratedKeys.contains(credKey))
        XCTAssertTrue(report.migratedKeys.contains(dpopKey))
        // Authoritative SQLite envelope respected removals: stale monolith removed-conn NOT resurrected!
        XCTAssertFalse(report.migratedKeys.contains(removedKey))
        XCTAssertFalse(report.migratedKeys.contains(LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1))

        // Cloud v2 parts MUST migrate before Cloud v2 header
        let writeOrder = backend.recordedWrites.compactMap { String(data: $0.accountData, encoding: .utf8) }
        guard let p0Idx = writeOrder.firstIndex(of: part0),
              let p1Idx = writeOrder.firstIndex(of: part1),
              let headerIdx = writeOrder.firstIndex(of: LegacyExpoSecureStoreKeys.cloudMetaV1) else {
            return XCTFail("Missing cloud v2 part/header writes: \(writeOrder)")
        }
        XCTAssertLessThan(p0Idx, headerIdx)
        XCTAssertLessThan(p1Idx, headerIdx)

        // Opt-in Keychain delete helper removes target key cleanly
        let deleteStatus = bootstrap.legacySecureStoreReader.deleteItem(
            forKey: credKey,
            service: LegacyExpoSecureStoreReader.defaultNativeService
        )
        XCTAssertEqual(deleteStatus, errSecSuccess)
        XCTAssertNil(
            backend.storedRecord(
                service: LegacyExpoSecureStoreReader.defaultNativeService,
                logicalKey: credKey,
                accessGroup: accessGroup
            )
        )
    }

    func testCloudV2MissingPartFailsMigrationWithZeroWrites() async {
        let backend = InMemoryKeychainBackend()
        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))
        let accessGroup = GoatAppIdentity.productionCutover.keychainAccessGroup

        // Header claims 2 parts, but part1 is missing!
        backend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.cloudMetaPartKey(slot: 0, index: 0), value: "part0", accessGroup: accessGroup)
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.cloudMetaV1,
            value: "{\"v\":2,\"slot\":0,\"parts\":2}",
            accessGroup: accessGroup
        )

        let reader = LegacyExpoSecureStoreReader(accessGroup: accessGroup, backend: backend, protectedDataGate: gate)
        let migrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: gate,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/goat-hot-shell.db")
        )
        if case .failed(let msg) = await migrator.runMigration(waitForUnlock: false) {
            XCTAssertTrue(msg.contains("part1"))
            XCTAssertTrue(backend.recordedWrites.isEmpty)
        } else {
            XCTFail("Expected migration failure when Cloud v2 part is missing")
        }
    }

    @MainActor
    func testOpeningOtherHostThreadFromAllHostsLoadsCleanlyAndUnloadedDetailBlocksSend() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()

        // mac-studio is active, but thr-pen-route belongs to macbookpro2
        XCTAssertEqual(workspace.snapshot?.activeMachine?.id, "mac-studio")
        workspace.openThread(id: "thr-pen-route", machineID: "macbookpro2")
        let vm = workspace.detailViewModel(for: "thr-pen-route")
        XCTAssertEqual(vm.machineID, "macbookpro2")
        XCTAssertEqual(vm.loadTaskKey, "macbookpro2::thr-pen-route")

        // Before load completes, canSendDraft MUST be false and sendDraft MUST NOT deliver!
        vm.draftText = "Blocked before load"
        XCTAssertFalse(vm.canSendDraft)
        await vm.sendDraft()
        XCTAssertEqual(vm.sendErrorMessage, "Cannot send while thread is not loaded.")

        // Once loaded, thread from macbookpro2 loads cleanly and allows send
        await vm.load()
        XCTAssertTrue(vm.isDetailLoaded)
        XCTAssertTrue(vm.canSendDraft)
        await vm.sendDraft()
        XCTAssertEqual(vm.messages.last?.body, "Blocked before load")
    }

    @MainActor
    func testInboxBiometricPostAuthRevalidationBlocksOverwriteAfterConcurrentDenial() async {
        let client = PreviewGoatCoreClient()
        let inboxVM = InboxViewModel()
        let authorizer = PausableBiometricAuthorizer()

        let initial = try? await client.loadWorkspaceSnapshot()
        guard let protectedItem = initial?.inboxItems.first(where: { $0.id == "dec-1" }) else {
            return XCTFail("Missing dec-1")
        }

        // Start biometric approval flow and pause while Face ID prompt is active
        let approveTask = Task { @MainActor in
            await inboxVM.resolve(
                item: protectedItem,
                action: .approve,
                using: client,
                authorizer: authorizer
            )
        }
        await authorizer.waitUntilPromptShown()

        // Concurrently deny dec-1 from another surface/device while prompt is open!
        try? await client.resolveDecision(decisionID: "dec-1", action: .deny)
        authorizer.finish(with: .authorized)

        let approved = await approveTask.value
        XCTAssertFalse(approved)
        XCTAssertTrue(inboxVM.actionErrorMessage?.contains("changed or was already resolved") == true)

        // Confirm the concurrent denial in thread detail was NOT overwritten with Approved!
        let detail = try? await client.loadThreadDetail(threadID: "thr-keychain", machineID: "mac-studio")
        XCTAssertEqual(detail?.messages.first?.inlineApproval?.resolutionLabel, "Denied")
    }
}
