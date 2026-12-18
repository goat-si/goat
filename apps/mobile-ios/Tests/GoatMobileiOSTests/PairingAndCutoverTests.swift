import Foundation
import XCTest
@testable import GoatMobileiOSCore

private struct StubBiometricAuthorizer: BiometricApprovalAuthorizer {
    let outcome: BiometricAuthorizationOutcome
    func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome { outcome }
}

private struct InMemoryCatalogMetadataProvider: LocalCatalogMetadataProvider {
    let json: String?
    func readCatalogMetadataEnvelopeJSON() throws -> String? { json }
}

final class PairingAndCutoverTests: XCTestCase {
    private static let validNodeID = "abcdefghijklmnopqrstuvwxya"

    @MainActor
    func testPairingStateMachineSupportsQRLinkManualCodeRouteInferenceAndSanitizesTicket() async {
        let client = PreviewGoatCoreClient()
        let vm = PairingViewModel(client: client, identity: .preview)

        vm.selectedInputTab = .qrScan
        vm.qrPayloadText = "goat2-native://pair?host=192.168.1.42:47021&token=secret-ticket-xyz"
        XCTAssertEqual(vm.activeRoutePreview.routeKind, .directLAN)

        vm.qrPayloadText = "goat2-native://pair?host=100.84.12.9:47021&token=secret-ticket-xyz"
        XCTAssertEqual(vm.activeRoutePreview.routeKind, .tailscaleDirect)

        vm.selectedInputTab = .manualCode
        XCTAssertEqual(vm.activeRoutePreview.routeKind, .penRelay)

        vm.manualCodeText = "123"
        await vm.submitManualCode()
        if case .failed(let reason) = vm.submissionState {
            XCTAssertTrue(reason.contains("6 characters"))
        } else {
            XCTFail("Expected failed validation for short code")
        }

        vm.selectedInputTab = .qrScan
        vm.qrPayloadText = "goat2-native://pair?host=100.84.12.9:47021&token=secret-ticket-xyz#frag"
        await vm.submitQRPayload()
        if case .paired(let machine) = vm.submissionState {
            XCTAssertEqual(machine.routeKind, .tailscaleDirect)
            XCTAssertEqual(machine.status, .online)
            XCTAssertEqual(machine.hostAddress, "100.84.12.9:47021")
            XCTAssertFalse(machine.hostAddress.contains("secret-ticket"))
        } else {
            XCTFail("Expected paired state for valid QR payload")
        }

        vm.selectedInputTab = .pairingLink
        vm.pairingLinkText = "goat2-native://pair?host=192.168.1.99:47021&token=leaked"
        await vm.submitPairingLink()
        if case .paired(let machine) = vm.submissionState {
            XCTAssertEqual(machine.routeKind, .directLAN)
            XCTAssertEqual(machine.hostAddress, "192.168.1.99:47021")
            XCTAssertFalse(machine.hostAddress.contains("leaked"))
        } else {
            XCTFail("Expected paired state for valid link")
        }
    }

    @MainActor
    func testPairingSurfacesOfflineAuthExpiredAndReconnectRecovery() async {
        let client = PreviewGoatCoreClient()
        let vm = PairingViewModel(client: client, identity: .preview)

        client.forcedError = .environmentOffline(environmentID: "mac-studio")
        vm.pairingLinkText = "goat2-native://pair/mac-studio"
        await vm.submitPairingLink()
        if case .offline(let msg) = vm.submissionState {
            XCTAssertTrue(msg.contains("mac-studio"))
        } else {
            XCTFail("Expected offline state")
        }

        client.forcedError = .authExpired(environmentID: "mac-studio")
        await vm.submitPairingLink()
        if case .authExpired(let msg) = vm.submissionState {
            XCTAssertTrue(msg.contains("expired"))
        } else {
            XCTFail("Expected authExpired state")
        }

        client.forcedError = nil
        let degraded = MachineSummary(
            id: "cc-linux-01",
            name: "cc-linux-01",
            transportLabel: "Pen Relay",
            status: .degraded,
            activeThreadCount: 1
        )
        let reconnected = await vm.reconnect(machine: degraded)
        XCTAssertEqual(reconnected?.status, .online)
    }

