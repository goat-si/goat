#if DEBUG
import Foundation

/// Preview and evidence fixtures only. Production passes real machines and `SettingsHostCapabilities.notExposed`.
public enum SettingsHubPreviewFixtures {
    public static let machines = [
        SettingsHubMachine(id: "studio", label: "Mac Studio", hostAddress: "studio.local", isOnline: true, hasConnectionError: false),
        SettingsHubMachine(id: "mini", label: "Mac mini", hostAddress: "mini.local", isOnline: false, hasConnectionError: false),
    ]

    public static let capabilities = SettingsHostCapabilities(
        account: true,
        goatBotHomeSupported: true,
        memoryReachableMachineIDs: ["studio"],
        projectGroups: [SettingsProjectGroup(key: "goat2", label: "goat2", archived: false)],
        fleetMachineCount: 3
    )

    private struct FixedPermission: SettingsNotificationPermissionReading {
        let value: SettingsNotificationPermission
        func currentPermission() async -> SettingsNotificationPermission { value }
    }

    @MainActor
    public static func model(
        machines: [SettingsHubMachine] = machines,
        capabilities: SettingsHostCapabilities = capabilities,
        permission: SettingsNotificationPermission = .undetermined
    ) -> SettingsHubViewModel {
        SettingsHubViewModel(
            loadMachines: { machines },
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            capabilities: capabilities,
            permissionReader: FixedPermission(value: permission),
            // As on the trunk today: this lane's pages are registered, other lanes' screens (Decision inbox) are not.
            canOpen: { $0.owner != .external },
            onOpen: { _ in }
        )
    }
}
#endif
