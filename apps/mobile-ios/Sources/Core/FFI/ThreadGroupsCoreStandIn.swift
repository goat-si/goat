#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for `thread_groups_ffi.rs` where the Rust core is not linked, which is only `swift test` on a Mac. The app never
// compiles this part. It has the generated names. `ThreadGroupsAndJobsVectorTests` replays the vectors of the Rust tests.

enum FfiGroupSummaryPart: Sendable, Equatable, Hashable {
    case threads(count: UInt64), needsYou(count: UInt64), running(count: UInt64), unread(count: UInt64), job
}

struct FfiGroupCounts: Sendable, Equatable, Hashable { var total, running, needsYou, unread: UInt64 }
enum FfiGroupPageFilter: String, Sendable, Equatable, Hashable { case all, active, completed }
enum FfiGroupFilter: Sendable, Equatable, Hashable { case running, unread, all }

struct FfiThreadGroup: Sendable, Equatable, Hashable {
    var nodeId: String?
    var groupKey, ownerThreadId: String
    var ownerNodeId: String?
    var counts: FfiGroupCounts
    var epoch: String
    var latestSeq: UInt64
    var isStale: Bool
}

struct FfiReadRoute: Sendable, Equatable, Hashable { var hostId: String, nodeId: String? }
struct FfiReadMark: Sendable, Equatable, Hashable {
    var key: String, route: FfiReadRoute, machineName: String?, threadId: String, seq: UInt64
}
struct FfiReadCommand: Sendable, Equatable {
    var token: UInt64, hostId, method: String, isBatch: Bool, paramsJson: String, marks: [FfiReadMark]
}
struct FfiReadOutcome: Sendable, Equatable { var read, refused: [FfiReadMark] }
struct FfiWaitingRead: Sendable, Equatable { var key: String, seq: UInt64 }

protocol ReadQueueHandleProtocol: AnyObject, Sendable {
    func save() -> String
    func note(marks: [FfiReadMark]) -> [String]
    func forget(keys: [String])
    func forgetHost(hostId: String)
    func hostReady(hostId: String, connection: String, takesBatches: Bool, forwardsReads: Bool)
    func hostGone(hostId: String)
    func machineBack(route: FfiReadRoute) -> Bool
    func machineHeard(route: FfiReadRoute, nowMs: UInt64) -> Bool
    func nextCommands() -> [FfiReadCommand]
    func finish(token: UInt64, isBatch: Bool, answerJson: String?, errorCode: String?, nowMs: UInt64) -> FfiReadOutcome
    func routes() -> [FfiReadRoute]
    func waiting() -> [FfiWaitingRead]
}

/// domains/thread_reads/queue.rs.
final class ReadQueueHandle: ReadQueueHandleProtocol, @unchecked Sendable {
    private struct Waiting { var mark: FfiReadMark, sent: (token: UInt64, seq: UInt64)? }
    private struct Host { let connection: String, takesBatches, forwardsReads: Bool }
    private struct Saved: Codable { var version = 1, reads: [Read]; struct Read: Codable { let key, hostID: String, nodeID, name: String?, threadID: String, seq: UInt64 } }

    private let lock = NSRecursiveLock()
    private var held: [String: Waiting] = [:], hosts: [String: Host] = [:], away: [FfiReadRoute: UInt64] = [:]
    private var unbatched: Set<FfiReadRoute> = [], lastToken: UInt64 = 0

    init(saved: String?) {
        let reads = saved.flatMap { try? JSONDecoder().decode(Saved.self, from: Data($0.utf8)) }?.reads ?? []
        _ = note(marks: reads.map {
            FfiReadMark(key: $0.key, route: FfiReadRoute(hostId: $0.hostID, nodeId: $0.nodeID), machineName: $0.name, threadId: $0.threadID, seq: $0.seq)
        })
    }

