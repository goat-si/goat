import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The groups of the main list as the planner gets them, and whether that is every one.
struct MainListGroups: Sendable {
    var fill: [FfiFillGroup] = []
    var rows: [FfiFillGroupId: FfiMainGroup] = [:]
    /// Machines that reported every group, by the ids the phone uses.
    var whole: Set<String> = []
    /// The reports that hold every group under no thread, with their keys.
    var topLevel: [MainListReport] = []
    var hasEveryRow = true
    /// The machines whose threads come group by group.
    var machines: Set<String> = []
    /// Those of them that named groups, even if not all of them.
    var reported: Set<String> = []
}

/// Which groups one machine has now.
struct MainListReport: Sendable {
    let hostID: String, nodeID: String?, machineID: String, keys: Set<String>
}

/// The one planner of the list, over all paired hosts, and the sockets it fills through. The rules are in the core.
final class LiveMainListFills: @unchecked Sendable {
    let reads = LiveMainListReads()
    private let lock = NSLock()
    /// One update of the planner's groups after the other, so older ones never replace newer ones.
    private let updateLock = NSLock()
    private var _planner: (any FillPlannerHandleProtocol)?
    private var sockets: [String: String] = [:]
    private var groups = MainListGroups()
    private var _showsBots = false
    /// By host, the machines whose rows were compared with their groups since the connection began.
    private var compared: [String: Set<String>] = [:], cleaned: [String: Set<String>] = [:]
    /// Saved rows without a coordinator, of the machines that did not report every group, and the host that reported.
    private var _unreported: [String: (hostID: String, rows: [ThreadSummary])] = [:]
    /// Saved rows by machine and group, looked up once for a connection.
    private var savedRows: [String: [String: Set<String>]] = [:]
    private var isInRound = false, isRoundDue = false

    init() {
        #if canImport(GoatClientCore)
        _planner = FillPlannerHandle()
        #endif
    }

    /// Nil only in a test on a Mac, where the core is not linked.
    var planner: (any FillPlannerHandleProtocol)? {
        get { lock.withLock { _planner } }
        set { lock.withLock { _planner = newValue } }
    }

    /// The setting that lists the threads of bots.
    var showsBots: Bool {
        get { lock.withLock { _showsBots } }
        set { lock.withLock { _showsBots = newValue } }
    }

    func setUnreported(_ rows: [ThreadSummary], machineID: String, hostID: String) { lock.withLock { _unreported[machineID] = (hostID, rows) } }
    func unreported(machineID: String?) -> [ThreadSummary] {
        lock.withLock { machineID.map { _unreported[$0]?.rows ?? [] } ?? _unreported.sorted { $0.key < $1.key }.flatMap(\.value.rows) }
    }

    /// A machine that was removed or left, and what it reported of others.
    func forgetMachine(_ machineID: String) {
        lock.withLock { _unreported = _unreported.filter { $0.key != machineID && $0.value.hostID != machineID } }
    }

    /// The host starts over, so it does not count as read any more.
    func forgetRead(environmentID: String) { lock.withLock { (compared[environmentID], cleaned[environmentID], savedRows) = (nil, nil, [:]) } }

    /// Threads that are gone.
    func forgetUnreported(_ ids: Set<String>) {
        lock.withLock { for key in _unreported.keys { _unreported[key]?.rows.removeAll { ids.contains($0.id) } } }
    }

    /// The saved rows of one group.
    func savedRows(machineID: String, group key: String, load: () -> [String: Set<String>]) -> Set<String> {
        if let known = lock.withLock({ savedRows[machineID] }) { return known[key] ?? [] }
        let rows = load()
        lock.withLock { savedRows[machineID] = rows }
        return rows[key] ?? []
    }

    /// Runs one round at a time. A call during a round, also from inside it, only makes it go around once more. A page that can not be
    /// sent ends at once, so with a dead connection the rounds would otherwise nest once for every group.
    func inRounds(_ round: () -> Void) {
        let starts = lock.withLock { () -> Bool in
            isRoundDue = true
            defer { isInRound = true }
            return !isInRound
        }
        guard starts else { return }
        while lock.withLock({ () -> Bool in
            defer { isRoundDue = false }
            isInRound = isRoundDue
            return isRoundDue
        }) { round() }
    }

    func socketID(for environmentID: String) -> String? { lock.withLock { sockets[environmentID] } }
    func group(_ id: FfiFillGroupId) -> FfiMainGroup? { lock.withLock { groups.rows[id] } }

    func update(_ make: () -> MainListGroups) {
        updateLock.withLock {
            let next = make()
            lock.withLock { groups = next }
            planner?.setGroups(groups: next.fill, hasEveryRow: next.hasEveryRow)
        }
    }

    /// True once for each socket: its first answer is complete, and its groups are read again.
    func open(environmentID: String, socketID: String) -> Bool {
        guard !socketID.isEmpty, let planner, lock.withLock({
            guard sockets[environmentID] != socketID else { return false }
            sockets[environmentID] = socketID
            _unreported = _unreported.filter { $0.value.hostID != environmentID }
            savedRows = [:]
            return true
        }) else { return false }
        reads.forget(.init(hostID: environmentID))
        planner.restartHost(hostId: environmentID)
        // Last, as the machine counted as read until then.
        lock.withLock { (compared[environmentID], cleaned[environmentID]) = (nil, nil) }
        return true
    }

