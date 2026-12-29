import Foundation
import SwiftUI
import XCTest
#if canImport(AppKit)
import AppKit
#endif
@testable import GoatMobileiOSCore

final class Build19HapticsOverridesDriversTests: XCTestCase {
    // MARK: - 2. seq 755 P0-2: SettingsMachineDeviceOverridesStore Transport Wiring

    private func makeTestMachine(
        envID: String,
        nodeID: String,
        name: String,
        relays: [String] = ["https://relay.goat.si"],
        direct: [String] = []
    ) -> PersistedPairedMachineRecord {
        PersistedPairedMachineRecord(
            environmentID: envID,
            nodeID: nodeID,
            displayName: name,
            remoteNoisePubB64: "pub-\(nodeID)",
            relays: relays,
            direct: direct,
            hostAddress: direct.first ?? relays.first ?? nodeID,
            routeKindRaw: direct.isEmpty ? ConnectionRouteKind.penRelay.rawValue : ConnectionRouteKind.directLAN.rawValue
        )
    }

    @MainActor
    func testMachineOverridesControlLiveConnectionResolutionAndFailover() async throws {
        let suiteName = "si.goat.tests.b19.overrides.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defaults.removePersistentDomain(forName: suiteName)
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let center = NotificationCenter()
        let overrides = SettingsMachineDeviceOverridesStore(
            defaults: defaults,
            keyPrefix: "b19.test.",
            notificationCenter: center
        )
        overrides.setEnabled(false, for: "env-a")
        overrides.saveDirectAddresses(
            [
                SettingsDirectAddressEntry(address: "192.168.1.50:4040", subtitle: "LAN", isUserAdded: true),
                SettingsDirectAddressEntry(address: "mac-b.tail123.ts.net:4040", subtitle: "MagicDNS", isUserAdded: true),
                SettingsDirectAddressEntry(address: "10.0.0.2:4040", subtitle: "Duplicate", isUserAdded: true),
            ],
            for: "env-b"
        )
        overrides.setSelectedHubID("env-b")

        let keychain = InMemoryKeychainForRealHub()
        let store = NativePairedMachineStore(backend: keychain, overridesSource: overrides.source)
        let machineA = makeTestMachine(envID: "env-a", nodeID: "node-a", name: "Mac A")
        let machineB = makeTestMachine(envID: "env-b", nodeID: "node-b", name: "Mac B", direct: ["10.0.0.2:4040"])
        store.savePairedMachines([machineA, machineB])
        store.saveActiveMachineID("env-a")

        XCTAssertEqual(store.loadActiveMachineID(), "env-b", "storedHubId must take precedence over stale activeMachineID")
        XCTAssertFalse(store.isMachineEnabled("env-a"))
        XCTAssertTrue(store.isMachineEnabled("env-b"))

        let effectiveB = store.effectiveRecord(for: machineB)
        XCTAssertEqual(effectiveB.direct, ["192.168.1.50:4040", "mac-b.tail123.ts.net:4040", "10.0.0.2:4040"])
        XCTAssertEqual(effectiveB.routeKindRaw, ConnectionRouteKind.tailscaleDirect.rawValue)

        let bridge = FakeNativeClientBridge()
        let client = LiveGoatCoreClient(
            bridge: bridge,
            identity: .preview,
            machineStore: store,
            enableNetworkMonitor: false
        )
        _ = try await client.loadWorkspaceSnapshot()

        XCTAssertEqual(
            bridge.openedSockets.map(\.nodeID),
            ["node-b"],
            "Disabled env-a must not dial and selected Hub env-b must dial as Home Hub"
        )
        XCTAssertEqual(
            bridge.openedSockets.first?.direct,
            ["192.168.1.50:4040", "mac-b.tail123.ts.net:4040", "10.0.0.2:4040"],
            "Custom direct addresses from SettingsMachineDeviceOverridesStore must be merged into socket open"
        )
        XCTAssertEqual(bridge.openedSockets.first?.relays, ["https://relay.goat.si"])

        // Explicit direct dial against disabled env-a must be refused cleanly.
        try client.connectMachineSocket(machineA, demand: .explicitDirect)
        XCTAssertEqual(bridge.openedSockets.count, 1, "Disabled machine must refuse even explicit direct dials")

        // Updating custom direct addresses on connected env-b closes old socket with full teardown and re-dials (C-Gate P1-4).
        let initialSocketB = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.triggerWake(with: NativeChangeBatch(changes: [
            .socketStateChanged(environmentID: "env-b", socketID: initialSocketB, state: "connected", detail: nil),
        ], hasMore: false))
        await client.waitForDrainIdle()
        client.lock.withLock { _ = client.pushCoalesceSentSocketIDs.insert(initialSocketB) }
        overrides.saveDirectAddresses(
            [SettingsDirectAddressEntry(address: "192.168.1.99:4040", subtitle: "LAN", isUserAdded: true)],
            for: "env-b"
        )
        client.applyMachineDeviceOverrides(changeKind: .directAddresses, affectedEnvironmentID: "env-b")
        XCTAssertTrue(bridge.closedSockets.contains(initialSocketB), "Old socket must close on custom direct address update")
        XCTAssertFalse(
            client.lock.withLock { client.pushCoalesceSentSocketIDs.contains(initialSocketB) },
            "Direct-address redial must run performSocketClosedTeardown to clear socket-scoped state"
        )
        XCTAssertEqual(bridge.openedSockets.last?.nodeID, "node-b")
        XCTAssertEqual(bridge.openedSockets.last?.direct, ["192.168.1.99:4040", "10.0.0.2:4040"])

        // Re-enabling env-a and switching Hub to env-a evicts env-b and dials env-a as Home Hub.
        let secondSocketB = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        overrides.setEnabled(true, for: "env-a")
        overrides.setSelectedHubID("env-a")
        client.applyMachineDeviceOverrides(changeKind: .selectedHub, affectedEnvironmentID: "env-a")
        XCTAssertTrue(bridge.closedSockets.contains(secondSocketB), "Switching Hub must evict previous Home Hub socket")
        XCTAssertEqual(client.socketGovernor.currentHomeEnvironmentID, "env-a")
        XCTAssertEqual(bridge.openedSockets.last?.nodeID, "node-a")

        // Disabling ALL paired machines evicts active socket, clears activeMachineID, and dials zero hosts (C-Gate P2-2).
        let socketA = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        let dialCountBeforeDisableAll = bridge.openedSockets.count
        overrides.setEnabled(false, for: "env-a")
        overrides.setEnabled(false, for: "env-b")
        client.applyMachineDeviceOverrides(changeKind: .enabled, affectedEnvironmentID: "env-a")
        XCTAssertTrue(bridge.closedSockets.contains(socketA))
        XCTAssertNil(client.socketGovernor.currentHomeEnvironmentID)
        XCTAssertNil(client.lock.withLock { client.activeMachineID }, "activeMachineID must clear when every paired host is disabled")
        XCTAssertEqual(bridge.openedSockets.count, dialCountBeforeDisableAll)
        _ = try await client.loadWorkspaceSnapshot()
        XCTAssertEqual(bridge.openedSockets.count, dialCountBeforeDisableAll, "Zero sockets may open when all hosts are disabled")
    }

