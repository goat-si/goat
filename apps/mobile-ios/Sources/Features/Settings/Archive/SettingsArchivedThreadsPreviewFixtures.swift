#if DEBUG
import Foundation

@MainActor
private final class SettingsArchivePreviewSource: SettingsArchivedThreadsSourcing {
    let threads: [SettingsArchivedThread]
    var receipts: [SettingsDeletedThreadReceipt]
    init(_ threads: [SettingsArchivedThread], receipts: [SettingsDeletedThreadReceipt] = []) {
        self.threads = threads
        self.receipts = receipts
    }
    func load(query: String, machineID: String?) async throws -> [SettingsArchivedThread] { threads }
    func unarchive(threadID: String) async throws {}
    func loadDeleteReceipts(machineID: String?, machines: [SettingsMachineRecord]) async throws -> [SettingsDeletedThreadReceipt] { receipts }
    func restoreDeletedThread(receiptID: String, machineID: String) async throws {
        receipts.removeAll { $0.receiptID == receiptID }
    }
    func purgeDeleteReceipt(receiptID: String, machineID: String) async throws {
        receipts.removeAll { $0.receiptID == receiptID }
    }
}

public enum SettingsArchivedThreadsPreviewFixtures {
    @MainActor
    public static func populatedModel() async -> SettingsArchivedThreadsViewModel {
        let threads = [
            SettingsArchivedThread(id: "a", title: "Ship the settings hub", projectTitle: "goat2", machineID: "studio", machineLabel: "Mac Studio", branch: "goat2", archivedAt: Date(timeIntervalSince1970: 200), remoteMachineName: nil),
            SettingsArchivedThread(id: "b", title: "Remote notes", projectTitle: "goat2", machineID: "mini", machineLabel: "Mac mini", branch: "main", archivedAt: Date(timeIntervalSince1970: 100), remoteMachineName: "Mac mini"),
        ]
        let now = Date()
        let receipts = [
            SettingsDeletedThreadReceipt(
                receiptID: "rcpt_preview_1",
                threadID: "thr_deleted_1",
                title: "Draft migration plan",
                machineID: "studio",
                machineLabel: "Mac Studio",
                branch: "goat2",
                deletedAt: now.addingTimeInterval(-3600),
                expiresAt: now.addingTimeInterval(6 * 86_400)
            ),
        ]
        let model = SettingsArchivedThreadsViewModel(
            source: SettingsArchivePreviewSource(threads, receipts: receipts),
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
