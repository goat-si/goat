import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The external job a thread works for, by the paired host that sent the card. That host has the job in its list, also when
/// the thread runs on another machine.
public struct ExternalJobRef: Sendable, Equatable, Hashable, Codable {
    public let environmentID: String
    public let jobID: String

    public init(environmentID: String, jobID: String) { (self.environmentID, self.jobID) = (environmentID, jobID) }
}

/// The ended jobs that a host counts.
struct PastJobsCount: Sendable, Equatable {
    let environmentID: String
    let count: Int
}

/// Where the threads of jobs belong, by the rules of the core. The hosts' jobs are read when a list is built.
struct ExternalJobPlaces: Sendable, Equatable {
    /// Counts the changes of the jobs, so a list built from older jobs is built again.
    var revision: UInt64 = 0
    var jobs: [String: ExternalJobsHandle] = [:]

    static func == (left: Self, right: Self) -> Bool {
        left.revision == right.revision && left.jobs.mapValues(ObjectIdentifier.init) == right.jobs.mapValues(ObjectIdentifier.init)
    }

    /// Whether the thread stands behind a job and has no row of its own.
    func isBehindJob(_ thread: ThreadSummary, lifecycle: ThreadListLifecycle, isOnScreen: Bool) -> Bool {
        guard let job = thread.externalJob, let held = jobs[job.environmentID] else { return false }
        let state = LaunchedThread(thread: thread, lifecycle: lifecycle, sequence: 0, read: nil).core
        // A thread that the person pinned keeps its row, as the one on screen does.
        return held.place(jobId: job.jobID, quiet: !state.running && !state.needsYou, pinned: isOnScreen || thread.isPinned) != .ownRow
    }
}

/// What the list needs to leave out the threads of jobs.
struct JobThreadRows: Sendable, Equatable {
    var places = ExternalJobPlaces()
    /// The thread on screen, when it has a row that it keeps.
    var keptThreadID: String?
}
