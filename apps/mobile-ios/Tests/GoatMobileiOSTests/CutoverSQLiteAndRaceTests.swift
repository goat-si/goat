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
        let validInnerV1 = "{\\\"schemaVersion\\\":1,\\\"targets\\\":[],\\\"profiles\\\":[],\\\"credentials\\\":[],\\\"remoteDpopTokens\\\":[]}"
        let createSQL = """
        CREATE TABLE hot_shell_kv (
            key TEXT PRIMARY KEY NOT NULL,
            value TEXT NOT NULL,
            updated_at INTEGER NOT NULL
        ) WITHOUT ROWID;
        INSERT INTO hot_shell_kv (key, value, updated_at) VALUES (
            'goat.catalog.metadata.v2',
            '{"schemaVersion":2,"metadataDocumentRaw":"\(validInnerV1)","credentialIds":["conn:1"],"remoteDpopEnvironmentIds":["env/1"],"lastSeenByEnvironmentId":{}}',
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

    @MainActor
    func testThreadDetailAndWorkspaceBiometricRevalidationPreserveConcurrentDenial() async {
        // 1. ThreadDetailViewModel concurrent denial during Face ID prompt
        let client1 = PreviewGoatCoreClient()
        let authorizer1 = PausableBiometricAuthorizer()
        let detailVM = ThreadDetailViewModel(
            threadID: "thr-keychain",
            machineID: "mac-studio",
            client: client1,
            biometricAuthorizer: authorizer1
        )
        await detailVM.load()

        let detailApprove = Task { @MainActor in
            await detailVM.resolveInlineApproval(decisionID: "dec-1", action: .approve)
        }
        await authorizer1.waitUntilPromptShown()
        try? await client1.resolveDecision(decisionID: "dec-1", action: .deny)
        authorizer1.finish(with: .authorized)
        await detailApprove.value

        let afterDetail = try? await client1.loadThreadDetail(threadID: "thr-keychain", machineID: "mac-studio")
        XCTAssertEqual(afterDetail?.messages.first?.inlineApproval?.resolutionLabel, "Denied")

        // 2. WorkspaceViewModel concurrent denial during Face ID prompt
        let client2 = PreviewGoatCoreClient()
        let authorizer2 = PausableBiometricAuthorizer()
        let workspaceVM = WorkspaceViewModel(client: client2, identity: .preview, biometricAuthorizer: authorizer2)
        await workspaceVM.refresh()

        let wsApprove = Task { @MainActor in
            await workspaceVM.resolveDecision(id: "dec-1", action: .approve)
        }
        await authorizer2.waitUntilPromptShown()
        try? await client2.resolveDecision(decisionID: "dec-1", action: .deny)
        authorizer2.finish(with: .authorized)
        await wsApprove.value

        let afterWS = try? await client2.loadThreadDetail(threadID: "thr-keychain", machineID: "mac-studio")
        XCTAssertEqual(afterWS?.messages.first?.inlineApproval?.resolutionLabel, "Denied")
    }

    @MainActor
    func testMonolithCatalogMigratesMalformedAndFutureV2FailAndSharedBootstrapGateBlocksWorkspaceLoad() async {
        let accessGroup = GoatAppIdentity.productionCutover.keychainAccessGroup
        let gate = ProtectedDataGate(provider: FakeProtectedDataProvider(available: true))

        // Case 1: Valid v1 monolith-only catalog (exact Effect decodeConnectionCatalogStorage shape, NO pre-sharded keys!)
        let monoBackend = InMemoryKeychainBackend()
        monoBackend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1,
            value: "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[],\"credentials\":[{\"connectionId\":\"c1\",\"credential\":{\"_tag\":\"BearerConnectionCredential\",\"token\":\"synthetic\"}}],\"remoteDpopTokens\":[]}",
            accessGroup: accessGroup
        )
        let monoBootstrap = GoatAppBootstrap(
            identity: .productionCutover,
            protectedDataGate: gate,
            taskRunner: NoOpBackgroundTaskRunner(),
            keychainBackend: monoBackend,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/db")
        )
        let monoState = await monoBootstrap.awaitCutoverMigration(waitForUnlock: false)
        guard case .completed(let monoReport) = monoState else {
            return XCTFail("Expected valid v1 monolith-only catalog to migrate cleanly, got \(monoState)")
        }
        XCTAssertTrue(monoReport.migratedKeys.contains(LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1))

        // Case 2: Invalid standalone monolith documents (bad schemaVersion OR malformed array elements) MUST ALL fail with zero writes!
        let malformedCatalogDocs = [
            "{\"schemaVersion\":2,\"targets\":[],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":false,\"targets\":[],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1.5,\"targets\":[],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{}",
            "{\"schemaVersion\":1,\"targets\":[null],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[42],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[],\"credentials\":[false],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[],\"credentials\":[{\"connectionId\":\"c1\",\"token\":\"missing-credential-wrapper\"}],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[{}]}",
            // Nested SSH target & remote DPoP endpoint contract negatives
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[{\"_tag\":\"SshConnectionProfile\",\"connectionId\":\"c1\",\"environmentId\":\"e1\",\"label\":\"Mac\",\"target\":{}}],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[{\"_tag\":\"SshConnectionProfile\",\"connectionId\":\"c1\",\"environmentId\":\"e1\",\"label\":\"Mac\",\"target\":{\"alias\":\"a\",\"hostname\":\"h\",\"username\":null,\"port\":\"22\"}}],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[{\"environmentId\":\"e1\",\"label\":\"L\",\"endpoint\":{\"httpBaseUrl\":\"https://a\",\"wsBaseUrl\":\"wss://a\",\"providerKind\":\"unknown\"},\"accessToken\":\"t\",\"expiresAtEpochMs\":1000,\"dpopThumbprint\":\"dp\"}]}",
            // Optional field negatives: hub:{}, blank disabled ID, whitespace env ID, invalid learned/auth/network/hubLabel/addedBy/githubRoutingPermissions
            "{\"schemaVersion\":1,\"hub\":{},\"targets\":[],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[],\"disabledEnvironmentIds\":[\"   \"]}",
            "{\"schemaVersion\":1,\"targets\":[{\"_tag\":\"RelayConnectionTarget\",\"environmentId\":\"  \",\"label\":\"L\"}],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[{\"_tag\":\"BearerConnectionProfile\",\"connectionId\":\"c1\",\"environmentId\":\"e1\",\"label\":\"L\",\"httpBaseUrl\":\"https://a\",\"wsBaseUrl\":\"wss://a\",\"learned\":false}],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[{\"_tag\":\"BearerConnectionProfile\",\"connectionId\":\"c1\",\"environmentId\":\"e1\",\"label\":\"L\",\"httpBaseUrl\":\"https://a\",\"wsBaseUrl\":\"wss://a\",\"authorization\":\"bad\"}],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[{\"_tag\":\"BearerConnectionProfile\",\"connectionId\":\"c1\",\"environmentId\":\"e1\",\"label\":\"L\",\"httpBaseUrl\":\"https://a\",\"wsBaseUrl\":\"wss://a\",\"network\":\"lan\"}],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[{\"_tag\":\"HubProxyConnectionProfile\",\"connectionId\":\"c1\",\"environmentId\":\"e1\",\"label\":\"L\",\"hubEnvironmentId\":\"h1\",\"hubConnectionId\":\"hc1\",\"nodeId\":\"n1\",\"hubLabel\":123}],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[{\"_tag\":\"SshConnectionProfile\",\"connectionId\":\"c1\",\"environmentId\":\"e1\",\"label\":\"L\",\"target\":{\"alias\":\"a\",\"hostname\":\"h\",\"username\":null,\"port\":22},\"addedBy\":{\"kind\":\"user\",\"at\":\"2026-01-01T00:00:00Z\"}}],\"credentials\":[],\"remoteDpopTokens\":[]}",
            "{\"schemaVersion\":1,\"targets\":[],\"profiles\":[],\"credentials\":[],\"remoteDpopTokens\":[],\"githubRoutingPermissions\":[{\"environmentId\":\"e1\",\"connectionKey\":\"k\",\"permission\":\"admin\"}]}",
        ]
        for invalidDoc in malformedCatalogDocs {
            let badMonoBackend = InMemoryKeychainBackend()
            badMonoBackend.seedLegacy(
                service: "app:no-auth",
                logicalKey: LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1,
                value: invalidDoc,
                accessGroup: accessGroup
            )
            let badMonoBootstrap = GoatAppBootstrap(
                identity: .productionCutover,
                protectedDataGate: gate,
                taskRunner: NoOpBackgroundTaskRunner(),
                keychainBackend: badMonoBackend,
                localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/db")
            )
            let badState = await badMonoBootstrap.awaitCutoverMigration(waitForUnlock: false)
            guard case .failed = badState else {
                return XCTFail("Expected .failed for invalid standalone monolith \(invalidDoc), got \(badState)")
            }
            XCTAssertTrue(badMonoBackend.recordedWrites.isEmpty)
        }

        // Case 3: Malformed v2 envelopes (bad schemaVersion, bad fields, OR malformed inner document elements) MUST fail with zero writes!
        struct FixedMetaProvider: LocalCatalogMetadataProvider {
            let json: String
            func readCatalogMetadataEnvelopeJSON() throws -> String? { json }
        }
        let validInner = "{\\\"schemaVersion\\\":1,\\\"targets\\\":[],\\\"profiles\\\":[],\\\"credentials\\\":[],\\\"remoteDpopTokens\\\":[]}"
        var badEnvelopes = [
            "{\"schemaVersion\":2,\"metadataDocumentRaw\":\"\(validInner)\",\"credentialIds\":false,\"remoteDpopEnvironmentIds\":[],\"lastSeenByEnvironmentId\":{}}",
            "{\"schemaVersion\":99,\"metadataDocumentRaw\":\"\(validInner)\",\"credentialIds\":[],\"remoteDpopEnvironmentIds\":[],\"lastSeenByEnvironmentId\":{}}",
            "{\"schemaVersion\":2,\"metadataDocumentRaw\":\"\(validInner)\",\"credentialIds\":[],\"remoteDpopEnvironmentIds\":[],\"lastSeenByEnvironmentId\":\"bad\"}",
        ]
        for invalidDoc in malformedCatalogDocs {
            let escaped = invalidDoc.replacingOccurrences(of: "\"", with: "\\\"")
            badEnvelopes.append(
                "{\"schemaVersion\":2,\"metadataDocumentRaw\":\"\(escaped)\",\"credentialIds\":[],\"remoteDpopEnvironmentIds\":[],\"lastSeenByEnvironmentId\":{}}"
            )
        }
        for badEnv in badEnvelopes {
            let envBackend = InMemoryKeychainBackend()
            let envBootstrap = GoatAppBootstrap(
                identity: .productionCutover,
                protectedDataGate: gate,
                taskRunner: NoOpBackgroundTaskRunner(),
                keychainBackend: envBackend,
                localCatalogMetadataProvider: FixedMetaProvider(json: badEnv)
            )
            let envState = await envBootstrap.awaitCutoverMigration(waitForUnlock: false)
            guard case .failed = envState else {
                return XCTFail("Expected .failed for bad envelope \(badEnv), got \(envState)")
            }
            XCTAssertTrue(envBackend.recordedWrites.isEmpty)
        }

        // Case 4: Shared BootstrapCutoverGate blocks Workspace, Pairing, Library & Threads client calls on failure!
        let missingPartBackend = InMemoryKeychainBackend()
        missingPartBackend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.cloudMetaV1,
            value: "{\"v\":2,\"slot\":0,\"parts\":2}",
            accessGroup: accessGroup
        )
        let failedBootstrap = GoatAppBootstrap(
            identity: .productionCutover,
            protectedDataGate: gate,
            taskRunner: NoOpBackgroundTaskRunner(),
            keychainBackend: missingPartBackend,
            localCatalogMetadataProvider: SQLiteHotShellCatalogMetadataProvider(databasePath: "/nonexistent/db")
        )
        let ws = WorkspaceViewModel(
            client: PreviewGoatCoreClient(),
            identity: .productionCutover,
            protectedDataGate: gate,
            cutoverGate: failedBootstrap.cutoverGate
        )
        await ws.refresh()

        // Bootstrap state MUST reflect .failed, Workspace blocked, AND every feature using ws.client is blocked!
        let sharedState = await failedBootstrap.currentCutoverMigrationState()
        guard case .failed = sharedState else {
            return XCTFail("Expected shared bootstrap cutover state to be .failed, got \(sharedState)")
        }
        XCTAssertTrue(ws.isBlockedByCutover)
        XCTAssertNil(ws.snapshot)
        ws.presentPairing()
        XCTAssertFalse(ws.isPairingSheetPresented)

        // Pairing, Library, and Threads all MUST fail closed through CutoverGatedGoatCoreClient!
        let pairingVM = PairingViewModel(client: ws.client, identity: .productionCutover, cutoverGate: ws.cutoverGate)
        pairingVM.pairingLinkText = "goat2-native://pair?host=192.168.1.42:47021"
        await pairingVM.submitPairingLink()
        if case .failed = pairingVM.submissionState {
            // Expected blocked
        } else {
            XCTFail("Expected pairing to be blocked while cutover failed, got \(pairingVM.submissionState)")
        }

        let libraryVM = LibraryViewModel()
        await libraryVM.load(using: ws.client, identity: .productionCutover)
        XCTAssertNil(libraryVM.settings)

        let threadsVM = ThreadsViewModel()
        await threadsVM.executeSearch(using: ws.client)
        XCTAssertTrue(threadsVM.pagedItems.isEmpty)
        XCTAssertNotNil(threadsVM.actionErrorMessage)
    }
}
