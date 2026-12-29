import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Regression tests for iOS <-> Android Pairing Flow & Paired Hosts / Settings reactive refresh parity
/// (G-01, G-02, G-04, G-05, G-07, G-08).
@MainActor
final class PairingAndHostsParityTests: XCTestCase {
    private struct StubPermissionReader: SettingsNotificationPermissionReading {
        let value: SettingsNotificationPermission
        func currentPermission() async -> SettingsNotificationPermission { value }
    }

    private final class StubMachinesClient: SettingsMachinesClienting, @unchecked Sendable {
        var machines: [SettingsMachineRecord]
        var remoteProbeLoadCount = 0
        var localOnlyLoadCount = 0
        init(_ machines: [SettingsMachineRecord]) { self.machines = machines }
        func loadMachines() async throws -> [SettingsMachineRecord] {
            try await loadMachines(includeRemoteProbes: true)
        }
        func loadMachines(includeRemoteProbes: Bool) async throws -> [SettingsMachineRecord] {
            if includeRemoteProbes { remoteProbeLoadCount += 1 } else { localOnlyLoadCount += 1 }
            return machines
        }
        func reconnectMachine(id: String) async throws -> SettingsMachineRecord {
            machines.first { $0.id == id } ?? machines[0]
        }
        func removeMachine(id: String) async throws {
            machines.removeAll { $0.id == id }
        }
    }

    func testSettingsHubDistinguishesDirectPairedCountFromFleetCount() async {
        let paired = SettingsHubMachine(
            id: "hub-1", label: "Mac Studio", hostAddress: "192.168.1.10", isOnline: true,
            hasConnectionError: false, isDirectPaired: true
        )
        let fleetPeer = SettingsHubMachine(
            id: "peer-win", label: "Windows Desktop", hostAddress: "via Mac Studio", isOnline: true,
            hasConnectionError: false, isDirectPaired: false
        )
        let sections = SettingsHubModel.sections(
            SettingsHubInput(
                machines: [paired, fleetPeer],
                capabilities: .notExposed
            ),
            locale: Locale(identifier: "en_US")
        )
        let pairedRow = sections.flatMap(\.rows).first { $0.request.name == .settingsEnvironments }
        XCTAssertEqual(pairedRow?.value, "1 · 2 in fleet")

        // Checklist pairedCount must count only directly paired hosts (not unpaired fleet peers).
        let model = SettingsHubViewModel(
            loadMachines: { [fleetPeer] },
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            permissionReader: StubPermissionReader(value: .enabled),
            onOpen: { _ in }
        )
        await model.load()
        XCTAssertEqual(model.checklist.items.first?.status, .pending)
    }

    func testSettingsHubRefreshHostsReprobesBotHomeOnWorkspaceNotification() async {
        final class State: @unchecked Sendable {
            var isPaired = false
            var botHomeProbes = 0
        }
        let state = State()
        let center = NotificationCenter()
        let model = SettingsHubViewModel(
            loadMachines: {
                state.isPaired
                    ? [SettingsHubMachine(id: "hub-1", label: "Mac Studio", hostAddress: "", isOnline: true, hasConnectionError: false)]
                    : []
            },
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            permissionReader: StubPermissionReader(value: .enabled),
            probeBotHome: {
                state.botHomeProbes += 1
                return state.isPaired
            },
            onOpen: { _ in }
        )

        await model.load()
        XCTAssertEqual(state.botHomeProbes, 1, "load() must probe Bot Home once, not twice")
        XCTAssertFalse(model.sections.flatMap(\.rows).contains { $0.request.name == .settingsGoatBot })

        model.observeHostChanges(center: center)
        defer { model.stopObservingHostChanges() }

        state.isPaired = true
        center.post(name: .goatLiveWorkspaceDidChange, object: nil)

        let deadline = Date().addingTimeInterval(2.0)
        while !model.sections.flatMap(\.rows).contains(where: { $0.request.name == .settingsGoatBot }) && Date() < deadline {
            try? await Task.sleep(for: .milliseconds(30))  // discipline-allow: test-fixed-sleep polling debounced Combine notification
        }
        XCTAssertTrue(model.sections.flatMap(\.rows).contains { $0.request.name == .settingsGoatBot })
        XCTAssertGreaterThanOrEqual(state.botHomeProbes, 2)
    }

    func testTailscaleRouteInferenceCoversMagicDnsAndIpv6() {
        let magic = ParsedPenQrPayload(
            version: 1, nodeID: "n1", serverNoisePubB64: "k", secretB64: "s",
            expiresAtUnixSeconds: 0, relays: [], direct: ["studio.tail0b1c.ts.net:47022"]
        )
        XCTAssertEqual(magic.inferredRouteKind, .tailscaleDirect)

        let ipv6 = ParsedPenQrPayload(
            version: 1, nodeID: "n2", serverNoisePubB64: "k", secretB64: "s",
            expiresAtUnixSeconds: 0, relays: [], direct: ["[fd7a:115c:a1e0::1]:47022"]
        )
        XCTAssertEqual(ipv6.inferredRouteKind, .tailscaleDirect)
    }

    func testRemovalPromptIncludesDependentFleetPeersAndSetAsHubWarnsForLaptop() async {
        let laptop = SettingsMachineRecord(
            id: "env-laptop", label: "MacBook Pro", hostAddress: "192.168.1.20", status: .online,
            routeKind: .directLAN, enabled: true, isRelayManaged: false
        )
        let offlineHub = SettingsMachineRecord(
            id: "env-hub", label: "Mac Studio", hostAddress: "192.168.1.10", status: .offline,
            routeKind: .directLAN, enabled: true, isRelayManaged: false
        )
        let prompt = SettingsMachineRemoval.prompt(for: offlineHub, dependentLabels: ["Windows Desktop"])
        XCTAssertTrue(prompt.message.contains("Windows Desktop"), prompt.message)

        let detail = SettingsMachineDetailViewModel(
            environmentID: laptop.id,
            client: StubMachinesClient([offlineHub, laptop]),
            onSetAsHub: { _ in },
            dependentLabelsProvider: { _ in ["Windows Desktop"] }
        )
        await detail.load()
        detail.requestSetAsHub()
        let hubMsg = detail.setAsHubPrompt?.message ?? ""
        XCTAssertTrue(hubMsg.contains("Mac Studio is offline"), hubMsg)
        XCTAssertTrue(hubMsg.contains("laptop"), hubMsg)
    }

    func testSwitchToStandbyMachineCallsSelectMachineHandler() async {
        let offlineHub = SettingsMachineRecord(
            id: "env-hub", label: "Mac Studio", hostAddress: "", status: .offline,
            routeKind: .directLAN, enabled: true, isRelayManaged: false
        )
        let standby = SettingsMachineRecord(
            id: "env-standby", label: "Mac mini", hostAddress: "", status: .online,
            routeKind: .penRelay, enabled: true, isRelayManaged: false
        )
        var selectedIDs: [String] = []
        let vm = SettingsMachinesViewModel(
            client: StubMachinesClient([offlineHub, standby]),
            onOpen: { _ in },
            onSelectMachine: { id in selectedIDs.append(id) }
        )
        await vm.load()
        vm.switchToStandbyMachine("env-standby")
        let deadline = Date().addingTimeInterval(1.0)
        while selectedIDs.isEmpty && Date() < deadline {
            try? await Task.sleep(for: .milliseconds(20))  // discipline-allow: test-fixed-sleep waiting for Task inside switchToStandbyMachine
        }
        XCTAssertEqual(selectedIDs, ["env-standby"])
    }
}
