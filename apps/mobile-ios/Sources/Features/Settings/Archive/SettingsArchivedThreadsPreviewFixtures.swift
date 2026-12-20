#if DEBUG
import Foundation

@MainActor
private final class SettingsArchivePreviewSource: SettingsArchivedThreadsSourcing {
    let threads: [SettingsArchivedThread]
    init(_ threads: [SettingsArchivedThread]) { self.threads = threads }
    func load(query: String, machineID: String?) async throws -> [SettingsArchivedThread] { threads }
    func unarchive(threadID: String) async throws {}
}

public enum SettingsArchivedThreadsPreviewFixtures {
    @MainActor
    public static func populatedModel() async -> SettingsArchivedThreadsViewModel {
        let threads = [
            SettingsArchivedThread(id: "a", title: "Ship the settings hub", projectTitle: "goat2", machineID: "studio", machineLabel: "Mac Studio", branch: "goat2", archivedAt: Date(timeIntervalSince1970: 200), remoteMachineName: nil),
            SettingsArchivedThread(id: "b", title: "Remote notes", projectTitle: "goat2", machineID: "mini", machineLabel: "Mac mini", branch: "main", archivedAt: Date(timeIntervalSince1970: 100), remoteMachineName: "Mac mini"),
        ]
        let model = SettingsArchivedThreadsViewModel(
            source: SettingsArchivePreviewSource(threads),
            machines: [
                SettingsMachineRecord(id: "studio", label: "Mac Studio", status: .online),
                SettingsMachineRecord(id: "mini", label: "Mac mini", status: .offline),
            ]
        )
        await model.load()
        return model
    }

    @MainActor
    public static func emptyModel() async -> SettingsArchivedThreadsViewModel {
        let model = SettingsArchivedThreadsViewModel(source: SettingsArchivePreviewSource([]), machines: [])
        await model.load()
        return model
    }
}
#endif
