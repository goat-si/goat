import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The rows of the main list that page reads keep up to date.
extension LiveGoatCoreClientFrames {
    /// Threads with a row of their own that wait for nobody. The page reads bring them, so a first answer without them says nothing.
    func isQuietMainRow(_ thread: ThreadSummary) -> Bool {
        let isBots = thread.botSession == true || thread.botID != nil
        return groupsAndJobs.markingOwnerGone(thread).isTopLevelRoot && !thread.isArchived && thread.sideChatOfThreadID == nil
            && (!isBots || mainListFills.showsBots) && ![.approval, .input, .working, .waiting].contains(thread.status)
    }

    /// The quiet rows of one machine, whichever computer they came through: its own copy and the one of a hub.
    private func quietMainRows(machineID: String) -> [String: ThreadSummary] {
        let held = lock.withLock { cardsByEnv.values.flatMap { $0.filter { $0.value.summary.machineID == machineID }.map { ($0.key, $0.value.summary) } } }
        return Dictionary(held, uniquingKeysWith: { first, _ in first }).filter { isQuietMainRow($0.value) }
    }

    /// The host's key of the group that a row under no other thread is in (rollups/group.rs).
    static func topLevelGroupKey(_ thread: ThreadSummary) -> String {
        if let botID = thread.botID { return "bot:\(botID)" }
        return thread.projectID.isEmpty ? "other" : "project:\(thread.projectID)"
    }

    /// The host's key of the group that counts this row. Nil when the thread was saved without its place.
    static func mainGroupKey(_ thread: ThreadSummary) -> String? {
        if thread.isOwnerGone { return LiveGroupsAndJobsStore.ownerThreadID(of: thread).map { "thread:\($0)" } }
        if thread.botID != nil || !thread.projectID.isEmpty { return topLevelGroupKey(thread) }
        return thread.place.map { $0.projectID.map { "project:\($0)" } ?? "other" }
    }

    /// The rows that the phone holds of one group.
    func heldMainRows(machineID: String, group: FfiMainGroup) -> Set<String> {
        Set(quietMainRows(machineID: machineID).filter { _, thread in
            guard groupsAndJobs.markingOwnerGone(thread).isOwnerGone else { return Self.topLevelGroupKey(thread) == group.groupKey }
            return group.kind == .ownerMissing && LiveGroupsAndJobsStore.ownerThreadID(of: thread) == group.ownerThreadId
        }.keys)
    }

    /// Saved rows by their group. One that was saved without its place is in no group that a page read could speak for.
    func savedRowsByGroup(_ rows: [ThreadSummary]) -> [String: Set<String>] {
        rows.reduce(into: [:]) { result, thread in
            if groupsAndJobs.markingOwnerGone(thread).isOwnerGone {
                if let owner = LiveGroupsAndJobsStore.ownerThreadID(of: thread) { result["thread:\(owner)", default: []].insert(thread.id) }
            } else if thread.botID != nil {
                result[Self.topLevelGroupKey(thread), default: []].insert(thread.id)
            } else if let place = thread.place {
                result[place.projectID.map { "project:\($0)" } ?? "other", default: []].insert(thread.id)
            }
        }
    }

    /// The machines of the threads that came from these hosts since the app started.
    func heldMachines(where isMeant: (_ hostID: String) -> Bool) -> Set<String> {
        let hosts = lock.withLock { Array(cardsByEnv.keys) }.filter(isMeant)
        return lock.withLock { hosts.reduce(into: Set<String>()) { result, host in cardsByEnv[host]?.values.forEach { result.insert($0.summary.machineID) } } }
    }

    /// Rows whose whole group is gone. A host has no row for an empty group, so no page read says that they went.
    func rowsWithoutGroup(_ report: MainListReport) -> Set<String> {
        let answered = groupsAndJobs.answeredIDs(environmentID: report.hostID)
        return Set(quietMainRows(machineID: report.machineID).filter { id, thread in
            !answered.contains(id) && !groupsAndJobs.markingOwnerGone(thread).isOwnerGone && !report.keys.contains(Self.topLevelGroupKey(thread))
        }.keys)
    }