    func save() -> String {
        let reads = lock.withLock { held.values.map(\.mark) }.map {
            Saved.Read(key: $0.key, hostID: $0.route.hostId, nodeID: $0.route.nodeId, name: $0.machineName, threadID: $0.threadId, seq: $0.seq)
        }
        return (try? JSONEncoder().encode(Saved(reads: reads))).map { String(decoding: $0, as: UTF8.self) } ?? ""
    }

    func note(marks: [FfiReadMark]) -> [String] {
        lock.withLock {
            marks.compactMap { mark in
                if var waiting = held[mark.key] {
                    if waiting.mark.route != mark.route { waiting.sent = nil }
                    let seq = max(waiting.mark.seq, mark.seq)
                    waiting.mark = mark
                    waiting.mark.seq = seq
                    held[mark.key] = waiting
                    return nil
                }
                guard mark.seq > 0, held.count < 5_000 else { return mark.key }
                held[mark.key] = Waiting(mark: mark, sent: nil)
                return nil
            }
        }
    }

    func forget(keys: [String]) { lock.withLock { for key in keys { held[key] = nil } } }

    func forgetHost(hostId: String) {
        lock.withLock {
            hostGone(hostId: hostId)
            held = held.filter { $0.value.mark.route.hostId != hostId }
            startOver(hostId)
        }
    }

    func hostReady(hostId: String, connection: String, takesBatches: Bool, forwardsReads: Bool) {
        lock.withLock {
            if hosts[hostId]?.connection != connection { hostGone(hostId: hostId); startOver(hostId) }
            hosts[hostId] = Host(connection: connection, takesBatches: takesBatches, forwardsReads: forwardsReads)
        }
    }

    private func startOver(_ hostID: String) {
        away = away.filter { $0.key.hostId != hostID }
        unbatched = unbatched.filter { $0.hostId != hostID }
    }

    func hostGone(hostId: String) {
        lock.withLock {
            hosts[hostId] = nil
            for (key, waiting) in held where waiting.mark.route.hostId == hostId { held[key]?.sent = nil }
        }
    }

    func machineBack(route: FfiReadRoute) -> Bool { lock.withLock { away.removeValue(forKey: route) != nil } }
    func machineHeard(route: FfiReadRoute, nowMs: UInt64) -> Bool {
        lock.withLock { away[route].map { nowMs >= $0 + 30_000 } == true && machineBack(route: route) }
    }

    func nextCommands() -> [FfiReadCommand] {
        lock.withLock {
            Dictionary(grouping: held.values, by: \.mark.route).flatMap { route, all -> [FfiReadCommand] in
                guard let host = hosts[route.hostId], away[route] == nil, route.nodeId == nil || host.forwardsReads else { return [] }
                let busy = Set(all.compactMap { $0.sent?.token }).count
                let ready = all.filter { $0.sent == nil }.map(\.mark).sorted { $0.key < $1.key }
                let takesBatches = host.takesBatches && !unbatched.contains(route)
                if takesBatches, busy > 0 || ready.isEmpty { return [] }
                if takesBatches, ready.count > 1 { return [command(route, Array(ready.prefix(500)), isBatch: true)] }
                return ready.prefix(max(0, 4 - busy)).map { command(route, [$0], isBatch: false) }
            }
        }
    }

    private func command(_ route: FfiReadRoute, _ marks: [FfiReadMark], isBatch: Bool) -> FfiReadCommand {
        lastToken += 1
        for mark in marks { held[mark.key]?.sent = (lastToken, mark.seq) }
        let entries = marks.map { ["threadId": $0.threadId, "seq": $0.seq] as [String: Any] }
        var params: [String: Any] = isBatch ? ["entries": entries] : entries[0]
        if let nodeID = route.nodeId { params["machine"] = ["nodeId": nodeID, "name": marks[0].machineName ?? nodeID] }
        let json = (try? JSONSerialization.data(withJSONObject: params)).map { String(decoding: $0, as: UTF8.self) } ?? "{}"
        return FfiReadCommand(
            token: lastToken, hostId: route.hostId, method: isBatch ? "mark_read_many" : "mark_read", isBatch: isBatch, paramsJson: json, marks: marks
        )
    }

