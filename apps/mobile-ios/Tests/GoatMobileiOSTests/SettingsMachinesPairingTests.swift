import Testing
@testable import GoatMobileiOSCore

@MainActor
private final class NoMachines: SettingsMachinesClienting {
    func loadMachines() async throws -> [SettingsMachineRecord] { [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online)] }
    func removeMachine(id: String) async throws {}
    func reconnectMachine(id: String) async throws -> SettingsMachineRecord { SettingsMachineRecord(id: id, label: id, status: .online) }
}

@MainActor
private final class OpenedPairingRoutes {
    var requests: [SettingsRouteRequest] = []
    var fleet = 0
}

@MainActor
private final class TwoMachines: SettingsMachinesClienting {
    func loadMachines() async throws -> [SettingsMachineRecord] {
        [SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online),
         SettingsMachineRecord(id: "mini", label: "Mac mini", status: .offline)]
    }
    func removeMachine(id: String) async throws {}
    func reconnectMachine(id: String) async throws -> SettingsMachineRecord { SettingsMachineRecord(id: id, label: id, status: .online) }
}

/// Pass 4 P4S2-02 and the hide-until-registered rule: Machines' pairing controls open Add Environment
/// (SettingsEnvironmentNew) with RN's intent (connectHubIntent.ts:21-66), and are hidden while that screen is not
/// registered instead of opening another screen in its place.
@MainActor
@Suite("Machines pairing controls")
struct SettingsMachinesPairingTests {
    private func model(canOpen: @escaping @MainActor (SettingsRouteName) -> Bool, opened: @escaping @MainActor (SettingsRouteRequest) -> Void = { _ in })
        -> SettingsMachinesViewModel {
        SettingsMachinesViewModel(client: NoMachines(), canOpen: canOpen, onOpen: opened)
    }

    @Test func pairingControlsAreHiddenWhileAddEnvironmentIsNotRegistered() async {
        let view = model { $0 != .settingsEnvironmentNew }
        await view.load()
        #expect(!view.showsPairing)
        #expect(!view.showsAdvanced)
    }

    @Test func pairingControlsCarryTheirIntentOnceAddEnvironmentIsRegistered() async {
        let opened = OpenedPairingRoutes()
        let view = model(canOpen: { _ in true }, opened: { opened.requests.append($0) })
        await view.load()
        #expect(view.showsPairing)
        #expect(view.showsAdvanced)
        view.openPairing()
        view.openAddAnother()
        #expect(opened.requests == [
            SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "change-hub", "replaceEnvironmentId": "studio"]),
            SettingsRouteRequest(.settingsEnvironmentNew, params: ["intent": "add-server"]),
        ])
    }

    /// RN's fleet sheet (SettingsEnvironmentsRouteScreen.tsx:392-406) opens a machine's Settings detail and pairs
    /// through Add Environment. Without that sheet the pill is a summary, never a different sheet.
    @Test func fleetPillOpensOnlyWhenTheFleetSheetIsProvided() async {
        let two = TwoMachines()
        let summary = SettingsMachinesViewModel(client: two, onOpen: { _ in })
        await summary.load()
        #expect(summary.showsFleet)
        #expect(!summary.fleetOpens)

        let opened = OpenedPairingRoutes()
        let sheet = SettingsMachinesViewModel(client: two, onOpen: { _ in }, onOpenFleet: { opened.fleet += 1 })
        await sheet.load()
        #expect(sheet.fleetOpens)
        sheet.openFleet()
        #expect(opened.fleet == 1)
    }
}