    @MainActor
    func testLiveMobileSocketGovernorEnforcesDisabledAndHubReplacement() {
        let governor = LiveMobileSocketGovernor()
        _ = governor.setHomeEnvironmentID("env-a")
        XCTAssertEqual(
            governor.requestDial(environmentID: "env-a", socketID: "s-a", routeKind: .relay, demand: .homeOrExisting),
            .allow(role: .home, evicted: [])
        )
        governor.confirmConnected(environmentID: "env-a", socketID: "s-a")

        // Switching Home Hub to env-b evicts env-a from Home slot.
        let hubEvicted = governor.setHomeEnvironmentID("env-b")
        XCTAssertEqual(hubEvicted.map(\.environmentID), ["env-a"])
        XCTAssertEqual(hubEvicted.map(\.reason), [.replaced])
        XCTAssertEqual(governor.currentHomeEnvironmentID, "env-b")

        XCTAssertEqual(
            governor.requestDial(environmentID: "env-b", socketID: "s-b", routeKind: .relay, demand: .homeOrExisting),
            .allow(role: .home, evicted: [])
        )

        // Disabling env-b evicts it with .hostDisabled and blocks subsequent dials + auto-reconnect.
        let disabledEvicted = governor.syncDisabledEnvironments(["env-b"])
        XCTAssertEqual(disabledEvicted.map(\.environmentID), ["env-b"])
        XCTAssertEqual(disabledEvicted.map(\.reason), [.hostDisabled])
        XCTAssertFalse(governor.shouldAutoReconnect(environmentID: "env-b"))
        XCTAssertEqual(
            governor.requestDial(environmentID: "env-b", socketID: "s-b2", routeKind: .relay, demand: .explicitDirect),
            .denyDisabled
        )
        _ = governor.setHomeEnvironmentID("env-b")
        XCTAssertNil(governor.currentHomeEnvironmentID, "Disabled host must never become Home Hub")
    }