    func finish(token: UInt64, isBatch: Bool, answerJson: String?, errorCode: String?, nowMs: UInt64) -> FfiReadOutcome {
        lock.withLock {
            let sent = held.values.filter { $0.sent?.token == token }.map { waiting in
                var mark = waiting.mark
                mark.seq = waiting.sent?.seq ?? mark.seq
                return mark
            }
            for mark in sent { held[mark.key]?.sent = nil }
            let passing = [
                "unavailable", "peer_unreachable", "internal", "unknown_outcome", "outcome_unknown", "resource_exhausted", "deadline_exceeded", "timeout",
            ]
            if answerJson == nil, errorCode.map(passing.contains) ?? true {
                for mark in sent { away[mark.route] = nowMs }
                return FfiReadOutcome(read: [], refused: [])
            }
            if answerJson == nil, isBatch, let errorCode,
               ["failed_precondition", "remote_outdated", "invalid_request", "bad_frame", "remote_unsupported"].contains(errorCode) {
                unbatched.formUnion(sent.map(\.route))
                return FfiReadOutcome(read: [], refused: [])
            }
            for mark in sent where held[mark.key].map({ $0.mark.seq <= mark.seq }) ?? false { held[mark.key] = nil }
            guard let answerJson else { return FfiReadOutcome(read: [], refused: sent) }
            guard isBatch else { return FfiReadOutcome(read: sent, refused: []) }
            let answer = try? JSONSerialization.jsonObject(with: Data(answerJson.utf8)) as? [String: Any]
            guard let failed = (answer?["markReadMany"] as? [String: Any])?["failed"] as? [[String: Any]] else {
                return FfiReadOutcome(read: [], refused: sent)
            }
            let missing = Set(failed.compactMap { $0["threadId"] as? String })
            return FfiReadOutcome(read: sent.filter { !missing.contains($0.threadId) }, refused: sent.filter { missing.contains($0.threadId) })
        }
    }

    func routes() -> [FfiReadRoute] { lock.withLock { Array(Set(held.values.map(\.mark.route))) } }
    func waiting() -> [FfiWaitingRead] { lock.withLock { held.map { FfiWaitingRead(key: $0.key, seq: $0.value.mark.seq) } } }
}

enum FfiPriorityLift: Sendable, Equatable, Hashable { case approval, input, working, unseen }
struct FfiPriorityRow: Sendable, Equatable, Hashable {
    var key: String
    var needsPerson, isRemoteTask, isRunning, isUnread: Bool
    var launchLift: FfiPriorityLift?
    var isSettled: Bool
    var heldSettled: Bool?
    var promptedAtMs: Int64
}
struct FfiPriorityPlace: Sendable, Equatable, Hashable { var row: UInt32, rank: UInt8 }

/// ThreadReadVectorTests replays the cases that every client shares.
func placePriorityRows(rows: [FfiPriorityRow]) -> [FfiPriorityPlace] {
    func rank(_ row: FfiPriorityRow) -> UInt8? {
        let own: UInt8? = row.needsPerson ? 0 : row.isRemoteTask ? nil : row.isRunning ? 1 : row.isUnread ? 2 : nil
        let lifted: UInt8? = row.launchLift.map { $0 == .working ? 1 : $0 == .unseen ? 2 : 0 }
        return [own, lifted].compactMap(\.self).min() ?? (row.heldSettled == row.isSettled ? 2 : nil)
    }
    return rows.enumerated().compactMap { index, row in rank(row).map { (index, $0, row) } }.sorted { left, right in
        if left.1 != right.1 { return left.1 < right.1 }
        if left.2.promptedAtMs != right.2.promptedAtMs { return left.2.promptedAtMs > right.2.promptedAtMs }
        return (left.2.key, left.0) < (right.2.key, right.0)
    }.map { FfiPriorityPlace(row: UInt32($0.0), rank: $0.1) }
}

func threadShowsUnread(cardUnread: Bool, appliedSeq: UInt64, readHere: UInt64?) -> Bool {
    cardUnread && readHere.map { appliedSeq > $0 } ?? true
}

