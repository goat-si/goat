import Foundation
import Observation

/// The external jobs in Priority, and the one sheet that is open over the thread list.
@Observable
@MainActor
final class LaunchedSheetsStore {
    enum Sheet: Identifiable {
        case group(GroupSheetModel)
        case job(JobSheetModel)

        var id: String {
            switch self {
            case .group(let model): "group:\(model.id)"
            case .job(let model): "job:\(model.id)"
            }
        }

        @MainActor fileprivate func close() {
            switch self {
            case .group(let model): model.close()
            case .job(let model): model.close()
            }
        }
    }

    private(set) var jobs: [ExternalJobItem] = []
    /// A sheet that goes away drops its threads.
    var open: Sheet? {
        didSet { if oldValue?.id != open?.id { oldValue?.close() } }
    }

    func refreshJobs(client: any GoatCoreClientProtocol) {
        let next = ReadyClient.find(client, as: (any LaunchedGroupsClient).self)?.activeExternalJobs() ?? []
        if next != jobs { jobs = next }
        guard case .job(let model)? = open, let item = next.first(where: { $0.id == model.id }) else { return }
        model.take(item)
    }

    func openGroup(_ thread: ThreadSummary, counts: LaunchedGroupCounts, client: any GoatCoreClientProtocol) {
        open = .group(GroupSheetModel(thread: thread, counts: counts, client: ReadyClient.find(client, as: (any LaunchedGroupsClient).self)))
    }

    func openJob(_ item: ExternalJobItem, client: any GoatCoreClientProtocol) {
        open = .job(JobSheetModel(item: item, client: ReadyClient.find(client, as: (any LaunchedGroupsClient).self)))
    }

    /// The host says that these jobs changed.
    func jobsChanged(_ notification: Notification) {
        guard case .job(let model)? = open, notification.userInfo?["environmentId"] as? String == model.environmentID,
              (notification.userInfo?["jobIds"] as? [String])?.contains(model.jobID) == true else { return }
        Task { await model.refresh() }
    }
}
