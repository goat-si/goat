import Testing
@testable import GoatMobileiOSCore

private struct MemoryWiringPermission: SettingsNotificationPermissionReading {
    func currentPermission() async -> SettingsNotificationPermission { .enabled }
}

/// Settings > Memory wiring. RN draws "Memory · {device}" for each connected GOAT 2 computer whose memory is reachable
/// (SettingsRouteScreen.tsx:300,327-332, SettingsMemoryEntryPoints.tsx:40-55, memoryReachability.logic.ts:15-31). The
/// route is registered only when the client serves the Memory calls, so no entry opens a page that can only fail
/// (the P16M-02 rule), and the capability never resolves the live client (P17A-01).
@MainActor
@Suite("Settings memory wiring")
struct SettingsMemoryWiringTests {
    private func context(_ client: any GoatCoreClientProtocol) -> SettingsPageContext {
        SettingsPageContext(client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
                            identity: .dev, machines: { [] }, scope: SettingsScopeStore())
    }

    @Test func theRouteIsRegisteredOnlyWhenTheClientServesMemory() {
        #expect(SettingsPageDestinations.live(context(PreviewGoatCoreClient())).canOpen(.settingsMemory))
        #expect(!SettingsPageDestinations.live(context(UnconfiguredGoatCoreClient())).canOpen(.settingsMemory))
        #expect(!UnconfiguredGoatCoreClient().canLoadMemory)
    }

    private func hub(probe: @escaping @MainActor () async throws -> [String: Bool]) -> SettingsHubViewModel {
        SettingsHubViewModel(
            loadMachines: { [SettingsHubMachine(id: "studio", label: "Studio", hostAddress: "", isOnline: true, hasConnectionError: false),
                             SettingsHubMachine(id: "mini", label: "Mini", hostAddress: "", isOnline: true, hasConnectionError: false)] },
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            permissionReader: MemoryWiringPermission(),
            probeMemoryReachability: probe,
            onOpen: { _ in }
        )
    }

    @Test func theHubDrawsMemoryForEachReachableComputer() async {
        let model = hub { ["studio": true, "mini": false] }
        await model.load()
        let titles = model.sections.flatMap(\.rows).map(\.title).filter { $0.hasPrefix("Memory") }
        #expect(titles == ["Memory · Studio"])
    }

    @Test func aProbeThatFailsDrawsNoMemoryRows() async {
        let model = hub { throw GoatCoreError.coreBindingNotAttached(operation: "loadMemoryReachability") }
        await model.load()
        #expect(model.sections.flatMap(\.rows).allSatisfy { !$0.title.hasPrefix("Memory") })
    }
}
