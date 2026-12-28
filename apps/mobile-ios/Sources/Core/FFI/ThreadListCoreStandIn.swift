#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for the records of thread_list_ffi.rs where the Rust core is not linked, which is only "swift test" on a Mac. The app
// never compiles this part. The planner has no stand-in: tests on a Mac script its answers, and the tests in the Simulator use the
// core's own.

enum FfiMainGroupKind: Sendable, Equatable, Hashable { case project, other, bot, ownerMissing }

struct FfiMainGroup: Sendable, Equatable, Hashable {
    var groupKey: String
    var kind: FfiMainGroupKind
    var projectId, botId, ownerThreadId: String?
    var counts: FfiGroupCounts
    var latestActivityMs: Int64?
    var latestSeq: UInt64
}

struct FfiMainGroups: Sendable, Equatable, Hashable {
    var nodeId: String?
    var isKnown: Bool
    var epoch: String?
    var isStale, hasEveryGroup, hasAllTopLevel: Bool
    var groups: [FfiMainGroup]
}

struct FfiFillGroupId: Sendable, Equatable, Hashable {
    var hostId: String
    var nodeId: String?
    var groupKey: String
}

struct FfiFillGroup: Sendable, Equatable, Hashable {
    var id: FfiFillGroupId
    var machineId: String
    var total: UInt64
    var latestActivityMs: Int64?
    var isOwnerMissing, isStale: Bool
}

struct FfiFillRead: Sendable, Equatable, Hashable { var token: UInt64, id: FfiFillGroupId, projectPageJson: String }
struct FfiFilledGroup: Sendable, Equatable, Hashable { var id: FfiFillGroupId, threadIds: [String] }
struct FfiFillStatus: Sendable, Equatable, Hashable { var isComplete, isLoading, hasFailed, canLoadMore: Bool }
enum FfiFillState: Sendable, Equatable, Hashable { case open, reading, failed, done }
struct FfiFillGroupState: Sendable, Equatable, Hashable { var id: FfiFillGroupId, state: FfiFillState }

protocol FillPlannerHandleProtocol: AnyObject, Sendable {
    func setGroups(groups: [FfiFillGroup], hasEveryRow: Bool)
    func restartHost(hostId: String)
    func restartMachine(hostId: String, nodeId: String?)
    func nextReads() -> [FfiFillRead]
    func finishRead(token: UInt64, threadIds: [String], nextCursor: String?, oldestMs: Int64?) -> FfiFilledGroup?
    func failRead(token: UInt64)
    func loadMore(only: [FfiFillGroupId])
    func retry()
    func status() -> FfiFillStatus
    func groupStates() -> [FfiFillGroupState]
}

enum FfiThreadOrder: Sendable, Equatable, Hashable { case lastActivity, created }
struct FfiOrderedThread: Sendable, Equatable, Hashable { var id: String, createdMs, updatedMs: Int64? }

/// ThreadOrderVectorTests replays the cases that the core and the web share.
func orderThreads(threads: [FfiOrderedThread], order: FfiThreadOrder) -> [UInt32] {
    func time(_ thread: FfiOrderedThread) -> Int64? { order == .created ? thread.createdMs ?? thread.updatedMs : thread.updatedMs }
    return threads.indices.sorted { left, right in
        let (a, b) = (threads[left], threads[right])
        switch (time(a), time(b)) {
        case (nil, nil): return left < right
        case (nil, _): return false
        case (_, nil): return true
        case (let x?, let y?):
            if x != y { return x > y }
            if a.updatedMs != b.updatedMs { return (a.updatedMs ?? .min) > (b.updatedMs ?? .min) }
            return a.id == b.id ? left < right : a.id < b.id
        }
    }.map(UInt32.init)
}
#endif