struct FfiSheetThread: Sendable, Equatable, Hashable {
    var machineId, threadId: String
    var running, needsYou, unread, archived: Bool
    var updatedAtMs: Int64
    var cardSeq: UInt64
}

struct FfiSheetThreadKey: Sendable, Equatable, Hashable { var machineId, threadId: String }
struct FfiSheetLoad: Sendable, Equatable, Hashable { var token: UInt64, cursor: String? }

struct FfiGroupSheetView: Sendable, Equatable, Hashable {
    var threads: [FfiSheetThreadKey]
    var loaded, remaining: UInt32
    var hasMore, isLoading, loadFailed: Bool
}

func groupSummaryParts(isJob: Bool, counts: FfiGroupCounts) -> [FfiGroupSummaryPart] {
    guard isJob || counts.total > 0 else { return [] }
    var parts: [FfiGroupSummaryPart] = [.threads(count: counts.total)]
    if counts.needsYou > 0 { parts.append(.needsYou(count: counts.needsYou)) }
    if counts.running > 0 { parts.append(.running(count: counts.running)) }
    if counts.unread > 0 { parts.append(.unread(count: counts.unread)) }
    return isJob ? parts + [.job] : parts
}

func initialCardsPageJson(capabilities: [String]) -> String {
    let announced = Set(capabilities.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) })
    var page: [String: Any] = ["kind": "initial"]
    if announced.contains("zero_idle_bootstrap/1") {
        page["zeroIdleChildren"] = true
        page["initialBudget"] = 35
    } else {
        page["sort"] = "settled"
        if announced.contains("launch_pages/1") {
            page["launchChildren"] = true
            if announced.contains("launch_pages/2") { page["crossMachineLaunchChildren"] = true }
        }
    }
    return LiveGoatCoreClientProjections.encodeJSON(page)
}

func groupPageJson(groupKey: String, nodeId: String?, filter: FfiGroupPageFilter, before: String?) -> String {
    var page: [String: Any] = [
        "kind": "group", "groupKey": groupKey, "filter": filter.rawValue, "limit": 25, "before": before ?? NSNull(),
    ]
    if let nodeId { page["nodeId"] = nodeId }
    return LiveGoatCoreClientProjections.encodeJSON(page)
}

func markGroupReadParamsJson(shown: FfiThreadGroup, machineName: String?) -> String {
    var params: [String: Any] = ["groupKey": shown.groupKey, "untilSeq": shown.latestSeq, "epoch": shown.epoch]
    if let nodeId = shown.nodeId { params["machine"] = ["nodeId": nodeId, "name": machineName ?? nodeId] }
    return LiveGoatCoreClientProjections.encodeJSON(params)
}

func sheetPageSubId(unique: String) -> String { "sheet:" + unique }

/// One lock for each handle, as in the core.
class CoreStandInState<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Value

    init(_ value: Value) { self.value = value }
    func with<Result>(_ body: (inout Value) -> Result) -> Result { lock.withLock { body(&value) } }
}

/// A field that a host may leave out. As in the core, it may not be null.
@propertyWrapper
struct MayBeMissing<Value: Decodable & CoreStandInDefault>: Decodable {
    var wrappedValue = Value.whenMissing

    init() {}
    init(from decoder: any Decoder) throws { wrappedValue = try decoder.singleValueContainer().decode(Value.self) }
}

protocol CoreStandInDefault { static var whenMissing: Self { get } }
extension Bool: CoreStandInDefault { static var whenMissing: Bool { false } }
extension UInt64: CoreStandInDefault { static var whenMissing: UInt64 { 0 } }

extension KeyedDecodingContainer {
    func decode<Value>(_ type: MayBeMissing<Value>.Type, forKey key: Key) throws -> MayBeMissing<Value> {
        contains(key) ? try MayBeMissing(from: superDecoder(forKey: key)) : MayBeMissing()
    }
}