    /// The rows stay. The next connection, or the next answer after a reset, reads every group again.
    func stop(environmentID: String) {
        lock.withLock { _ = sockets.removeValue(forKey: environmentID) }
        // First, so that the reads that end now do not count as failed.
        planner?.restartHost(hostId: environmentID)
        reads.end(.init(hostID: environmentID))
    }

    /// The machines whose rows can be compared with their groups now, each once for a connection.
    func reportsToCompare() -> [MainListReport] {
        lock.withLock {
            groups.topLevel.filter { sockets[$0.hostID] != nil && compared[$0.hostID, default: []].insert($0.machineID).inserted }
        }
    }

    /// The machines whose groups were all read to their end now, each once for a connection, and whether those are all it has.
    func machinesRead() -> [(report: MainListReport, isWhole: Bool)] {
        let reports = lock.withLock { groups.topLevel.filter { sockets[$0.hostID] != nil && cleaned[$0.hostID]?.contains($0.machineID) != true } }
        return reports.filter { report in
            isRead(report.machineID) && lock.withLock { cleaned[report.hostID, default: []].insert(report.machineID).inserted }
        }.map { report in (report, lock.withLock { groups.whole.contains(report.machineID) }) }
    }

    /// Every group that this machine reported is here to its end, and its projects are among them.
    func isRead(_ machineID: String) -> Bool {
        let groups = lock.withLock { self.groups }
        guard let planner, groups.topLevel.contains(where: { $0.machineID == machineID }) else { return false }
        return groupStates(of: machineID, in: groups, planner: planner).allSatisfy { $0.state == .done }
    }

    /// For a reset of one linked machine.
    func restart(environmentID: String, nodeID: String, machineID: String) {
        planner?.restartMachine(hostId: environmentID, nodeId: nodeID)
        reads.end(.init(hostID: environmentID, node: (nodeID, machineID)))
        lock.withLock { (compared[environmentID], cleaned[environmentID], savedRows) = (nil, nil, [:]) }
    }

    /// The machine was read to its end on the connection that is there or was there last.
    func wasRead(_ machineID: String) -> Bool { lock.withLock { cleaned.values.contains { $0.contains(machineID) } } }

    /// How much is here, of one machine or of all.
    func state(machineID: String?) -> MainListFill {
        let (groups, isUsed) = lock.withLock { (self.groups, !sockets.isEmpty) }
        guard let planner, isUsed || !groups.fill.isEmpty else { return MainListFill() }
        let whole = planner.status()
        guard let machineID else {
            return MainListFill(isComplete: whole.isComplete, isLoading: whole.isLoading, hasFailed: whole.hasFailed, canLoadMore: whole.canLoadMore, isUsed: true)
        }
        let states = groupStates(of: machineID, in: groups, planner: planner)
        let isOpen = states.contains { $0.state == .open }
        let isLoading = states.contains { $0.state == .reading } || (isOpen && whole.isLoading)
        let isStale = groups.fill.contains { $0.machineId == machineID && $0.isStale }
        return MainListFill(
            isComplete: groups.whole.contains(machineID) && !isStale && states.allSatisfy { $0.state == .done },
            isLoading: isLoading, hasFailed: states.contains { $0.state == .failed }, canLoadMore: isOpen && !isLoading && !isStale, isUsed: true
        )
    }

    /// Every group with how far it was read, for the list by project.
    func groupFills() -> MainListGroupFills {
        let (groups, isUsed) = lock.withLock { (self.groups, !sockets.isEmpty) }
        guard let planner, isUsed || !groups.fill.isEmpty else { return MainListGroupFills() }
        let states = Dictionary(planner.groupStates().map { ($0.id, $0.state) }, uniquingKeysWith: { first, _ in first })
        return MainListGroupFills(
            groups: groups.fill.compactMap { fill in
                guard let row = groups.rows[fill.id], let state = states[fill.id] else { return nil }
                return .init(id: fill.id, machineID: fill.machineId, row: row, state: state, isStale: fill.isStale)
            },
            machines: groups.machines, topLevel: Set(groups.topLevel.map(\.machineID)), isLoading: planner.status().isLoading
        )
    }

    func loadMore(groups: [FfiFillGroupId]) { if !groups.isEmpty { planner?.loadMore(only: groups) } }

    /// The machines with groups that are not read to their end, and those that named none yet.
    func machinesToRead() -> [String] {
        let groups = lock.withLock { self.groups }
        guard let planner, !groups.machines.isEmpty else { return [] }
        let done = Set(planner.groupStates().filter { $0.state == .done }.map(\.id))
        return Array(Set(groups.fill.filter { !done.contains($0.id) }.map(\.machineId)).union(groups.machines.subtracting(groups.reported)))
    }

    /// The next page of the group with the newest unread threads, or of one machine's groups.
    func loadMore(machineID: String?) {
        guard let planner else { return }
        guard let machineID else { return planner.loadMore(only: []) }
        let open = groupStates(of: machineID, in: lock.withLock { groups }, planner: planner).filter { $0.state == .open }.map(\.id)
        if !open.isEmpty { planner.loadMore(only: open) }
    }

    private func groupStates(of machineID: String, in groups: MainListGroups, planner: any FillPlannerHandleProtocol) -> [FfiFillGroupState] {
        let ids = Set(groups.fill.filter { $0.machineId == machineID }.map(\.id))
        return planner.groupStates().filter { ids.contains($0.id) }
    }
}
