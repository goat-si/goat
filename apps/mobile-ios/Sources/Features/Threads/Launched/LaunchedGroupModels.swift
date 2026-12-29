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

/// A group of a coordinator as one paired host counted it.
struct CountedGroup: Sendable, Equatable, Hashable {
    let environmentID: String
    /// The machine the threads run on, as the phone names it.
    let machineID: String
    let group: FfiThreadGroup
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

    /// The same list, also when it counts something else now.
    func isSameList(as other: LaunchedGroupSource) -> Bool {
        environmentID == other.environmentID && nodeID == other.nodeID && kind == other.kind
    }
}

/// What reading a thread needs, noted from the card on screen.
struct ThreadReadTarget: Sendable, Equatable {
    struct Machine: Sendable, Equatable { let nodeID, name: String }

    let scopedID, environmentID, rawThreadID: String
    /// Set when the paired host forwards the call to another machine.
    let machine: Machine?
    var sequence: UInt64
    /// The latest time the host gave for this card.
    let hostTimeMs: Int64?
}

/// A thread in a sheet.
struct LaunchedThread: Sendable, Equatable, Identifiable {
    var thread: ThreadSummary
    var lifecycle: ThreadListLifecycle
    var sequence: UInt64
    /// Nil when its card named no sequence.
    var read: ThreadReadTarget?
    /// The thread list holds it too, so it has the actions of a row there.
    var isListed = false

    var id: String { thread.id }
    var isUnread: Bool { Self.isUnread(thread, lifecycle: lifecycle) }

    /// It neither runs nor needs the person, and there is nothing new in it.
    var isQuiet: Bool {
        let state = core
        return !state.running && !state.needsYou && !state.unread
    }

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
            updatedAtMs: Int64(saturating: (thread.updatedAt?.timeIntervalSince1970 ?? 0) * 1000), cardSeq: sequence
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
    /// Its threads already wait on this phone, so it is sent even after a call before it met a full queue.
    var isWaiting = false
    let send: @Sendable (_ visitedAt: Date?) async throws -> Void
}

/// An active job of an external client, with the host that runs it.
struct ExternalJobItem: Sendable, Equatable, Identifiable {
    let environmentID: String
    let job: FfiExternalJob

    var id: String { "\(environmentID)::\(job.jobId)" }
    var counts: LaunchedGroupCounts { LaunchedGroupCounts(job.counts) }
}

/// A thread that a call for a whole job did not reach.
struct JobReadFailure: Sendable, Equatable {
    let threadID: String
    /// In the words of the host.
    let message: String
}

/// What the sheets and the rows that open them need from a host.
protocol LaunchedGroupsClient: Sendable {
    /// How many finished threads older hosts hold back, by coordinator.
    func launchPageTargets() -> [String: ThreadLaunchPageTarget]
    /// False while the host that lists the threads of this machine is away, or before it said hello.
    func canListThreads(machineID: String) -> Bool
    /// Empty when the host sent every thread already, and while it is not known whether it did.
    func launchedGroupSources(threadID: String, machineID: String) -> [LaunchedGroupSource]
    func loadLaunchedGroupPage(_ source: LaunchedGroupSource, cursor: String?) async throws -> LaunchedGroupPage
    func readTargets(threadIDs: [String]) -> [String: ThreadReadTarget]
    func activeExternalJobs() -> [ExternalJobItem]
    /// Only hosts that have any.
    func pastExternalJobs() -> [PastJobsCount]
    func externalJobPlaces() -> ExternalJobPlaces
    /// `externalJobDetail` of the answer.
    func loadExternalJob(environmentID: String, paramsJSON: String) async throws -> String
    /// `externalJobList` of the answer.
    func loadPastExternalJobs(environmentID: String, paramsJSON: String) async throws -> String
    /// Reads every thread of the job with one call. Threads that were on screen at the tap are read on this phone too.
    /// Those the host could not reach stay unread and come back.
    func markExternalJobRead(environmentID: String, jobID: String, seen: [ThreadReadTarget]) async throws -> [JobReadFailure]
    /// Reads cards that came with a job. They are not added to the thread list.
    func launchedThreads(cards: [String], environmentID: String) -> [LaunchedThread]
}

/// Read calls that end where the cards and counts on screen end, so news that was not drawn yet stays unread.
protocol ThreadReadNotingClient: Sendable {
    /// `sequences` says where each card on screen ended. The newest known sequence stands in only for a card that named none.
    func noteReads(threadIDs: [String], sequences: [String: UInt64], targets: [String: ThreadReadTarget]) -> [ThreadReadRequest]
    /// One call for each machine with unread threads in the group. It covers the threads on that machine.
    func noteGroupReads(_ plan: ThreadGroupReadPlan) -> [ThreadReadRequest]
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