    /// The quiet rows that stay on screen when the host sends its cards again, because their pages say whether they are still there.
    /// Nothing stays of a linked machine that left (goat2-host-ws cards_remote.rs).
    func rowsToKeep(_ reset: [String: Any], environmentID: String) -> Set<String> {
        let hasLeft = reset["machine"] != nil && reset["reason"] as? String == "thread_missing"
        guard !hasLeft, mainListFills.planner != nil, fleetPages.supportsZeroIdle(for: environmentID) else { return [] }
        let held = lock.withLock { cardsByEnv[environmentID] ?? [:] }
        return Set(held.filter { isQuietMainRow($0.value.summary) }.keys)
    }

    /// Removes rows that their group no longer has, except a pinned, running or open one. The ones that went, by the computer they came
    /// through.
    func dropMainRows(_ missing: Set<String>) -> [String: Set<String>] {
        guard !missing.isEmpty else { return [:] }
        let held = lock.withLock { cardsByEnv.mapValues { cards in missing.compactMap { id in (cards[id]?.summary).map { (id, $0) } } } }
        return held.compactMapValues { rows in
            let gone = rows.filter { id, thread in
                isQuietMainRow(thread) && !thread.isPinned && shouldNotifyCardThreadChanged?(thread.machineID, HostScopedThreadID.rawThreadID(from: id)) != true
            }.map(\.0)
            return gone.isEmpty ? nil : Set(gone)
        }.reduce(into: [:]) { result, entry in
            removeHeldCards(Array(entry.value), environmentID: entry.key)
            result[entry.key] = entry.value
        }
    }

    /// Every group of the main list, of the hosts that send only their active threads first. A machine that is paired and also
    /// linked reports twice. The planner reads its first report, so its own comes first, and one that is away last.
    func mainListGroups(hosts: [String], connected: Set<String>, homeID: String?) -> MainListGroups {
        var result = MainListGroups(), needed = Set<String>()
        var reports: [(rank: Int, hostID: String, machineID: String, isStale: Bool, groups: FfiMainGroups)] = []
        for hostID in hosts {
            // An older host answers with its whole list. A connected one that said nothing yet may miss some, and one that never
            // connected has reported nothing that the list could wait for.
            let hostGroups = groupsAndJobs.mainGroups(environmentID: hostID), hasHello = fleetPages.hasNegotiatedHello(for: hostID)
            // One that went away keeps its last counts, so the list knows that it may miss some.
            guard fleetPages.supportsZeroIdle(for: hostID) || (!hasHello && !hostGroups.isEmpty) else {
                if connected.contains(hostID), !hasHello { needed.insert(hostID) }
                continue
            }
            needed.insert(hostID)
            // Only the home host sends the threads of the machines behind it.
            if homeID == nil || homeID == hostID {
                needed.formUnion(catalog.reachableNodeIDs(behind: hostID).map { catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 })
            }
            let isReady = mainListFills.socketID(for: hostID) != nil
            for groups in hostGroups where groups.isKnown {
                let isStale = groups.isStale || !isReady
                let machineID = groups.nodeId.map { catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 } ?? hostID
                reports.append(((isStale ? 2 : 0) + (groups.nodeId == nil ? 0 : 1), hostID, machineID, isStale, groups))
            }
        }
        for report in reports.enumerated().sorted(by: { ($0.element.rank, $0.offset) < ($1.element.rank, $1.offset) }).map(\.element) {
            result.reported.insert(report.machineID)
            if report.groups.hasEveryGroup, !report.isStale { result.whole.insert(report.machineID) }
            if report.groups.hasAllTopLevel, !report.isStale, !result.topLevel.contains(where: { $0.machineID == report.machineID }) {
                result.topLevel.append(MainListReport(
                    hostID: report.hostID, nodeID: report.groups.nodeId, machineID: report.machineID, keys: Set(report.groups.groups.map(\.groupKey))
                ))
            }
            for group in report.groups.groups where group.kind != .bot || mainListFills.showsBots {
                let id = FfiFillGroupId(hostId: report.hostID, nodeId: report.groups.nodeId, groupKey: group.groupKey)
                result.rows[id] = group
                result.fill.append(FfiFillGroup(
                    id: id, machineId: report.machineID, total: group.counts.total, latestActivityMs: group.latestActivityMs,
                    isOwnerMissing: group.kind == .ownerMissing, isStale: report.isStale
                ))
            }
        }
        result.machines = needed
        result.hasEveryRow = result.hasEveryRow && needed.isSubset(of: result.whole)
        return result
    }
}
