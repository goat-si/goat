import Foundation
import Observation

/// The external jobs in Priority, and the one sheet that is open over the thread list.
@Observable
@MainActor
final class LaunchedSheetsStore {
    enum Sheet: Identifiable {
        case group(GroupSheetModel)
        case job(JobSheetModel)
        case pastJobs(PastJobsModel)

        var id: String {
            switch self {
            case .group(let model): "group:\(model.id)"
            case .job(let model): "job:\(model.id)"
            case .pastJobs: "past-jobs"
            }
        }

        @MainActor fileprivate func close() {
            switch self {
            case .group(let model): model.close()
            case .job(let model): model.close()
            case .pastJobs(let model): model.close()
            }
        }
    }

    private(set) var jobs: [ExternalJobItem] = []
    private(set) var pastJobs: [PastJobsCount] = []
    private(set) var places = ExternalJobPlaces()
    /// The job that was opened from the past jobs. It lies over their sheet, and closing it goes back to them.
    var pastJob: JobSheetModel? {
        didSet {
            guard let oldValue, oldValue !== pastJob else { return }
            if case .pastJobs(let past)? = open { past.show(oldValue.job, environmentID: oldValue.environmentID) }
            oldValue.close()
        }
    }
    /// A sheet that goes away drops its threads.
    var open: Sheet? {
        didSet {
            guard oldValue?.id != open?.id else { return }
            oldValue?.close()
            pastJob = nil
        }
    }

    func refreshJobs(from client: (any LaunchedGroupsClient)?) {
        let next = client?.activeExternalJobs() ?? []
        if next != jobs { jobs = next }
        let past = client?.pastExternalJobs() ?? [], places = client?.externalJobPlaces() ?? ExternalJobPlaces()
        if past != pastJobs { pastJobs = past }
        if places != self.places { self.places = places }
        if case .pastJobs(let model)? = open { model.hideActive(Set(next.map(\.id))) }
        for model in openJobs { if let item = next.first(where: { $0.id == model.id }) { model.take(item) } }
    }

    func openGroup(_ thread: ThreadSummary, counts: LaunchedGroupCounts, client: any GoatCoreClientProtocol) {
        open = .group(GroupSheetModel(thread: thread, counts: counts, client: ReadyClient.find(client, as: (any LaunchedGroupsClient).self)))
    }

    func openJob(_ item: ExternalJobItem, client: any GoatCoreClientProtocol) {
        open = .job(JobSheetModel(item: item, client: ReadyClient.find(client, as: (any LaunchedGroupsClient).self)))
    }

    func openPastJobs(_ hosts: [PastJobsCount], client: (any LaunchedGroupsClient)?) {
        let model = PastJobsModel(hosts: hosts, client: client)
        model.hideActive(Set(jobs.map(\.id)))
        open = .pastJobs(model)
    }

    func openPastJob(_ item: ExternalJobItem, client: (any LaunchedGroupsClient)?) {
        pastJob = JobSheetModel(item: item, client: client)
    }

    private var openJobs: [JobSheetModel] {
        if case .job(let model)? = open { [model] } else { pastJob.map { [$0] } ?? [] }
    }

    /// The host says that these jobs changed.
    func jobsChanged(_ notification: Notification) {
        let environmentID = notification.userInfo?["environmentId"] as? String, jobIDs = notification.userInfo?["jobIds"] as? [String] ?? []
        for model in openJobs where model.environmentID == environmentID && jobIDs.contains(model.jobID) { Task { await model.refresh() } }
    }
}
