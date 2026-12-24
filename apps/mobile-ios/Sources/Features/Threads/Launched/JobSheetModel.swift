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
    /// Threads that were all read here count as read until the host sends other numbers.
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
    /// Goes up with every answer, also one without new rows. The end of the list asks again then.
    private(set) var pagesLoaded = 0
    private(set) var isMarkingRead = false

    @ObservationIgnored private let client: (any LaunchedGroupsClient)?
    @ObservationIgnored private let handle: JobSheetHandle
    /// The load that failed was for the next page, so Retry asks for that page.
    @ObservationIgnored private var failedPage = false
    /// What was read here. The core keeps the cards as the host sent them, so older pages still say unread.
    @ObservationIgnored private var readSequences: [String: UInt64] = [:]
    /// The job as the host sent it last, with its unread threads.
    @ObservationIgnored private var reported: FfiExternalJob
    /// The activity of a thread does not change `updatedAt`, so only other counts say that there is news.
    @ObservationIgnored private var countsWhenRead: FfiGroupCounts?
    /// The job in the thread list as it was taken last.
    @ObservationIgnored private var row: FfiExternalJob
    /// The cards by their text, each read once. Nil for one that could not be read.
    @ObservationIgnored private var threadsByCard: [String: LaunchedThread?] = [:]

    nonisolated let id: String
    var counts: LaunchedGroupCounts { LaunchedGroupCounts(job.counts) }

    init(item: ExternalJobItem, client: (any LaunchedGroupsClient)?) {
        id = item.id
        environmentID = item.environmentID
        jobID = item.job.jobId
        job = item.job
        reported = item.job
        row = item.job
        self.client = client
        handle = JobSheetHandle(jobId: item.job.jobId)
    }

    /// The row of the job changed. Its counts are newer than those of the last answer.
    func take(_ item: ExternalJobItem) {
        guard item.job != row else { return }
        row = item.job
        if !(row.updatedAt < reported.updatedAt) { report(row) }
    }

    private func report(_ next: FfiExternalJob) {
        reported = next
        if next.counts != countsWhenRead { countsWhenRead = nil }
        showJob()
    }

    private func showJob() {
        var shown = reported
        if countsWhenRead != nil { shown.counts.unread = 0 }
        if shown != job { job = shown }
    }

    // MARK: - Loading

    func refresh() async {
        repeat {
            guard let load = handle.beginRefresh() else { return publish() }
            await run(load, isPage: false)
        } while handle.view().wantsRefresh && !Task.isCancelled
    }

    /// The load belongs to the sheet, so a row that scrolls away does not stop it.
    func loadMore() async {
        await Task {
            guard let load = handle.beginMore() else { return }
            await run(load, isPage: true)
            if handle.view().wantsRefresh { await refresh() }
        }.value
    }

    func loadMoreIfNeeded(after thread: LaunchedThread) async {
        guard hasMore, !isLoading, !loadFailed, completed.suffix(5).contains(where: { $0.id == thread.id }) else { return }
        await loadMore()
    }

    func retry() async { if failedPage { await loadMore() } else { await refresh() } }

    /// What stands at the end of the list. A job that changes often must not show a spinner each time.
    var end: LaunchedListEnd {
        if loadFailed { return .failed }
        return hasMore || (isLoading && needsYou.isEmpty && running.isEmpty && completed.isEmpty) ? .loads : .complete
    }

    enum Section { case made, needsYou, running, moreActive, completed }

    /// What the sheet shows from top to bottom. A section without content is not there.
    var sections: [Section] {
        [
            pullRequests.isEmpty && artifacts.isEmpty ? nil : .made, needsYou.isEmpty ? nil : .needsYou, running.isEmpty ? nil : .running,
            hasMoreActive ? .moreActive : nil, completed.isEmpty ? nil : .completed,
        ].compactMap { $0 }
    }

    private func run(_ load: FfiSheetLoad, isPage: Bool) async {
        publish()
        do {
            guard let client else { throw GoatCoreError.environmentOffline(environmentID: environmentID) }
            let answer = try await client.loadExternalJob(
                environmentID: environmentID, paramsJSON: externalJobDetailParamsJson(jobId: jobID, completedCursor: load.cursor)
            )
            if handle.finishLoadJson(token: load.token, detailJson: answer), let next = handle.view().job { report(next) }
        } catch {
            _ = handle.failLoad(token: load.token)
        }
        failedPage = isPage
        await readCards()
        pagesLoaded += 1
        publish()
    }

    // MARK: - Reading

    var canMarkAllRead: Bool { counts.unread > 0 && !isMarkingRead }

    /// Reads every thread of the job with one call, also those the sheet has not loaded. Throws when the host could not reach
    /// some of them, which stay unread.
    func markAllRead() async throws {
        guard canMarkAllRead else { return }
        guard let client else { throw GoatCoreError.environmentOffline(environmentID: environmentID) }
        // Noted before the call goes out: what arrives from here on stays unread.
        let seen = needsYou + running + completed, noted = reported.counts
        isMarkingRead = true
        defer { isMarkingRead = false }
        let failed = try await client.markExternalJobRead(
            environmentID: environmentID, jobID: jobID, seen: seen.filter(\.isUnread).compactMap(\.read)
        )
        let unread = Set(failed.map(\.threadID))
        for thread in seen where !unread.contains(thread.id) { readSequences[thread.id] = thread.sequence }
        if failed.isEmpty, reported.counts == noted { countsWhenRead = noted }
        showJob()
        publish()
        guard let first = failed.first else { return await refresh() }
        // The answer to the tap does not wait for the sheet.
        Task { await refresh() }
        throw GoatCoreError.rpcFailure(message: first.message)
    }

    // MARK: - State

    func close() {
        handle.dismiss()
        publish()
    }

    /// Reads the cards that came with the last answer, away from the main actor.
    private func readCards() async {
        let view = handle.view(), cards = Set(view.needsYou + view.running + view.completed).subtracting(threadsByCard.keys)
        guard !cards.isEmpty, let client else { return }
        let environmentID = environmentID
        let read = await Task.detached(priority: .userInitiated) {
            cards.map { ($0, client.launchedThreads(cards: [$0], environmentID: environmentID).first) }
        }.value
        for (card, thread) in read { threadsByCard.updateValue(thread, forKey: card) }
    }

    /// Shows the state of the core as it is now, so a result that comes late never replaces a newer one.
    private func publish() {
        let view = handle.view()
        func set<Value: Equatable>(_ path: ReferenceWritableKeyPath<JobSheetModel, Value>, _ value: Value) {
            if self[keyPath: path] != value { self[keyPath: path] = value }
        }
        let cards = Set(view.needsYou + view.running + view.completed)
        // The cards of a newer answer are being read. That answer shows itself, and until then its rows are the ones before.
        if cards.allSatisfy({ threadsByCard[$0] != nil }) {
            func threads(_ cards: [String]) -> [LaunchedThread] {
                cards.compactMap { threadsByCard[$0] ?? nil }.map { thread in
                    readSequences[thread.id].map { thread.sequence <= $0 } == true ? thread.asRead : thread
                }
            }
            set(\.needsYou, threads(view.needsYou))
            set(\.running, threads(view.running))
            set(\.completed, threads(view.completed))
            if threadsByCard.count > cards.count { threadsByCard = threadsByCard.filter { cards.contains($0.key) } }
        }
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
