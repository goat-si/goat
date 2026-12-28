import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The saved thread list of the core. The first screen after a launch is built from it while no computer has answered.
protocol NativeSavedCardsBridge: AnyObject, Sendable {
    /// The threads saved for one machine, which is the paired host or a machine linked to it.
    func savedThreadIDs(machineID: String) throws -> [String]
    /// Removes a thread as a `card_removed` of the host does. A save that still waits can not bring it back.
    func removeSavedCard(threadID: String, nodeID: String?, environmentID: String, socketID: String) throws
}

extension NativeShellCardRecord {
    /// Takes what places the row under another one, and its counts, from the saved card.
    mutating func readFold(from card: [String: Any]?) {
        guard let card else { return }
        fold = LiveThreadCardFoldMetadata.parse(from: card) { $0 }
        externalJobID = LiveHostCatalogStore.nonEmpty(card["externalJobId"])
        place = ThreadPlace(card: card)
    }
}

/// Which saved rows stay although an answer did not have them.
enum SavedRowsToKeep { case none, withoutCoordinator, mainList }

extension LiveGoatCoreClient {
    /// Threads that the complete first answer of a host left out are finished. They leave the saved list too, or the next launch
    /// would show them as they were saved for as long as the computer is away. The rows of the main list wait for the page reads, which
    /// say whether they are still there.
    func dropUnansweredSavedCards(environmentID: String, answered: Set<String>, machines: Set<String>, keeping: SavedRowsToKeep) {
        guard let saved = bridge as? any NativeSavedCardsBridge else { return }
        let (socketID, connected) = lock.withLock { (socketIDByEnv[environmentID] ?? "", Set(socketIDByEnv.keys)) }
        // A machine with a connection of its own answers for its threads. One that is only paired is read through this computer.
        for machineID in machines where machineID == environmentID || !connected.contains(machineID) {
            let nodeID = machineID == environmentID ? nil : machineID, shownID = frames.catalog.transportEnvironmentID(forLocalNodeID: machineID) ?? machineID
            do {
                var rows = keeping == .none ? [] : savedRowsWithoutCoordinator(machineID: machineID)
                if keeping == .mainList { rows += savedMainRows(machineID: machineID) }
                let kept = Set(rows.map { HostScopedThreadID.rawThreadID(from: $0.id) })
                for threadID in try saved.savedThreadIDs(machineID: machineID) {
                    let scoped = HostScopedThreadID.format(environmentID: shownID, threadID: threadID)
                    // One that is held now is open, came after the answer, or came from another computer.
                    guard !answered.contains(scoped), !kept.contains(threadID), frames.threadList.lifecycleRecord(forScopedID: scoped) == nil,
                          !isThreadObservedForCardNotifications(environmentID: shownID, rawThreadID: threadID) else { continue }
                    try saved.removeSavedCard(threadID: threadID, nodeID: nodeID, environmentID: environmentID, socketID: socketID)
                }
            } catch {
                GoatCoreLog.warning("The saved threads of \(machineID) could not be cleaned up: \(error)")
            }
        }
    }

    /// The saved first screen keeps the threads of a computer until it was read. Not one that is gone.
    func forgetOnSavedScreen(_ scopedIDs: Set<String>) {
        frames.mainListFills.forgetUnreported(scopedIDs)
        lock.withLock {
            // Low memory took it out of memory. It is read from the disk before it is saved again.
            if cachedHotShellSnapshot == nil { goneFromSavedScreen.formUnion(scopedIDs) }
            cachedHotShellSnapshot?.cards.removeAll { scopedIDs.contains($0.id) }
        }
    }

    private func savedRows(machineID: String) -> [ThreadSummary] {
        savedThreads((try? bridge.queryShellCardsPage(environmentID: machineID, rootOnly: false, limit: 100_000))?.cards ?? [])
    }

    /// The saved quiet rows of one machine.
    private func savedMainRows(machineID: String) -> [ThreadSummary] { savedRows(machineID: machineID).filter(frames.isQuietMainRow) }

    /// The saved rows of a group that no computer sent since the app started. A read of the group to its end says which ones are gone.
    func savedMainRows(of group: FfiMainGroup, savedID: String) -> Set<String> {
        guard bridge is any NativeSavedCardsBridge else { return [] }
        let key = group.kind == .ownerMissing ? "thread:\(group.ownerThreadId ?? "")" : group.groupKey
        return frames.mainListFills.savedRows(machineID: savedID, group: key) { frames.savedRowsByGroup(savedMainRows(machineID: savedID)) }
            .filter { frames.threadList.lifecycleRecord(forScopedID: $0) == nil }
    }

