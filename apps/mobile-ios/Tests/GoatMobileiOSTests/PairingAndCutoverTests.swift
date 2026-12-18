import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class PairingAndCutoverTests: XCTestCase {
    @MainActor
    func testPairingStateMachineSupportsQRLinkManualCodeAndRouteInference() async {
        let client = PreviewGoatCoreClient()
        let vm = PairingViewModel(client: client, identity: .preview)

        // Route inference checks: Direct LAN, Tailscale Direct, Pen Relay
        vm.selectedInputTab = .qrScan
        vm.qrPayloadText = "goat2-native://pair?host=192.168.1.42:47021"
        XCTAssertEqual(vm.activeRoutePreview.routeKind, .directLAN)

        vm.qrPayloadText = "goat2-native://pair?host=100.84.12.9:47021"
        XCTAssertEqual(vm.activeRoutePreview.routeKind, .tailscaleDirect)

        vm.selectedInputTab = .manualCode
        XCTAssertEqual(vm.activeRoutePreview.routeKind, .penRelay)

        // Validation error on short manual code
        vm.manualCodeText = "123"
        await vm.submitManualCode()
        if case .failed(let reason) = vm.submissionState {
            XCTAssertTrue(reason.contains("6 characters"))
        } else {
            XCTFail("Expected failed validation for short code")
        }

        // Valid QR pairing -> paired with Tailscale Direct
        vm.selectedInputTab = .qrScan
        vm.qrPayloadText = "goat2-native://pair?host=100.84.12.9:47021"
        await vm.submitQRPayload()
        if case .paired(let machine) = vm.submissionState {
            XCTAssertEqual(machine.routeKind, .tailscaleDirect)
            XCTAssertEqual(machine.status, .online)
        } else {
            XCTFail("Expected paired state for valid QR payload")
        }

        // Valid pairing link -> paired with Direct LAN
        vm.selectedInputTab = .pairingLink
        vm.pairingLinkText = "goat2-native://pair?host=192.168.1.99:47021"
        await vm.submitPairingLink()
        if case .paired(let machine) = vm.submissionState {
            XCTAssertEqual(machine.routeKind, .directLAN)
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

        // Clear error and verify reconnect transitions degraded machine -> online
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
        if case .paired(let machine) = vm.submissionState {
            XCTAssertEqual(machine.id, "cc-linux-01")
            XCTAssertEqual(machine.status, .online)
        } else {
            XCTFail("Expected paired state after reconnect")
        }
    }

    @MainActor
    func testKeychainCutoverMigratorWaitsForUnlockAndMigratesLegacyItemsOnRetry() async {
        let backend = InMemoryKeychainBackend()
        let provider = FakeProtectedDataProvider(available: false)
        let gate = ProtectedDataGate(provider: provider)

        // Seed legacy expo-secure-store entries (including indexed Pen machine + device-only key)
        let accessGroup = GoatAppIdentity.productionCutover.keychainAccessGroup
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex,
            value: "[\"node-alpha\"]",
            accessGroup: accessGroup
        )
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: "node-alpha"),
            value: "{\"host\":\"192.168.1.42\"}",
            accessGroup: accessGroup
        )
        backend.seedLegacy(
            service: "app:no-auth",
            logicalKey: LegacyExpoSecureStoreKeys.displayCacheKeyV1,
            value: "device-only-key-material",
            accessGroup: accessGroup,
            accessibility: .whenUnlockedThisDeviceOnly
        )

        let reader = LegacyExpoSecureStoreReader(
            accessGroup: accessGroup,
            backend: backend,
            protectedDataGate: gate
        )
        let migrator = LegacyExpoSecureStoreMigrator(reader: reader, protectedDataGate: gate)
        let vm = PairingViewModel(client: PreviewGoatCoreClient(), identity: .productionCutover, migrator: migrator)

        // While locked, non-blocking check MUST report .waitingForDeviceUnlock (never silently clean!)
        await vm.runCutoverMigration(waitForUnlock: false)
        XCTAssertEqual(vm.cutoverState, .waitingForDeviceUnlock)
        XCTAssertTrue(vm.cutoverState.needsAttentionBanner)

        // Unlock and retry -> migrates static + indexed Pen machine + device-only key preserving accessibility
        let retryTask = Task { @MainActor in
            await vm.retryCutoverMigration()
        }
        await Task.yield()
        provider.unlock()
        await retryTask.value

        guard case .completed(let report) = vm.cutoverState else {
            return XCTFail("Expected completed cutover state, got \(vm.cutoverState)")
        }
        XCTAssertTrue(report.protectedDataReady)
        XCTAssertTrue(report.migratedKeys.contains(LegacyExpoSecureStoreKeys.penMachinesIndex))
        XCTAssertTrue(report.migratedKeys.contains(LegacyExpoSecureStoreKeys.penMachineKey(nodeID: "node-alpha")))
        XCTAssertTrue(report.migratedKeys.contains(LegacyExpoSecureStoreKeys.displayCacheKeyV1))
        XCTAssertTrue(report.postponedKeys.isEmpty)

        // Verify device-only accessibility was preserved on displayCacheKeyV1 and legacy items untouched
        let migratedDeviceOnly = backend.recordedWrites.first {
            $0.accountData == Data(LegacyExpoSecureStoreKeys.displayCacheKeyV1.utf8)
        }
        XCTAssertEqual(migratedDeviceOnly?.accessibility, .whenUnlockedThisDeviceOnly)
        XCTAssertNotNil(
            backend.storedRecord(
                service: "app:no-auth",
                logicalKey: LegacyExpoSecureStoreKeys.penMachinesIndex,
                accessGroup: accessGroup
            )
        )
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