private struct RollupFrame: Decodable {
    struct Row: Decodable {
        var groupKey, kind: String
        var ownerThreadId, ownerNodeId, botId, projectId, latestActivityAt: String?
        @MayBeMissing var ownerMissing: Bool
        var total, running, needsYou, unread, latestSeq: UInt64
    }

    var nodeId: String?
    var epoch: String
    var seq: UInt64
    @MayBeMissing var reset: Bool
    @MayBeMissing var stale: Bool
    @MayBeMissing var groupCount: UInt64
    @MayBeMissing var omittedCount: UInt64
    var rows: [Row]
}

struct ThreadGroupsStandInMachine {
    fileprivate var epoch: String, seq: UInt64, isStale: Bool
    fileprivate var groupCount: UInt64 = 0, omittedCount: UInt64 = 0
    fileprivate var rows: [String: RollupFrame.Row] = [:]
}

final class ThreadGroupsHandle: CoreStandInState<[String?: ThreadGroupsStandInMachine]>, @unchecked Sendable {
    init() { super.init([:]) }

    func applyFrameJson(frameJson: String) -> Bool {
        guard let frame = try? JSONDecoder().decode(RollupFrame.self, from: Data(frameJson.utf8)) else { return false }
        return with { machines in
            var held = machines[frame.nodeId]
            if frame.reset { held = nil }
            else if held == nil || held?.epoch != frame.epoch || held!.seq > frame.seq { return false }
            var next = held ?? ThreadGroupsStandInMachine(epoch: frame.epoch, seq: frame.seq, isStale: false)
            next.seq = frame.seq
            next.isStale = frame.stale
            (next.groupCount, next.omittedCount) = (frame.groupCount, frame.omittedCount)
            for row in frame.rows { next.rows[row.groupKey] = row.total == 0 ? nil : row }
            machines[frame.nodeId] = next
            return true
        }
    }

    func clearMachine(nodeId: String?) { with { $0[nodeId] = nil } }
    func clear() { with { $0.removeAll() } }
    func isKnown(nodeId: String?) -> Bool { with { $0[nodeId] != nil } }

    func allMainGroups() -> [FfiMainGroups] {
        with { machines in machines.keys.sorted { ($0 ?? "") < ($1 ?? "") }.compactMap { node in machines[node].map { Self.mainGroups($0, nodeId: node) } } }
    }

    private static func mainGroups(_ machine: ThreadGroupsStandInMachine, nodeId: String?) -> FfiMainGroups {
        let hasEveryGroup = machine.omittedCount == 0 && UInt64(machine.rows.count) == machine.groupCount
        return FfiMainGroups(
            nodeId: nodeId, isKnown: true, epoch: machine.epoch, isStale: machine.isStale, hasEveryGroup: hasEveryGroup, hasAllTopLevel: hasEveryGroup,
            groups: machine.rows.values.sorted { $0.groupKey < $1.groupKey }.compactMap { row in
                let kinds: [String: FfiMainGroupKind] = ["project": .project, "other": .other, "bot": .bot, "thread": .ownerMissing]
                guard let kind = kinds[row.kind], kind != .ownerMissing || row.ownerMissing else { return nil }
                return FfiMainGroup(
                    groupKey: row.groupKey, kind: kind, projectId: row.projectId, botId: row.botId, ownerThreadId: row.ownerThreadId,
                    counts: FfiGroupCounts(total: row.total, running: row.running, needsYou: row.needsYou, unread: row.unread),
                    latestActivityMs: LiveGoatCoreClientFrames.parseRFC3339Ms(row.latestActivityAt), latestSeq: row.latestSeq
                )
            }
        )
    }

    func threadGroups(nodeId: String?) -> [FfiThreadGroup] {
        with { machines in
            guard let machine = machines[nodeId] else { return [] }
            return machine.rows.values.sorted { $0.groupKey < $1.groupKey }.compactMap { row in
                guard row.kind == "thread", let owner = row.ownerThreadId else { return nil }
                return FfiThreadGroup(
                    nodeId: nodeId, groupKey: row.groupKey, ownerThreadId: owner, ownerNodeId: row.ownerNodeId,
                    counts: FfiGroupCounts(total: row.total, running: row.running, needsYou: row.needsYou, unread: row.unread),
                    epoch: machine.epoch, latestSeq: row.latestSeq, isStale: machine.isStale
                )
            }
        }
    }
}