    @MainActor
    func testBootstrapForwardsLiveOverrideNotificationsToResolvedLiveClient() async throws {
        let suiteName = "si.goat.tests.b19.bootstrap.overrides.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suiteName))
        defaults.removePersistentDomain(forName: suiteName)
        defer { defaults.removePersistentDomain(forName: suiteName) }

        let center = NotificationCenter()
        let overrides = SettingsMachineDeviceOverridesStore(
            defaults: defaults,
            keyPrefix: "b19.boot.",
            notificationCenter: center
        )
        let keychain = InMemoryKeychainForRealHub()
        let seedStore = NativePairedMachineStore(backend: keychain, overridesSource: overrides.source)
        seedStore.savePairedMachines([
            makeTestMachine(envID: "env-a", nodeID: "node-a", name: "Mac A"),
            makeTestMachine(envID: "env-b", nodeID: "node-b", name: "Mac B"),
        ])
        seedStore.saveActiveMachineID("env-a")

        let tempDir = FileManager.default.temporaryDirectory.appendingPathComponent("b19-boot-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: tempDir) }

        final class BridgeHolder: @unchecked Sendable { var bridge: FakeNativeClientBridge? }
        let holder = BridgeHolder()
        let overridesQueue = DispatchQueue(label: "si.goat.tests.b19.overrides-queue")

        let bootstrap = GoatAppBootstrap(
            identity: .preview,
            protectedDataGate: ProtectedDataGate(provider: MutableProtectedDataProvider(initial: true)),
            taskRunner: NoOpBgTaskRunner(),
            keychainBackend: keychain,
            cacheDirectoryOverride: tempDir,
            bridgeFactory: { _, _, _ in
                let b = FakeNativeClientBridge()
                holder.bridge = b
                return b
            },
            notificationCenter: center,
            machineOverridesSource: overrides.source,
            machineOverridesQueue: overridesQueue
        )

        _ = await bootstrap.awaitCutoverMigration(waitForUnlock: false)
        _ = try await bootstrap.coreClient.loadWorkspaceSnapshot()
        let bridge = try XCTUnwrap(holder.bridge)
        XCTAssertEqual(bridge.openedSockets.map(\.nodeID), ["node-a"])
        let sockA = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        // Mutating SettingsMachineDeviceOverridesStore notifies GoatAppBootstrap -> live transport immediately!
        overrides.setEnabled(false, for: "env-a")
        await withCheckedContinuation { continuation in
            overridesQueue.async { continuation.resume() }
        }
        XCTAssertTrue(bridge.closedSockets.contains(sockA), "Disabling env-a in Settings must close its live socket")
        XCTAssertEqual(bridge.openedSockets.last?.nodeID, "node-b", "Disabling active Hub must promote and dial standby env-b")
    }
}
