import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Fills the main list after the first answer of a host that sends only its active threads: every project's threads, those
/// without a project and those whose coordinator is gone, page by page in the background.
extension LiveGoatCoreClient {
    static let mainListReadTimeoutNanoseconds: UInt64 = 15_000_000_000

    /// Runs when a first answer is complete.
    func startMainListFill(environmentID: String) {
        if frames.fleetPages.supportsZeroIdle(for: environmentID), let socketID = lock.withLock({ socketIDByEnv[environmentID] }) {
            _ = frames.mainListFills.open(environmentID: environmentID, socketID: socketID)
        }
        continueMainListFill()
    }

    /// Also for counts that name a new group.
    func continueMainListFill() { frames.mainListFills.inRounds { fillMainListOnce() } }

    private func fillMainListOnce() {
        let fills = frames.mainListFills
        guard let planner = fills.planner else { return }
        let (hosts, active, connected) = lock.withLock { (machineOrder, activeMachineID, Set(socketIDByEnv.keys)) }
        let homeID = socketGovernor.currentHomeEnvironmentID ?? active ?? hosts.first
        fills.update { frames.mainListGroups(hosts: hosts, connected: connected, homeID: homeID) }
        for report in fills.reportsToCompare() {
            drop(frames.rowsWithoutGroup(report))
            dropSavedRowsWithoutGroup(report)
        }
        for read in planner.nextReads() { send(read, planner: planner) }
        for (report, isWhole) in fills.machinesRead() { dropUnreadSavedRows(report, isWhole: isWhole) }
    }

    func retryMainListFill() {
        frames.mainListFills.planner?.retry()
        continueMainListFill()
        notifyWorkspaceChanged()
    }

    func loadMoreOfMainList(machineID: String?) {
        frames.mainListFills.loadMore(machineID: machineID)
        continueMainListFill()
        notifyWorkspaceChanged()
    }

    func loadMoreOfMainList(groups: [FfiFillGroupId]) {
        frames.mainListFills.loadMore(groups: groups)
        continueMainListFill()
        notifyWorkspaceChanged()
    }

    func mainListGroupFills() -> MainListGroupFills { frames.mainListFills.groupFills() }

    func mainListFill(machineID: String?) -> MainListFill { frames.mainListFills.state(machineID: machineID) }

    func showBotThreadsInMainList(_ shows: Bool) {
        guard frames.mainListFills.showsBots != shows else { return }
        frames.mainListFills.showsBots = shows
        continueMainListFill()
    }