struct GroupSheetStandInState {
    var threads: [FfiSheetThreadKey: FfiSheetThread] = [:]
    var cursor: String?
    var atEnd = false, failed = false, closed = false
    var remaining: UInt32 = 0
    var nextToken: UInt64 = 0
    var inFlight: UInt64?
    var removedInFlight: Set<FfiSheetThreadKey> = []

    mutating func put(_ thread: FfiSheetThread) {
        let key = FfiSheetThreadKey(machineId: thread.machineId, threadId: thread.threadId)
        if let held = threads[key], held.cardSeq > thread.cardSeq { return }
        threads[key] = thread.archived ? nil : thread
    }

    mutating func take(_ token: UInt64) -> Bool {
        guard inFlight == token else { return false }
        inFlight = nil
        return true
    }
}

final class GroupSheetHandle: CoreStandInState<GroupSheetStandInState>, @unchecked Sendable {
    init() { super.init(GroupSheetStandInState()) }

    private static func rank(_ thread: FfiSheetThread) -> Int {
        thread.needsYou ? 0 : thread.running ? 1 : thread.unread ? 2 : 3
    }

    func view(filter: FfiGroupFilter) -> FfiGroupSheetView {
        with { state in
            let shown = state.threads.values.filter { thread in
                switch filter {
                case .running: Self.rank(thread) <= 1
                case .unread: thread.unread
                case .all: true
                }
            }
            let ordered = shown.sorted {
                (Self.rank($0), $1.updatedAtMs, $0.machineId, $0.threadId) < (Self.rank($1), $0.updatedAtMs, $1.machineId, $1.threadId)
            }
            return FfiGroupSheetView(
                threads: ordered.map { FfiSheetThreadKey(machineId: $0.machineId, threadId: $0.threadId) },
                loaded: UInt32(state.threads.count), remaining: state.remaining, hasMore: !state.closed && !state.atEnd,
                isLoading: state.inFlight != nil, loadFailed: state.failed
            )
        }
    }

    func beginLoad() -> FfiSheetLoad? {
        with { state in
            guard !state.closed, !state.atEnd, state.inFlight == nil else { return nil }
            state.nextToken += 1
            state.inFlight = state.nextToken
            state.failed = false
            return FfiSheetLoad(token: state.nextToken, cursor: state.cursor)
        }
    }

    func finishLoad(token: UInt64, threads: [FfiSheetThread], nextCursor: String?, remaining: UInt32) -> Bool {
        with { state in
            guard state.take(token) else { return false }
            for thread in threads where !state.removedInFlight.contains(.init(machineId: thread.machineId, threadId: thread.threadId)) {
                state.put(thread)
            }
            state.removedInFlight = []
            state.atEnd = nextCursor == nil
            state.cursor = nextCursor
            state.remaining = remaining
            return true
        }
    }

    func failLoad(token: UInt64) -> Bool {
        with { state in
            guard state.take(token) else { return false }
            state.removedInFlight = []
            state.failed = true
            return true
        }
    }

    func upsert(threads: [FfiSheetThread]) {
        with { state in
            guard !state.closed else { return }
            for thread in threads {
                state.removedInFlight.remove(.init(machineId: thread.machineId, threadId: thread.threadId))
                state.put(thread)
            }
        }
    }

    func remove(key: FfiSheetThreadKey) {
        with { state in
            if state.inFlight != nil { state.removedInFlight.insert(key) }
            state.threads[key] = nil
        }
    }

    func dismiss() {
        with { state in
            let token = state.nextToken
            state = GroupSheetStandInState()
            state.nextToken = token
            state.closed = true
        }
    }
}
#endif