    @MainActor
    func testKeychainCutoverMigratesAccountNoiseShardedMetadataAndBlocksTOCTOURotationOverwrite() async {
        let backend = InMemoryKeychainBackend()
        let provider = FakeProtectedDataProvider(available: false)
        let gate = ProtectedDataGate(provider: provider)
        let accessGroup = GoatAppIdentity.productionCutover.keychainAccessGroup
        let nodeID = Self.validNodeID
        let pubKey = "pk_ed25519_test_key"
        let noiseKeyName = LegacyExpoSecureStoreKeys.penNoisePrivateKey(publicKey: pubKey)
        let encodedCredKey = LegacyExpoSecureStoreKeys.shardedCredentialKey(connectionID: "conn:1")
        let encodedDpopKey = LegacyExpoSecureStoreKeys.shardedDpopKey(environmentID: "env/1")
        XCTAssertEqual(encodedCredKey, "goat.secret.cred.conn_3a_1")
        XCTAssertEqual(encodedDpopKey, "goat.secret.dpop.env_2f_1")

        // Seed authoritative local catalog metadata WITHOUT any legacy goat.connection-catalog.v1 Keychain blob!
        let validInnerDoc = "{\\\"schemaVersion\\\":1,\\\"targets\\\":[],\\\"profiles\\\":[],\\\"credentials\\\":[],\\\"remoteDpopTokens\\\":[]}"
        let localMetadata = InMemoryCatalogMetadataProvider(
            json: "{\"schemaVersion\":2,\"metadataDocumentRaw\":\"\(validInnerDoc)\",\"credentialIds\":[\"conn:1\"],\"remoteDpopEnvironmentIds\":[\"env/1\"],\"lastSeenByEnvironmentId\":{\"env/1\":1700000000}}"
        )

        // Account-approved machine uses goat.mobile.cloud.noiseKey.v1 as phoneKeyRef!
        backend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.cloudNoiseKeyV1, value: "account-noise-priv", accessGroup: accessGroup)
        backend.seedLegacy(service: "app:no-auth", logicalKey: noiseKeyName, value: "pairing-noise-priv", accessGroup: accessGroup)
        backend.seedLegacy(service: "app:no-auth", logicalKey: encodedCredKey, value: "{\"token\":\"sharded\"}", accessGroup: accessGroup)
        backend.seedLegacy(service: "app:no-auth", logicalKey: encodedDpopKey, value: "{\"dpop\":\"priv\"}", accessGroup: accessGroup)
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: nodeID),
            value: "{\"host\":\"192.168.1.42\",\"phoneKeyRef\":\"\(LegacyExpoSecureStoreKeys.cloudNoiseKeyV1)\"}",
            accessGroup: accessGroup
        )
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.penPairingKey(nodeID: nodeID),
            value: "{\"current\":{\"key\":{\"publicKey\":\"\(pubKey)\",\"privateKeyRef\":\"\(noiseKeyName)\"}}}",
            accessGroup: accessGroup
        )
        backend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex, value: "[\"\(nodeID)\"]", accessGroup: accessGroup)
        backend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.penPairingsIndex, value: "[\"\(nodeID)\"]", accessGroup: accessGroup)
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.displayCacheKeyV1,
            value: "device-only-key-material",
            accessGroup: accessGroup,
            accessibility: .whenUnlockedThisDeviceOnly
        )
        backend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.homeTokenV1, value: "stale-expo-token", accessGroup: accessGroup)

        // Simulate TOCTOU concurrent native credential rotation right before insert!
        backend.onBeforeAddIfAbsent = { item in
            if item.accountData == Data(LegacyExpoSecureStoreKeys.homeTokenV1.utf8) {
                backend.seedLegacy(
                    service: LegacyExpoSecureStoreReader.defaultNativeService,
                    logicalKey: LegacyExpoSecureStoreKeys.homeTokenV1,
                    value: "concurrently-rotated-native-token",
                    accessGroup: accessGroup,
                    accessibility: .afterFirstUnlock
                )
            }
        }

        let reader = LegacyExpoSecureStoreReader(accessGroup: accessGroup, backend: backend, protectedDataGate: gate)
        let migrator = LegacyExpoSecureStoreMigrator(
            reader: reader,
            protectedDataGate: gate,
            localCatalogMetadataProvider: localMetadata
        )
        let vm = PairingViewModel(client: PreviewGoatCoreClient(), identity: .productionCutover, migrator: migrator)

        await vm.runCutoverMigration(waitForUnlock: false)
        XCTAssertEqual(vm.cutoverState, .waitingForDeviceUnlock)

        let retryTask = Task { @MainActor in
            await vm.retryCutoverMigration()
        }
        await provider.waitForObserverRegistration()
        provider.unlock()
        await retryTask.value

        guard case .completed(let report) = vm.cutoverState else {
            return XCTFail("Expected completed cutover state, got \(vm.cutoverState)")
        }
        XCTAssertTrue(report.protectedDataReady)
        XCTAssertTrue(report.preservedExistingNativeKeys.contains(LegacyExpoSecureStoreKeys.homeTokenV1))
        XCTAssertTrue(report.migratedKeys.contains(encodedCredKey))
        XCTAssertTrue(report.migratedKeys.contains(encodedDpopKey))
        XCTAssertTrue(report.migratedKeys.contains(LegacyExpoSecureStoreKeys.cloudNoiseKeyV1))

        // Verify TOCTOU rotated native credential was NOT overwritten!
        let nativeHomeToken = backend.storedRecord(
            service: LegacyExpoSecureStoreReader.defaultNativeService,
            logicalKey: LegacyExpoSecureStoreKeys.homeTokenV1,
            accessGroup: accessGroup
        )
        XCTAssertEqual(nativeHomeToken?.data, Data("concurrently-rotated-native-token".utf8))

        // Verify strict dependency-first write ordering: leaf keys < records < indexes!
        let writtenOrder = backend.recordedWrites.compactMap { String(data: $0.accountData, encoding: .utf8) }
        guard let cloudNoiseIdx = writtenOrder.firstIndex(of: LegacyExpoSecureStoreKeys.cloudNoiseKeyV1),
              let pairingNoiseIdx = writtenOrder.firstIndex(of: noiseKeyName),
              let credIdx = writtenOrder.firstIndex(of: encodedCredKey),
              let machineRecIdx = writtenOrder.firstIndex(of: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: nodeID)),
              let pairingRecIdx = writtenOrder.firstIndex(of: LegacyExpoSecureStoreKeys.penPairingKey(nodeID: nodeID)),
              let machinesIndexIdx = writtenOrder.firstIndex(of: LegacyExpoSecureStoreKeys.penMachinesIndex),
              let pairingsIndexIdx = writtenOrder.firstIndex(of: LegacyExpoSecureStoreKeys.penPairingsIndex) else {
            return XCTFail("Missing expected keys in write order: \(writtenOrder)")
        }
        XCTAssertLessThan(cloudNoiseIdx, machineRecIdx)
        XCTAssertLessThan(pairingNoiseIdx, pairingRecIdx)
        XCTAssertLessThan(credIdx, machinesIndexIdx)
        XCTAssertLessThan(machineRecIdx, machinesIndexIdx)
        XCTAssertLessThan(pairingRecIdx, pairingsIndexIdx)

        // Relock after first unlock MUST NEVER report clean install!
        provider.relock()
        await vm.runCutoverMigration(waitForUnlock: false)
        XCTAssertEqual(vm.cutoverState, .waitingForDeviceUnlock)
    }

    func testCutoverRejectsMalformedMachineRecordMissingChildMissingNoiseKeyAndInvalidNodeID() async {
        let accessGroup = GoatAppIdentity.productionCutover.keychainAccessGroup
        let provider = FakeProtectedDataProvider(available: true)
        let gate = ProtectedDataGate(provider: provider)
        let emptyMeta = InMemoryCatalogMetadataProvider(json: nil)

        // Case 1: Invalid node ID
        let badBackend = InMemoryKeychainBackend()
        badBackend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex, value: "[\"not-valid\"]", accessGroup: accessGroup)
        let badMigrator = LegacyExpoSecureStoreMigrator(
            reader: LegacyExpoSecureStoreReader(accessGroup: accessGroup, backend: badBackend, protectedDataGate: gate),
            protectedDataGate: gate,
            localCatalogMetadataProvider: emptyMeta
        )
        if case .failed(let msg) = await badMigrator.runMigration(waitForUnlock: false) {
            XCTAssertTrue(msg.contains("invalid Pen node id"))
        } else {
            XCTFail("Expected failure for invalid Pen node id")
        }

        // Case 2: Malformed machine record `{}` without phoneKeyRef -> MUST fail with zero writes
        let emptyRecordBackend = InMemoryKeychainBackend()
        emptyRecordBackend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex, value: "[\"\(Self.validNodeID)\"]", accessGroup: accessGroup)
        emptyRecordBackend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: Self.validNodeID), value: "{}", accessGroup: accessGroup)
        let emptyRecordMigrator = LegacyExpoSecureStoreMigrator(
            reader: LegacyExpoSecureStoreReader(accessGroup: accessGroup, backend: emptyRecordBackend, protectedDataGate: gate),
            protectedDataGate: gate,
            localCatalogMetadataProvider: emptyMeta
        )
        if case .failed = await emptyRecordMigrator.runMigration(waitForUnlock: false) {
            XCTAssertTrue(emptyRecordBackend.recordedWrites.isEmpty)
        } else {
            XCTFail("Expected failure for malformed {} machine record")
        }

        // Case 3: Referenced Noise private key missing -> MUST fail before publishing machine record or index
        let missingNoiseBackend = InMemoryKeychainBackend()
        let missingKeyRef = LegacyExpoSecureStoreKeys.penNoisePrivateKey(publicKey: "missing_pk")
        missingNoiseBackend.seedLegacy(service: "app:no-auth", logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex, value: "[\"\(Self.validNodeID)\"]", accessGroup: accessGroup)
        missingNoiseBackend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: Self.validNodeID),
            value: "{\"phoneKeyRef\":\"\(missingKeyRef)\"}",
            accessGroup: accessGroup
        )
        let missingNoiseMigrator = LegacyExpoSecureStoreMigrator(
            reader: LegacyExpoSecureStoreReader(accessGroup: accessGroup, backend: missingNoiseBackend, protectedDataGate: gate),
            protectedDataGate: gate,
            localCatalogMetadataProvider: emptyMeta
        )
        if case .failed(let msg) = await missingNoiseMigrator.runMigration(waitForUnlock: false) {
            XCTAssertTrue(msg.contains(missingKeyRef))
            XCTAssertTrue(missingNoiseBackend.recordedWrites.isEmpty)
        } else {
            XCTFail("Expected failure for missing referenced Noise private key")
        }
    }

    @MainActor
    func testWorkspaceMachineRemovalPurgesThreadsInvalidatesPagesAndRejectsCrossMachineDetailLoad() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(
            client: client,
            identity: .preview,
            biometricAuthorizer: StubBiometricAuthorizer(outcome: .authorized)
        )
        let threadsVM = ThreadsViewModel()

        await workspace.refresh()
        await threadsVM.executeSearch(using: client)
        workspace.openThread(id: "thr-ios-scaffold")

        // Unknown decision fails closed in WorkspaceViewModel
        await workspace.resolveDecision(id: "unknown-decision", action: .approve)
        XCTAssertTrue(workspace.connectionBannerMessage?.contains("unknown") == true)

        // Removing active machine removes all mac-studio threads & invalidates paged cache
        await workspace.removeMachine(id: "mac-studio")
        XCTAssertNil(workspace.selectedThreadID)
        XCTAssertEqual(workspace.snapshot?.activeMachine?.id, "macbookpro2")
        XCTAssertFalse(workspace.snapshot?.threads.contains(where: { $0.machineID == "mac-studio" }) ?? true)

        let validMachineIDs = Set(workspace.snapshot?.machines.map(\.id) ?? [])
        threadsVM.invalidateForMachineChange(validMachineIDs: validMachineIDs)
        await threadsVM.executeSearch(using: client)
        XCTAssertFalse(threadsVM.pagedItems.contains(where: { $0.machineID == "mac-studio" }))

        // Attempting to load removed mac-studio thread under macbookpro2 fails cleanly (never leaks stale data)
        let crossMachineVM = workspace.detailViewModel(for: "thr-ios-scaffold")
        XCTAssertEqual(crossMachineVM.loadTaskKey, "macbookpro2::thr-ios-scaffold")
        await crossMachineVM.load()
        if case .failed = crossMachineVM.loadState {
            // Expected failure
        } else {
            XCTFail("Expected failed state when loading removed machine's thread under another machine")
        }
    }

    func testUnconfiguredClientRejectsAllM3AOperationsHonestly() async {
        let client = UnconfiguredGoatCoreClient()

        func assertNotAttached(_ block: () async throws -> Void, file: StaticString = #filePath, line: UInt = #line) async {
            do {
                try await block()
                XCTFail("Expected coreBindingNotAttached", file: file, line: line)
            } catch let error as GoatCoreError {
                guard case .coreBindingNotAttached = error else {
                    XCTFail("Unexpected GoatCoreError: \(error)", file: file, line: line)
                    return
                }
            } catch {
                XCTFail("Unexpected error: \(error)", file: file, line: line)
            }
        }

        await assertNotAttached { _ = try await client.reconnectMachine(id: "m1") }
        await assertNotAttached { _ = try await client.removeMachine(id: "m1") }
        await assertNotAttached { _ = try await client.launchBotPrompt(botID: "b1", prompt: "hi", modelID: nil) }
        await assertNotAttached { _ = try await client.searchThreads(query: ThreadSearchQuery()) }
        await assertNotAttached { _ = try await client.setThreadPinned(threadID: "t1", isPinned: true) }
        await assertNotAttached { _ = try await client.setThreadArchived(threadID: "t1", isArchived: true) }
        await assertNotAttached { try await client.answerDecision(decisionID: "d1", answer: "yes") }
        await assertNotAttached { try await client.snoozeInboxItem(itemID: "d1", durationLabel: "1h") }
        await assertNotAttached { try await client.unsnoozeInboxItem(itemID: "d1") }
        await assertNotAttached { try await client.markInboxItemRead(itemID: "d1") }
        await assertNotAttached { try await client.markAllInboxRead() }
        await assertNotAttached { _ = try await client.stopThreadRun(threadID: "t1") }
        await assertNotAttached { _ = try await client.queueOutboxMessage(threadID: "t1", text: "hi", attachments: []) }
        await assertNotAttached { _ = try await client.retryOutboxMessage(entryID: "o1") }
        await assertNotAttached { try await client.cancelOutboxMessage(entryID: "o1") }
        await assertNotAttached { _ = try await client.loadLibrarySettings(identity: .preview) }
        await assertNotAttached { _ = try await client.updateNotificationPrivacy(.safeGeneric) }
        await assertNotAttached { _ = try await client.updateAppearancePreference(.dark) }
        await assertNotAttached { _ = try await client.clearVolatileCache() }
    }
}
