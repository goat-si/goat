#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for `external_jobs_ffi.rs` where the Rust core is not linked, which is only `swift test` on a Mac. The app never
// compiles this part. It has the generated names. `ThreadGroupsAndJobsVectorTests` replays the vectors of the Rust tests.

enum FfiJobStatus: Sendable, Equatable, Hashable { case needsYou, running, failed, done }
enum FfiJobThreadPlace: Sendable, Equatable, Hashable { case ownRow, activeJob, endedJob }

struct FfiExternalJob: Sendable, Equatable, Hashable {
    var jobId, title, clientLabel, clientKind: String
    var repo, branch: String?
    var updatedAt: String
    var status: FfiJobStatus
    var counts: FfiGroupCounts
    var failed, unavailable: UInt64
}

struct FfiJobPullRequest: Sendable, Equatable, Hashable {
    var number: UInt32
    var url, state, title: String
    var isDraft: Bool
}

struct FfiJobArtifact: Sendable, Equatable, Hashable { var artifactId, title, kind: String }

struct FfiJobSheetView: Sendable, Equatable, Hashable {
    var job: FfiExternalJob?
    var needsYou, running: [String]
    var activeTruncated: Bool
    var completed: [String]
    var pullRequests: [FfiJobPullRequest]
    var artifacts: [FfiJobArtifact]
    var hasMore, isLoading, loadFailed, wantsRefresh: Bool
}

func externalJobDetailParamsJson(jobId: String, completedCursor: String?) -> String {
    var params: [String: Any] = ["jobId": jobId]
    if let completedCursor { params["completedCursor"] = completedCursor }
    return LiveGoatCoreClientProjections.encodeJSON(params)
}

struct FfiJobListPage: Sendable, Equatable, Hashable {
    var jobs: [FfiExternalJob]
    var total: UInt64
    var nextCursor: String?
}

func pastJobsParamsJson(cursor: String?) -> String {
    var params: [String: Any] = ["state": "past", "limit": 25]
    if let cursor { params["cursor"] = cursor }
    return LiveGoatCoreClientProjections.encodeJSON(params)
}

func parseJobListJson(listJson: String) -> FfiJobListPage? {
    struct Page: Decodable { var jobs: [JobWire], total: UInt64, nextCursor: String? }
    guard let page = try? JSONDecoder().decode(Page.self, from: Data(listJson.utf8)) else { return nil }
    return FfiJobListPage(jobs: page.jobs.map(\.job), total: page.total, nextCursor: page.nextCursor)
}

private struct JobWire: Decodable {
    struct Client: Decodable { var label, kind: String }

    var jobId, title: String
    var originClient: Client
    var repo, branch: String?
    var updatedAt: String
    var totalThreads, runningThreads, needsYouThreads, failedThreads, unreadThreads: UInt64
    @MayBeMissing var unavailableThreads: UInt64

    var job: FfiExternalJob {
        FfiExternalJob(
            jobId: jobId, title: title, clientLabel: originClient.label, clientKind: originClient.kind, repo: repo, branch: branch,
            updatedAt: updatedAt,
            status: needsYouThreads > 0 ? .needsYou : runningThreads > 0 ? .running : failedThreads > 0 ? .failed : .done,
            counts: FfiGroupCounts(total: totalThreads, running: runningThreads, needsYou: needsYouThreads, unread: unreadThreads),
            failed: failedThreads, unavailable: unavailableThreads
        )
    }
}

struct ExternalJobsStandInState {
    var isSupported = false, isCurrent = false
    var active: [FfiExternalJob] = []
    var activeTotal: UInt64 = 0, pastTotal: UInt64 = 0
}

final class ExternalJobsHandle: CoreStandInState<ExternalJobsStandInState>, @unchecked Sendable {
    private struct Frame: Decodable {
        var active: [JobWire]
        var activeTotal, pastTotal, archivedTotal: UInt64
        var changedJobIds: [String]
    }

    init() { super.init(ExternalJobsStandInState()) }

    func setSupported(supported: Bool) {
        with { state in if supported { state.isSupported = true } else { state = ExternalJobsStandInState() } }
    }

    func isSupported() -> Bool { with { $0.isSupported } }

    func applyFrameJson(frameJson: String) -> [String]? {
        guard let frame = try? JSONDecoder().decode(Frame.self, from: Data(frameJson.utf8)) else { return nil }
        return with { state in
            guard state.isSupported else { return nil }
            state.isCurrent = true
            state.active = frame.active.map(\.job).enumerated().sorted { left, right in
                let asks = (left.element.counts.needsYou > 0, right.element.counts.needsYou > 0)
                if asks.0 != asks.1 { return asks.0 }
                if left.element.updatedAt != right.element.updatedAt { return left.element.updatedAt > right.element.updatedAt }
                return left.offset < right.offset
            }.map(\.element)
            state.activeTotal = frame.activeTotal
            state.pastTotal = frame.pastTotal
            return frame.changedJobIds
        }
    }

    func disconnected() { with { $0.isCurrent = false } }
    func active() -> [FfiExternalJob] { with { $0.active } }
    func pastTotal() -> UInt64 { with { $0.pastTotal } }

    func place(jobId: String?, quiet: Bool, pinned: Bool) -> FfiJobThreadPlace {
        with { state in
            guard let jobId, !pinned else { return .ownRow }
            if state.active.contains(where: { $0.jobId == jobId }) { return .activeJob }
            return quiet && state.isCurrent && state.activeTotal == UInt64(state.active.count) ? .endedJob : .ownRow
        }
    }
}

