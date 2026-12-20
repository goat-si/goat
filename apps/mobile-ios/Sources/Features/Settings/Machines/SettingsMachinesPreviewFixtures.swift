#if DEBUG
import Foundation

/// Preview and evidence fixtures only. Production builds the pages from GoatCoreMachinesClient and nil host services.
@MainActor
private final class SettingsMachinesPreviewClient: SettingsMachinesClienting {
    let records: [SettingsMachineRecord]
    init(_ records: [SettingsMachineRecord]) { self.records = records }
    func loadMachines() async throws -> [SettingsMachineRecord] { records }
    func removeMachine(id: String) async throws {}
    func reconnectMachine(id: String) async throws -> SettingsMachineRecord {
        records.first { $0.id == id } ?? SettingsMachineRecord(id: id, label: id, status: .online)
    }
}

@MainActor
private final class SettingsMachinesPreviewRouting: SettingsPullRequestRoutingServing {
    func load() async throws -> [SettingsPullRequestRoutingMachine] {
        [SettingsPullRequestRoutingMachine(id: "studio", label: "Mac Studio", subtitle: "studio.local", permission: .read, canSave: true)]
    }
    func save(environmentID: String, permission: SettingsPullRequestRoutingPermission) async throws {}
}

@MainActor
private final class SettingsMachinesPreviewExecution: SettingsHostExecutionMachineServing {
    func load() async throws -> SettingsHostExecutionSnapshot? {
        SettingsHostExecutionSnapshot(
            localName: "Mac Studio", canWrite: true, supportsChoice: true, selectedID: "last",
            choices: [
                SettingsHostExecutionChoice(id: "last", label: "Last used"),
                SettingsHostExecutionChoice(id: "mini", label: "Mac mini"),
            ]
        )
    }
    func save(machineID: String) async throws -> Bool { true }
}

public enum SettingsMachinesPreviewFixtures {
    public static let studio = SettingsMachineRecord(id: "studio", label: "Mac Studio", hostAddress: "studio.local", status: .online, routeKind: .directLAN)
    public static let mini = SettingsMachineRecord(id: "mini", label: "Mac mini", hostAddress: "mini.local", status: .offline, routeKind: .tailscaleDirect)

    @MainActor
    public static func populatedModel() async -> SettingsMachinesViewModel {
        let model = SettingsMachinesViewModel(
            client: SettingsMachinesPreviewClient([studio, mini]),
            hostExecution: SettingsMachinesPreviewExecution(),
            pullRequestRouting: SettingsMachinesPreviewRouting(),
            // As on the trunk today: Add Environment (pairing lane) is not registered, so pairing controls hide.
            canOpen: { $0 != .settingsEnvironmentNew },
            onOpen: { _ in },
            // The app mounts the pairing lane's fleet sheet, so the pill shows its chevron.
            onOpenFleet: {}
        )
        await model.load()
        return model
    }

    @MainActor
    public static func emptyModel() async -> SettingsMachinesViewModel {
        let model = SettingsMachinesViewModel(
            client: SettingsMachinesPreviewClient([]), canOpen: { $0 != .settingsEnvironmentNew }, onOpen: { _ in }
        )
        await model.load()
        return model
    }

    @MainActor
    public static func detailModel() async -> SettingsMachineDetailViewModel {
        let model = SettingsMachineDetailViewModel(environmentID: "mini", client: SettingsMachinesPreviewClient([studio, mini]))
        await model.load()
        return model
    }
}
#endif