    private func send(_ read: FfiFillRead, planner: any FillPlannerHandleProtocol) {
        let environmentID = read.id.hostId, reads = frames.mainListFills.reads
        guard let socketID = frames.mainListFills.socketID(for: environmentID), isCurrentSocket(environmentID: environmentID, socketID: socketID),
              let group = frames.mainListFills.group(read.id) else { return planner.failRead(token: read.token) }
        let subID = LiveMainListReads.subIDPrefix + UUID().uuidString.lowercased()
        let machineID = read.id.nodeId.map { frames.catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 } ?? environmentID
        let timeout = Task {
            guard (try? await Task.sleep(nanoseconds: Self.mainListReadTimeoutNanoseconds)) != nil else { return }
            reads.fail(subID: subID, GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The computer did not answer in time.")))
        }
        reads.begin(
            subID: subID, group: read.id,
            held: { frames.heldMainRows(machineID: machineID, group: group).union(savedMainRows(of: group, savedID: read.id.nodeId ?? environmentID)) },
            finish: { [weak self] result in
                timeout.cancel()
                self?.finish(read, result, planner: planner, socketID: socketID, subID: subID)
            }
        )
        let frame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "subscribe_cards", "subId": subID, "after": NSNull(), "includeRemote": read.id.nodeId != nil,
            "projectPage": LiveGoatCoreClientProjections.parseJSONObject(read.projectPageJson) ?? [:],
        ])
        do { try bridge.sendRawText(socketID: socketID, text: frame) } catch { reads.fail(subID: subID, error) }
    }

    private func finish(
        _ read: FfiFillRead, _ result: Result<MainListPage, any Error>, planner: any FillPlannerHandleProtocol, socketID: String, subID: String
    ) {
        let environmentID = read.id.hostId, reads = frames.mainListFills.reads
        switch result {
        case .success(let page):
            sendFleetPageOneShotUnsubscribe(environmentID: environmentID, socketID: socketID, subID: subID)
            if planner.finishRead(token: read.token, threadIds: page.threadIDs, nextCursor: page.nextCursor, oldestMs: page.oldestMs) != nil {
                let missing = reads.missing(from: read.id)
                drop(missing)
                removeSavedRows(missing, savedID: read.id.nodeId ?? environmentID, environmentID: environmentID, socketID: socketID)
            }
        case .failure(let error):
            planner.failRead(token: read.token)
            GoatCoreLog.warning("A page of the thread list failed env=\(environmentID): \(error)")
        }
        frames.bumpWorkspaceDataRevision()
        notifyWorkspaceChangedCoalesced(urgent: false)
        continueMainListFill()
    }

    /// Takes rows out of the list and out of the saved list of every computer that sent them.
    private func drop(_ missing: Set<String>) {
        defer { forgetOnSavedScreen(missing.filter { frames.threadList.lifecycleRecord(forScopedID: $0) == nil }) }
        guard let saved = bridge as? any NativeSavedCardsBridge else { _ = frames.dropMainRows(missing); return }
        for (environmentID, ids) in frames.dropMainRows(missing) {
            let socketID = lock.withLock { socketIDByEnv[environmentID] } ?? ""
            for id in ids {
                let machineID = HostScopedThreadID.environmentID(from: id) ?? environmentID
                let nodeID = machineID == environmentID ? nil : frames.catalog.localNodeID(forTransport: machineID) ?? machineID
                do {
                    try saved.removeSavedCard(threadID: HostScopedThreadID.rawThreadID(from: id), nodeID: nodeID, environmentID: environmentID, socketID: socketID)
                } catch { GoatCoreLog.warning("A saved thread could not be removed env=\(environmentID): \(error)") }
            }
        }
    }

    /// The machine was read, so a saved row that did not come is gone. A host reports at most 500 groups. The threads of a
    /// coordinator beyond that stay, as it says nothing about them.
    private func dropUnreadSavedRows(_ report: MainListReport, isWhole: Bool) {
        let savedID = report.nodeID ?? report.hostID
        frames.mainListFills.setUnreported(
            isWhole ? [] : savedRowsWithoutCoordinator(machineID: savedID), machineID: report.machineID, hostID: report.hostID
        )
        dropUnansweredSavedCards(environmentID: report.hostID, answered: [], machines: [savedID], keeping: isWhole ? .none : .withoutCoordinator)
    }

    /// Whether everything that this machine has is in memory. Only then may its saved threads go. A machine that is away, behind a host
    /// that is, or not answered yet keeps them, also when a few of its threads came already.
    func isAnsweredInFull(_ machineID: String) -> Bool {
        let fills = frames.mainListFills
        guard fills.planner != nil else { return true }
        if fills.isRead(machineID) || fills.wasRead(machineID) { return true }
        let older = olderHostsAnswered()
        return older.contains(machineID) || (!older.isEmpty && frames.heldMachines(where: older.contains).contains(machineID))
    }

    /// Hosts that do not page. Their whole list was in their answer.
    private func olderHostsAnswered() -> Set<String> {
        frames.caughtUpCardEnvironments().filter { frames.fleetPages.hasNegotiatedHello(for: $0) && !frames.fleetPages.supportsZeroIdle(for: $0) }
    }

    /// The machines with saved threads that are not all here yet: paired ones that are on, and linked ones that a host lists or may
    /// still list.
    func machinesNotAnswered() -> Set<String> {
        guard frames.mainListFills.planner != nil else { return [] }
        // Asked once. Machines that come later are among the held ones.
        let saved = lock.withLock { machinesWithSavedCards } ?? {
            let found = Set((bridge.shellSummary()?.machines ?? []).map(\.machineID))
            lock.withLock { machinesWithSavedCards = found }
            return found
        }()
        let overrides = machineStore.currentOverrides()
        let (paired, connected, screen) = lock.withLock {
            (Set(pairedMachines.keys).subtracting(revokedEnvIDs), Set(socketIDByEnv.keys), Set((cachedHotShellSnapshot?.cards ?? []).map(\.environmentID)))
        }
        let waiting = connected.subtracting(olderHostsAnswered())
        let linked = screen.union(saved).union(frames.heldMachines { _ in true })
            .subtracting(paired).filter { frames.catalog.mayList($0, waitingFor: waiting, isOffline: connected.isEmpty) }
        return paired.filter { !overrides.isDisabled($0) }
            .union(linked.map { frames.catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 })
            .filter { !isAnsweredInFull($0) }
    }
}
