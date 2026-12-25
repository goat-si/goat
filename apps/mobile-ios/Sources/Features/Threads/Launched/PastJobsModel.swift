import Foundation
import Observation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The jobs that ended, while their sheet is open. Every host has its own list. They are read one after the other, and a host
/// that does not answer holds up none of the others.
@Observable
@MainActor
final class PastJobsModel {
    /// Host after host, and the newest job of each first.
    private(set) var jobs: [ExternalJobItem] = []
    private(set) var hasMore = true
    private(set) var isLoading = false
    private(set) var loadFailed = false
    /// Goes up with every load. The end of the list asks again then.
    private(set) var pagesLoaded = 0

    private struct Host {
        let environmentID: String
        var jobs: [ExternalJobItem] = []
        var cursor: String?
        var isAtEnd = false
        var hasFailed = false
    }

    @ObservationIgnored private let client: (any LaunchedGroupsClient)?
    @ObservationIgnored private var hosts: [Host]
    /// Jobs that run again. They are in the thread list.
    @ObservationIgnored private var activeIDs: Set<String> = []
    @ObservationIgnored private var isClosed = false
    @ObservationIgnored private var loader: Task<Void, Never>?

    init(hosts: [PastJobsCount], client: (any LaunchedGroupsClient)?) {
        self.hosts = hosts.map { Host(environmentID: $0.environmentID) }
        self.client = client
    }

    // MARK: - Pages

    /// What stands at the end of the list.
    var end: LaunchedListEnd { loadFailed ? .failed : hasMore || isLoading ? .loads : .complete }

    /// Loads the next page. When every host that is left has failed, this asks them again. The load belongs to the sheet, so a
    /// row that scrolls away does not stop it.
    func loadMore() async {
        if loader == nil {
            loader = Task {
                await loadNext()
                loader = nil
            }
        }
        await loader?.value
    }

    private func loadNext() async {
        guard !isClosed else { return }
        if !hosts.contains(where: { !$0.isAtEnd && !$0.hasFailed }) {
            for index in hosts.indices { hosts[index].hasFailed = false }
        }
        isLoading = true
        publish()
        let shown = jobs.count
        // A page can bring nothing new to show, and then no row would ask for the next one.
        while !isClosed, jobs.count == shown, let index = hosts.firstIndex(where: { !$0.isAtEnd && !$0.hasFailed }) {
            await loadPage(ofHostAt: index)
            publish()
        }
        isLoading = false
        pagesLoaded += 1
        publish()
    }

    /// For the row that came on screen.
    func loadMoreIfNeeded(after item: ExternalJobItem) async {
        guard hasMore, !isLoading, !loadFailed, jobs.suffix(5).contains(where: { $0.id == item.id }) else { return }
        await loadMore()
    }

    private func loadPage(ofHostAt index: Int) async {
        let host = hosts[index]
        do {
            guard let client else { throw GoatCoreError.environmentOffline(environmentID: host.environmentID) }
            let answer = try await client.loadPastExternalJobs(
                environmentID: host.environmentID, paramsJSON: pastJobsParamsJson(cursor: host.cursor)
            )
            guard !isClosed else { return }
            guard let page = parseJobListJson(listJson: answer) else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The computer's answer could not be read."))
            }
            let known = Set(host.jobs.map(\.id))
            hosts[index].jobs += page.jobs.map { ExternalJobItem(environmentID: host.environmentID, job: $0) }.filter { !known.contains($0.id) }
            hosts[index].cursor = page.nextCursor
            hosts[index].isAtEnd = page.nextCursor == nil
        } catch {
            guard !isClosed else { return }
            hosts[index].hasFailed = true
        }
    }

    // MARK: - Changes

    func hideActive(_ ids: Set<String>) {
        activeIDs = ids
        publish()
    }

    /// The job as its own sheet showed it last.
    func show(_ job: FfiExternalJob, environmentID: String) {
        for host in hosts.indices where hosts[host].environmentID == environmentID {
            for index in hosts[host].jobs.indices where hosts[host].jobs[index].job.jobId == job.jobId {
                hosts[host].jobs[index] = ExternalJobItem(environmentID: environmentID, job: job)
            }
        }
        publish()
    }

    func close() {
        isClosed = true
        hosts = []
        publish()
    }

    private func publish() {
        let next = hosts.flatMap(\.jobs).filter { !activeIDs.contains($0.id) }
        if next != jobs { jobs = next }
        let isLeft = hosts.contains { !$0.isAtEnd }
        if isLeft != hasMore { hasMore = isLeft }
        let hasFailed = !isLoading && isLeft && !hosts.contains { !$0.isAtEnd && !$0.hasFailed }
        if hasFailed != loadFailed { loadFailed = hasFailed }
    }
}
