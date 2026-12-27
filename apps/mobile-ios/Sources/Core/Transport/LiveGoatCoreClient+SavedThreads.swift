import Foundation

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
        let (socketID, paired) = lock.withLock { (socketIDByEnv[environmentID] ?? "", Set(pairedMachines.keys)) }
        // A machine that is paired itself answers for its own threads.
        for machineID in machines where machineID == environmentID || !paired.contains(machineID) {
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
        lock.withLock { cachedHotShellSnapshot?.cards.removeAll { scopedIDs.contains($0.id) } }
    }

    private func savedRows(machineID: String) -> [ThreadSummary] {
        savedThreads((try? bridge.queryShellCardsPage(environmentID: machineID, rootOnly: false, limit: 100_000))?.cards ?? [])
    }

    /// The saved quiet rows of one machine.
    private func savedMainRows(machineID: String) -> [ThreadSummary] { savedRows(machineID: machineID).filter(frames.isQuietMainRow) }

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

    /// Saved rows of the machines that the background fill has not read yet, and those that no computer says anything about.
    func savedRowsToRead(machineFilter: String?, besides shown: [ThreadSummary]) -> [ThreadSummary] {
        let machines = Set(frames.mainListFills.machinesToRead()).filter { machineFilter == nil || $0 == machineFilter }
        let rows = machines.sorted().flatMap { savedMainRows(machineID: $0) } + frames.mainListFills.unreported(machineID: machineFilter)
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
