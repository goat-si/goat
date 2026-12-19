import Testing
@testable import GoatMobileiOSCore

private struct FixedPermission: SettingsNotificationPermissionReading {
    let value: SettingsNotificationPermission
    func currentPermission() async -> SettingsNotificationPermission { value }
}

@MainActor
private final class OpenedRoutes {
    var requests: [SettingsRouteRequest] = []
}

@MainActor
@Suite("Settings hub view model")
struct SettingsHubViewModelTests {
    private func makeModel(
        machines: [SettingsHubMachine] = [],
        permission: SettingsNotificationPermission = .undetermined,
        storage: MemoryPreferenceStorage = MemoryPreferenceStorage(),
        opened: OpenedRoutes = OpenedRoutes()
    ) -> SettingsHubViewModel {
        SettingsHubViewModel(
            loadMachines: { machines },
            preferences: SettingsPreferences(storage: storage),
            permissionReader: FixedPermission(value: permission),
            onOpen: { opened.requests.append($0) }
        )
    }

    @Test func tappingARowOpensItsRoute() async throws {
        let opened = OpenedRoutes()
        let model = makeModel(opened: opened)
        await model.load()
        let appearance = try #require(model.sections.flatMap(\.rows).first { $0.title == "Appearance" })
        model.open(appearance.request)
        #expect(opened.requests == [SettingsRouteRequest(.settingsAppearance)])
    }

    @Test func loadFeedsMachinesAndPermissionIntoRowsAndChecklist() async {
        let machines = [SettingsHubMachine(id: "m1", label: "Studio", hostAddress: "", isOnline: true, hasConnectionError: false)]
        let model = makeModel(machines: machines, permission: .enabled)
        await model.load()
        #expect(model.sections[0].rows.first { $0.title == "Paired hosts" }?.value == "1")
        #expect(model.checklist.allDone)
    }

    @Test func machineSummariesMapToHubMachines() {
        let online = SettingsHubMachine(summary: MachineSummary(id: "a", name: "A", transportLabel: "Direct LAN", status: .degraded, activeThreadCount: 0, hostAddress: "a.local"))
        #expect(online.isOnline && !online.hasConnectionError && online.hostAddress == "a.local")
        let expired = SettingsHubMachine(summary: MachineSummary(id: "b", name: "B", transportLabel: "Direct LAN", status: .authExpired, activeThreadCount: 0))
        #expect(!expired.isOnline && expired.hasConnectionError)
        let offline = SettingsHubMachine(summary: MachineSummary(id: "c", name: "C", transportLabel: "Direct LAN", status: .offline, activeThreadCount: 0))
        #expect(!offline.isOnline && !offline.hasConnectionError)
    }

    @Test func showExpandsAFinishedChecklistAndHideDismissesIt() async {
        let storage = MemoryPreferenceStorage()
        let machines = [SettingsHubMachine(id: "m1", label: "Studio", hostAddress: "", isOnline: true, hasConnectionError: false)]
        let model = makeModel(machines: machines, permission: .enabled, storage: storage)
        await model.load()
        #expect(model.isChecklistCollapsed)
        model.toggleChecklist()
        #expect(!model.isChecklistCollapsed)
        #expect(SettingsPreferences(storage: storage).document.onboardingChecklistDismissed == false)
        model.toggleChecklist()
        #expect(model.isChecklistCollapsed)
        #expect(SettingsPreferences(storage: storage).document.onboardingChecklistDismissed == true)
    }

    @Test func aFailedReloadKeepsTheMachinesAlreadyShown() async {
        final class Flaky: @unchecked Sendable { var fail = false }
        let flaky = Flaky()
        let model = SettingsHubViewModel(
            loadMachines: {
                if flaky.fail { throw GoatCoreError.rpcFailure(message: "offline") }
                return [SettingsHubMachine(id: "m1", label: "Studio", hostAddress: "", isOnline: true, hasConnectionError: false)]
            },
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            permissionReader: FixedPermission(value: .enabled),
            onOpen: { _ in }
        )
        await model.load()
        flaky.fail = true
        await model.load()
        #expect(model.machines.map(\.id) == ["m1"])
    }

    @Test func computerUseLeavesTheCountWhileTheChecklistIsDismissed() async {
        let storage = MemoryPreferenceStorage()
        SettingsPreferences(storage: storage).update { $0.onboardingChecklistDismissed = true }
        let model = SettingsHubViewModel(
            loadMachines: { [] },
            preferences: SettingsPreferences(storage: storage),
            capabilities: SettingsHostCapabilities(computerUseStatus: SettingsComputerUseStatus(platformSupported: true, ready: false)),
            permissionReader: FixedPermission(value: .undetermined),
            onOpen: { _ in }
        )
        await model.load()
        #expect(!model.checklist.items.contains { $0.step == .computerUse })
        model.toggleChecklist()
        #expect(model.checklist.items.contains { $0.step == .computerUse })
    }

    @Test func closingSettingsResetsTheScope() async {
        let machines = [
            SettingsHubMachine(id: "m1", label: "Studio", hostAddress: "", isOnline: true, hasConnectionError: false),
            SettingsHubMachine(id: "m2", label: "Mini", hostAddress: "", isOnline: true, hasConnectionError: false),
        ]
        let model = makeModel(machines: machines)
        await model.load()
        model.toggleEnvironment("m1")
        #expect(model.scope.selectedIDs == ["m2"])
        model.settingsClosed()
        #expect(model.scope.selectedIDs == nil)
    }
}