/// A thread card of a job, kept as the host sent it.
struct JobThreadStandIn: Equatable {
    let id: String, nodeID: String?, needsYou: Bool, card: String

    init(_ card: [String: Any]) {
        id = card["id"] as? String ?? ""
        nodeID = (card["machine"] as? [String: Any])?["nodeId"] as? String
        let asks = card["needsYou"].map { !($0 is NSNull) } ?? false
        needsYou = asks || (card["openAsks"] as? Int ?? 0) > 0
        self.card = LiveGoatCoreClientProjections.encodeJSON(card)
    }

    func isSameThread(_ other: JobThreadStandIn) -> Bool { id == other.id && nodeID == other.nodeID }
}

struct JobSheetStandInState {
    var job: FfiExternalJob?
    var active: [JobThreadStandIn] = [], completed: [JobThreadStandIn] = []
    var activeTruncated = false, wantsRefresh = false, failed = false, closed = false
    var cursor: String?
    var pullRequests: [FfiJobPullRequest] = []
    var artifacts: [FfiJobArtifact] = []
    var nextToken: UInt64 = 0
    var inFlight: (token: UInt64, isWhole: Bool)?

    mutating func begin(cursor: String?) -> FfiSheetLoad {
        nextToken += 1
        failed = false
        inFlight = (nextToken, cursor == nil)
        return FfiSheetLoad(token: nextToken, cursor: cursor)
    }
}

final class JobSheetHandle: CoreStandInState<JobSheetStandInState>, @unchecked Sendable {
    init(jobId: String) { super.init(JobSheetStandInState()) }

    func view() -> FfiJobSheetView {
        with { state in
            FfiJobSheetView(
                job: state.job, needsYou: state.active.filter(\.needsYou).map(\.card),
                running: state.active.filter { !$0.needsYou }.map(\.card), activeTruncated: state.activeTruncated,
                completed: state.completed.map(\.card), pullRequests: state.pullRequests, artifacts: state.artifacts,
                hasMore: state.cursor != nil, isLoading: state.inFlight != nil, loadFailed: state.failed, wantsRefresh: state.wantsRefresh
            )
        }
    }

    func beginRefresh() -> FfiSheetLoad? {
        with { state in
            guard !state.closed else { return nil }
            state.wantsRefresh = state.inFlight != nil
            return state.wantsRefresh ? nil : state.begin(cursor: nil)
        }
    }

    func beginMore() -> FfiSheetLoad? {
        with { state in
            guard state.inFlight == nil, let cursor = state.cursor else { return nil }
            return state.begin(cursor: cursor)
        }
    }

    /// What the core reads of an answer, besides the cards. It refuses the whole answer when one of these is missing.
    private struct Detail: Decodable {
        struct Entry: Decodable {
            struct Chip: Decodable {
                var number: UInt32
                var url, state, title: String
                @MayBeMissing var isDraft: Bool
            }
            var threadId: String
            var pullRequest: Chip
        }
        struct Artifact: Decodable { var artifactId, title, kind: String }

        var job: JobWire
        @MayBeMissing var activeTruncated: Bool
        var completedNextCursor: String?
        var pullRequests: [Entry]
        var artifacts: [Artifact]
    }

    func finishLoadJson(token: UInt64, detailJson: String) -> Bool {
        guard let cards = LiveGoatCoreClientProjections.parseJSONObject(detailJson), let active = cards["activeThreads"] as? [[String: Any]],
              let done = cards["completedThreads"] as? [[String: Any]],
              let detail = try? JSONDecoder().decode(Detail.self, from: Data(detailJson.utf8)) else {
            _ = failLoad(token: token)
            return false
        }
        return with { state in
            guard let load = state.inFlight, load.token == token else { return false }
            state.inFlight = nil
            state.job = detail.job.job
            let page = done.map(JobThreadStandIn.init), next = detail.completedNextCursor
            if load.isWhole {
                state.active = active.map(JobThreadStandIn.init)
                state.activeTruncated = detail.activeTruncated
                state.pullRequests = detail.pullRequests.map(\.pullRequest).map {
                    FfiJobPullRequest(number: $0.number, url: $0.url, state: $0.state, title: $0.title, isDraft: $0.isDraft)
                }
                state.artifacts = detail.artifacts.map { FfiJobArtifact(artifactId: $0.artifactId, title: $0.title, kind: $0.kind) }
                Self.join(page, next: next, to: &state)
            } else {
                for new in page where !state.completed.contains(where: { $0.isSameThread(new) }) { state.completed.append(new) }
                state.cursor = next
            }
            let held = state.active
            state.completed.removeAll { done in held.contains { $0.isSameThread(done) } }
            return true
        }
    }

    func failLoad(token: UInt64) -> Bool {
        with { state in
            guard state.inFlight?.token == token else { return false }
            state.inFlight = nil
            state.failed = true
            return true
        }
    }

    func dismiss() {
        with { state in
            let token = state.nextToken
            state = JobSheetStandInState()
            state.nextToken = token
            state.closed = true
        }
    }

    /// A new first page goes above the loaded pages when the two meet, else the list starts over.
    private static func join(_ page: [JobThreadStandIn], next: String?, to state: inout JobSheetStandInState) {
        let meetsAt = page.reversed().compactMap { new in state.completed.firstIndex { $0.isSameThread(new) } }.first
        let older = meetsAt.map { Array(state.completed[($0 + 1)...]) } ?? []
        let kept = older.filter { held in !page.contains { $0.isSameThread(held) } }
        if kept.isEmpty { state.cursor = next }
        state.completed = page + kept
    }
}
#endif