    /// The same as for held rows: nothing is left of a project that the computer does not name any more.
    func dropSavedRowsWithoutGroup(_ report: MainListReport) {
        guard bridge is any NativeSavedCardsBridge else { return }
        let savedID = report.nodeID ?? report.hostID, answered = frames.groupsAndJobs.answeredIDs(environmentID: report.hostID)
        let gone = frames.savedRowsByGroup(savedMainRows(machineID: savedID))
            .filter { !$0.key.hasPrefix("thread:") && !report.keys.contains($0.key) }.reduce(into: Set<String>()) { $0.formUnion($1.value) }
            .filter { !answered.contains($0) && frames.threadList.lifecycleRecord(forScopedID: $0) == nil }
        guard !gone.isEmpty else { return }
        removeSavedRows(gone, savedID: savedID, environmentID: report.hostID, socketID: lock.withLock { socketIDByEnv[report.hostID] } ?? "")
        forgetOnSavedScreen(gone)
    }

    func removeSavedRows(_ missing: Set<String>, savedID: String, environmentID: String, socketID: String) {
        guard !missing.isEmpty, let saved = bridge as? any NativeSavedCardsBridge else { return }
        for id in missing where frames.threadList.lifecycleRecord(forScopedID: id) == nil {
            let machineID = HostScopedThreadID.environmentID(from: id) ?? environmentID, threadID = HostScopedThreadID.rawThreadID(from: id)
            guard !isThreadObservedForCardNotifications(environmentID: machineID, rawThreadID: threadID) else { continue }
            do {
                try saved.removeSavedCard(threadID: threadID, nodeID: savedID == environmentID ? nil : savedID, environmentID: environmentID, socketID: socketID)
            } catch { GoatCoreLog.warning("A saved thread could not be removed env=\(environmentID): \(error)") }
        }
    }

    /// Saved quiet threads whose coordinator is nowhere, neither saved nor held nor counted by the host.
    func savedRowsWithoutCoordinator(machineID: String) -> [ThreadSummary] {
        let rows = savedRows(machineID: machineID)
        let known = Set((rows + frames.liveThreads()).filter { !$0.isArchived }.map(\.id))
        return rows.compactMap { thread in
            guard let owner = LiveGroupsAndJobsStore.ownerThreadID(of: thread) else { return nil }
            let ownerID = HostScopedThreadID.format(environmentID: thread.machineID, threadID: owner)
            guard !known.contains(ownerID), frames.groupsAndJobs.groups(ownedBy: ownerID).isEmpty else { return nil }
            var row = thread
            row.isOwnerGone = true
            return frames.isQuietMainRow(row) ? row : nil
        }
    }

    /// Saved rows of the machines that were not answered in full yet, and those that no computer says anything about.
    func savedRowsToRead(machineFilter: String?, besides shown: [ThreadSummary]) -> [ThreadSummary] {
        let machines = machinesNotAnswered().filter { machineFilter == nil || $0 == machineFilter }
        let answering = Set(frames.liveThreads().map(\.machineID)), nodeIDs = lock.withLock { pairedMachines.mapValues(\.nodeID) }
        let rows = machines.sorted().flatMap { machineID -> [ThreadSummary] in
            // A computer's own threads are saved under its id, and the ones that came through a hub under its node.
            let saved = Set([machineID, nodeIDs[machineID] ?? machineID, frames.catalog.localNodeID(forTransport: machineID) ?? machineID])
                .sorted().flatMap { savedRows(machineID: $0) }
            // What it said to be running or waiting counts only while nothing newer came from it.
            return saved.filter { answering.contains(machineID) ? frames.isQuietMainRow($0) : !$0.isArchived }
        } + frames.mainListFills.unreported(machineID: machineFilter)
        guard !rows.isEmpty else { return [] }
        var seen = Set(shown.map(\.id))
        return rows.filter { seen.insert($0.id).inserted }
    }

    /// Saved cards as rows. The counts of a coordinator's group are on no card, so they come from the first screen that was saved.
    func savedThreads(_ cards: [NativeShellCardRecord]) -> [ThreadSummary] {
        guard !cards.isEmpty else { return [] }
        let (screen, environments) = lock.withLock {
            (cachedHotShellSnapshot, Dictionary(pairedMachines.values.map { ($0.nodeID, $0.environmentID) }, uniquingKeysWith: { first, _ in first }))
        }
        let saved = Dictionary((screen?.cards ?? []).map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        return cards.map { card in
            let thread = LiveGoatCoreClientProjections.projectThreadSummary(
                from: card, machineNameLookup: machineDisplayName(for:), environmentID: { environments[$0] ?? $0 }
            )
            guard let group = saved[thread.id]?.childCounts?.group else { return thread }
            var children = thread.childCounts
            children.group = group
            return thread.copying(childCounts: children)
        }
    }
}
