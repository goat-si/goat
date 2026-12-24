import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// How many threads a coordinator started, as its line shows them.
public struct LaunchedGroupCounts: Sendable, Equatable, Hashable, Codable {
    public var total: Int
    public var running: Int
    public var needsYou: Int
    public var unread: Int

    public init(total: Int = 0, running: Int = 0, needsYou: Int = 0, unread: Int = 0) {
        self.total = max(0, total)
        self.running = max(0, running)
        self.needsYou = max(0, needsYou)
        self.unread = max(0, unread)
    }

    init(_ counts: FfiGroupCounts) {
        self.init(
            total: Int(clamping: counts.total), running: Int(clamping: counts.running), needsYou: Int(clamping: counts.needsYou),
            unread: Int(clamping: counts.unread)
        )
    }

    var core: FfiGroupCounts {
        FfiGroupCounts(total: UInt64(total), running: UInt64(running), needsYou: UInt64(needsYou), unread: UInt64(unread))
    }

    /// What the coordinator's row shows of its threads.
    var lift: LaunchLift? { needsYou > 0 ? .input : running > 0 ? .working : unread > 0 ? .unseen : nil }

    static func + (left: LaunchedGroupCounts, right: LaunchedGroupCounts) -> LaunchedGroupCounts {
        LaunchedGroupCounts(
            total: left.total + right.total, running: left.running + right.running, needsYou: left.needsYou + right.needsYou,
            unread: left.unread + right.unread
        )
    }
}

/// One list of a coordinator's threads that a host serves by page. A coordinator has one for each machine its threads run on.
struct LaunchedGroupSource: Sendable, Equatable {
    enum Kind: Sendable, Equatable {
        /// `zero_idle_bootstrap/1`.
        case group(key: String)
        /// `launch_pages/1` and `/2`.
        case children(parentRawID: String)
    }

    /// The paired host that is asked.
    let environmentID: String
    /// The linked machine the threads run on. Nil for the host itself.
    let nodeID: String?
    let includesRemote: Bool
    let kind: Kind
    /// Nil when the host has not said.
    var counts: LaunchedGroupCounts?
}

/// What reading a thread needs, noted from the card on screen.
struct ThreadReadTarget: Sendable, Equatable {
    struct Machine: Sendable, Equatable { let nodeID, name: String }

    let scopedID, environmentID, rawThreadID: String
    /// Set when the paired host forwards the call to another machine.
    let machine: Machine?
    let sequence: UInt64
    /// The latest time the host gave for this card.
    let hostTimeMs: Int64?
}

/// A thread in a sheet.
struct LaunchedThread: Sendable, Equatable, Identifiable {
    var thread: ThreadSummary
    var lifecycle: ThreadListLifecycle
    var sequence: UInt64
    /// Nil for a card this phone already holds, which is looked up at the tap.
    var read: ThreadReadTarget?

    var id: String { thread.id }
    var isUnread: Bool { Self.isUnread(thread, lifecycle: lifecycle) }

    /// An open request is counted as one that needs the person.
    static func isUnread(_ thread: ThreadSummary, lifecycle: ThreadListLifecycle) -> Bool {
        thread.status != .approval && thread.status != .input
            && (thread.unreadCount > 0 || lifecycle.isWoke || lifecycle.isMarkedUnread)
    }

    /// The same thread after the person read it.
    var asRead: LaunchedThread {
        var copy = self
        copy.thread = thread.copying(unreadCount: 0)
        copy.lifecycle.isWoke = false
        copy.lifecycle.isMarkedUnread = false
        return copy
    }

    var core: FfiSheetThread {
        let status = thread.status
        return FfiSheetThread(
            machineId: thread.machineID, threadId: thread.id,
            running: status == .working || status == .waiting || lifecycle.isWorking || (lifecycle.isWaiting && status == .ready),
            needsYou: status == .approval || status == .input || lifecycle.needsInput || lifecycle.hasChildAttention,
            unread: isUnread, archived: thread.isArchived,
            updatedAtMs: Int64((thread.updatedAt?.timeIntervalSince1970 ?? 0) * 1000), cardSeq: sequence
        )
    }
}

struct LaunchedGroupPage: Sendable, Equatable {
    var threads: [LaunchedThread] = []
    /// Nil at the end of the list.
    var nextCursor: String?
    var remaining = 0
}

/// One read call that is ready to send. What it covers was noted at the tap.
struct ThreadReadRequest: Sendable {
    let threadIDs: [String]
    let send: @Sendable (_ visitedAt: Date?) async throws -> Void
}

/// An active job of an external client, with the host that runs it.
struct ExternalJobItem: Sendable, Equatable, Identifiable {
    let environmentID: String
    let job: FfiExternalJob

    var id: String { "\(environmentID)::\(job.jobId)" }
    var counts: LaunchedGroupCounts { LaunchedGroupCounts(job.counts) }
}

/// What the sheets and the rows that open them need from a host.
protocol LaunchedGroupsClient: Sendable {
    /// How many finished threads older hosts hold back, by coordinator.
    func launchPageTargets() -> [String: ThreadLaunchPageTarget]
    /// Empty when the host sent every thread already.
    func launchedGroupSources(threadID: String, machineID: String) -> [LaunchedGroupSource]
    func loadLaunchedGroupPage(_ source: LaunchedGroupSource, cursor: String?) async throws -> LaunchedGroupPage
    func cardSequences(threadIDs: [String]) -> [String: UInt64]
    func activeExternalJobs() -> [ExternalJobItem]
    /// Only hosts that have any.
    func pastExternalJobs() -> [PastJobsCount]
    func externalJobPlaces() -> ExternalJobPlaces
    /// `externalJobDetail` of the answer.
    func loadExternalJob(environmentID: String, paramsJSON: String) async throws -> String
    /// `externalJobList` of the answer.
    func loadPastExternalJobs(environmentID: String, paramsJSON: String) async throws -> String
    /// Reads every thread of the job with one call. Threads that were on screen at the tap are read on this phone too.
    func markExternalJobRead(environmentID: String, jobID: String, seen: [ThreadReadTarget]) async throws
    /// Reads cards that came with a job. They are not added to the thread list.
    func launchedThreads(cards: [String], environmentID: String) -> [LaunchedThread]
}

/// Read calls whose sequence is noted when the person taps, so news that arrives later stays unread.
protocol ThreadReadNotingClient: Sendable {
    func noteReads(threadIDs: [String], targets: [String: ThreadReadTarget]) -> [ThreadReadRequest]
    /// One call for each machine of the group. Nil when the host reads thread by thread.
    func noteGroupReads(threadID: String, machineID: String) -> [ThreadReadRequest]?
}

/// Finds a protocol behind the wrappers of the client, without starting it.
enum ReadyClient {
    static func find<Wanted>(_ client: any GoatCoreClientProtocol, as type: Wanted.Type = Wanted.self) -> Wanted? {
        var current: (any GoatCoreClientProtocol)? = client
        for _ in 0..<6 {
            guard let candidate = current else { return nil }
            if let wanted = candidate as? Wanted { return wanted }
            current = (candidate as? any GoatCoreClientForwarding)?.readyForwardingTarget
        }
        return nil
    }
}
