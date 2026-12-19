import Foundation
import Testing
@testable import GoatMobileiOSCore

/// Settings > Scheduled tasks on a GOAT 2 host (RN SettingsScheduledTasksRouteScreen.tsx:203-330): the page lists the
/// connected environments the Settings scope selects (settings-environment-filter.tsx selectedTargets), and the
/// route is a page this lane registers.
private struct WiringPermission: SettingsNotificationPermissionReading {
    func currentPermission() async -> SettingsNotificationPermission { .enabled }
}

@MainActor
@Suite("Settings scheduled tasks wiring")
struct SettingsScheduledTasksWiringTests {
    private func record(_ id: String, _ status: MachineConnectionStatus) -> SettingsMachineRecord {
        SettingsMachineRecord(id: id, label: id.capitalized, status: status)
    }

    @Test func routeIsARegisteredPage() {
        #expect(SettingsRouteName.settingsScheduledTasks.owner == .page)
        let context = SettingsPageContext(client: PreviewGoatCoreClient(), preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .dev, machines: { [] })
        #expect(SettingsPageDestinations.live(context).canOpen(.settingsScheduledTasks))
    }

    @Test func targetsAreTheConnectedMachinesInScope() {
        let machines = [record("studio", .online), record("mini", .offline), record("pi", .degraded)]
        var selection = SettingsScopeSelection()
        let all = SettingsScheduledTasksScope.resolve(machines: machines, selection: selection)
        #expect(all.targets.map(\.id) == ["studio", "pi"])
        #expect(all.targets.allSatisfy { $0.projectIDs == nil })
        #expect(all.hasAvailableTargets)

        selection.toggleEnvironment("studio", connected: ["studio", "pi"], known: ["studio", "mini", "pi"])
        #expect(SettingsScheduledTasksScope.resolve(machines: machines, selection: selection).targets.map(\.id) == ["pi"])

        selection.toggleEnvironment("pi", connected: ["studio", "pi"], known: ["studio", "mini", "pi"])
        let none = SettingsScheduledTasksScope.resolve(machines: machines, selection: selection)
        #expect(none.targets.isEmpty)
        #expect(none.hasAvailableTargets, "connected environments exist, so the page says the filter matches none")
    }

    @Test func noConnectedMachineMeansNothingAvailable() {
        let result = SettingsScheduledTasksScope.resolve(machines: [record("mini", .offline)], selection: SettingsScopeSelection())
        #expect(result.targets.isEmpty)
        #expect(!result.hasAvailableTargets)
    }

    /// RN keeps one filter for the whole Settings stack, so a page sees the selection the hub menu made.
    @Test func hubAndPagesShareOneScope() async {
        let store = SettingsScopeStore()
        let hub = SettingsHubViewModel(
            loadMachines: { [SettingsHubMachine(id: "studio", label: "Studio", hostAddress: "", isOnline: true, hasConnectionError: false),
                             SettingsHubMachine(id: "pi", label: "Pi", hostAddress: "", isOnline: true, hasConnectionError: false)] },
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            permissionReader: WiringPermission(),
            scopeStore: store,
            onOpen: { _ in }
        )
        await hub.load()
        hub.toggleEnvironment("studio")
        #expect(store.selection.includes("studio") == false)
        #expect(store.selection.includes("pi"))
        hub.settingsClosed()
        #expect(store.selection.selectedIDs == nil)
    }
}
