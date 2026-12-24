import Foundation
import Observation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The open sheet of an external job. The core keeps its sections and pages, and gives the cards back as the host sent them.
@Observable
@MainActor
final class JobSheetModel: Identifiable {
    let environmentID: String
    let jobID: String
    private(set) var job: FfiExternalJob
    private(set) var needsYou: [LaunchedThread] = []
    private(set) var running: [LaunchedThread] = []
    private(set) var completed: [LaunchedThread] = []
    private(set) var pullRequests: [FfiJobPullRequest] = []
    private(set) var artifacts: [FfiJobArtifact] = []
    /// The job has more active threads than the sheet lists.
    private(set) var hasMoreActive = false
    private(set) var hasMore = false
    private(set) var isLoading = false
    private(set) var loadFailed = false
    private(set) var isMarkingRead = false

    @ObservationIgnored private let client: (any LaunchedGroupsClient)?
    @ObservationIgnored private let handle: JobSheetHandle
    /// The load that failed was for the next page, so Retry asks for that page.
    @ObservationIgnored private var failedPage = false
    /// What was read here. The core keeps the cards as the host sent them, so older pages still say unread.
    @ObservationIgnored private var readSequences: [String: UInt64] = [:]
    @ObservationIgnored private var readUpdatedAt: String?

    nonisolated let id: String
    var counts: LaunchedGroupCounts { LaunchedGroupCounts(job.counts) }

    init(item: ExternalJobItem, client: (any LaunchedGroupsClient)?) {
        id = item.id
        environmentID = item.environmentID
        jobID = item.job.jobId
        job = item.job
        self.client = client
        handle = JobSheetHandle(jobId: item.job.jobId)
    }

    /// The row of the job changed. Its counts are newer than those of the last answer.
    func take(_ item: ExternalJobItem) {
        let next = asRead(item.job)
        if next != job, !(next.updatedAt < job.updatedAt) { job = next }
    }

    func refresh() async {
        repeat {
            guard let load = handle.beginRefresh() else { return publish() }
            await run(load, isPage: false)
        } while handle.view().wantsRefresh && !Task.isCancelled
    }

    func loadMore() async {
        guard let load = handle.beginMore() else { return }
        await run(load, isPage: true)
        if handle.view().wantsRefresh { await refresh() }
    }

    func loadMoreIfNeeded(after thread: LaunchedThread) async {
        guard hasMore, !isLoading, !loadFailed, completed.suffix(5).contains(where: { $0.id == thread.id }) else { return }
        await loadMore()
    }

    func retry() async { if failedPage { await loadMore() } else { await refresh() } }

    // MARK: - Reading

    var canMarkAllRead: Bool { counts.unread > 0 && !isMarkingRead }

    /// Reads every thread of the job with one call, also those the sheet has not loaded.
    func markAllRead() async throws {
        guard canMarkAllRead else { return }
        guard let client else { throw GoatCoreError.environmentOffline(environmentID: environmentID) }
        // Noted before the call goes out: what arrives from here on stays unread.
        let seen = needsYou + running + completed, updatedAt = job.updatedAt
        isMarkingRead = true
        defer { isMarkingRead = false }
        try await client.markExternalJobRead(environmentID: environmentID, jobID: jobID, seen: seen.filter(\.isUnread).compactMap(\.read))
        for thread in seen { readSequences[thread.id] = thread.sequence }
        readUpdatedAt = updatedAt
        job = asRead(job)
        publish()
        await refresh()
    }

    /// A job with newer activity than at the tap keeps its number.
    private func asRead(_ job: FfiExternalJob) -> FfiExternalJob {
        guard let readUpdatedAt, !(readUpdatedAt < job.updatedAt) else { return job }
        var copy = job
        copy.counts.unread = 0
        return copy
    }

    // MARK: - State

    func close() {
        handle.dismiss()
        publish()
    }

    private func run(_ load: FfiSheetLoad, isPage: Bool) async {
        publish()
        do {
            guard let client else { throw GoatCoreError.environmentOffline(environmentID: environmentID) }
            let answer = try await client.loadExternalJob(
                environmentID: environmentID, paramsJSON: externalJobDetailParamsJson(jobId: jobID, completedCursor: load.cursor)
            )
            _ = handle.finishLoadJson(token: load.token, detailJson: answer)
        } catch {
            _ = handle.failLoad(token: load.token)
        }
        failedPage = isPage
        publish()
    }

    private func publish() {
        let view = handle.view()
        func threads(_ cards: [String]) -> [LaunchedThread] {
            (client?.launchedThreads(cards: cards, environmentID: environmentID) ?? []).map { thread in
                readSequences[thread.id].map { thread.sequence <= $0 } == true ? thread.asRead : thread
            }
        }
        func set<Value: Equatable>(_ path: ReferenceWritableKeyPath<JobSheetModel, Value>, _ value: Value) {
            if self[keyPath: path] != value { self[keyPath: path] = value }
        }
        if let job = view.job { set(\.job, asRead(job)) }
        set(\.needsYou, threads(view.needsYou))
        set(\.running, threads(view.running))
        set(\.completed, threads(view.completed))
        set(\.pullRequests, view.pullRequests)
        set(\.artifacts, view.artifacts)
        set(\.hasMoreActive, view.activeTruncated)
        set(\.hasMore, view.hasMore)
        set(\.isLoading, view.isLoading)
        set(\.loadFailed, view.loadFailed)
    }
}

extension JobSheetModel {
    /// The open requests of a thread, from the list the Inbox answers.
    static func requests(of thread: LaunchedThread, in items: [InboxDecisionItem]) -> [InboxDecisionItem] {
        items.filter { item in
            item.machineID == thread.thread.machineID
                && HostScopedThreadID.rawThreadID(from: item.threadID) == HostScopedThreadID.rawThreadID(from: thread.id)
        }
    }
}
