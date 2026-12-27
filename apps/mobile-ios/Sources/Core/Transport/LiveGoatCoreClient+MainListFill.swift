import Foundation

/// The planners of the paired hosts, and the socket each one fills through.
final class LiveMainListFills: @unchecked Sendable {
    let reads = LiveMainListReads()
    private let lock = NSLock()
    private var planners: [String: any MainListFillPlanner] = [:]
    private var sockets: [String: String] = [:]
    private var _makePlanner: (@Sendable (_ environmentID: String) -> (any MainListFillPlanner)?)?

    /// Nil where the core is not linked. The list then shows what the first answer brought.
    var makePlanner: (@Sendable (_ environmentID: String) -> (any MainListFillPlanner)?)? {
        get { lock.withLock { _makePlanner } }
        set { lock.withLock { _makePlanner = newValue } }
    }

    func planner(for environmentID: String) -> (any MainListFillPlanner)? { lock.withLock { planners[environmentID] } }
    func socketID(for environmentID: String) -> String? { lock.withLock { sockets[environmentID] } }

    /// Whether page reads keep the quiet rows of this host up to date.
    func isFilling(_ environmentID: String) -> Bool { makePlanner != nil && planner(for: environmentID) != nil }

    /// The planner to start on this socket, once for each socket.
    func claim(environmentID: String, socketID: String) -> (any MainListFillPlanner)? {
        let make = makePlanner
        guard !socketID.isEmpty, lock.withLock({ sockets[environmentID] != socketID }),
              let planner = planner(for: environmentID) ?? make?(environmentID) else { return nil }
        return lock.withLock {
            guard sockets[environmentID] != socketID else { return nil }
            sockets[environmentID] = socketID
            planners[environmentID] = planner
            return planner
        }
    }

    /// The rows stay. The next connection, or the next answer after a reset, reads every group again.
    func stop(environmentID: String) {
        lock.withLock { _ = sockets.removeValue(forKey: environmentID) }
        reads.disconnect(environmentID: environmentID)
    }

    func clearEnvironment(_ environmentID: String) {
        stop(environmentID: environmentID)
        lock.withLock { _ = planners.removeValue(forKey: environmentID) }
    }
}

/// Fills the main list after the first answer of a host that sends only its active threads: every project's threads and those
/// without a project, page by page in the background.
extension LiveGoatCoreClient {
    static let mainListReadTimeoutNanoseconds: UInt64 = 15_000_000_000

    /// Runs when a first answer is complete.
    func startMainListFill(environmentID: String) {
        guard frames.fleetPages.supportsZeroIdle(for: environmentID),
              let socketID = lock.withLock({ socketIDByEnv[environmentID] }),
              let planner = frames.mainListFills.claim(environmentID: environmentID, socketID: socketID) else { return }
        planner.begin()
        continueMainListFill(environmentID: environmentID)
    }

    /// Also for counts that name a new group.
    func continueMainListFill(environmentID: String) {
        guard let socketID = frames.mainListFills.socketID(for: environmentID), isCurrentSocket(environmentID: environmentID, socketID: socketID),
              let planner = frames.mainListFills.planner(for: environmentID) else { return }
        for read in planner.nextReads() { send(read, planner: planner, environmentID: environmentID, socketID: socketID) }
    }

    /// For Retry.
    func retryMainListFill() {
        for environmentID in lock.withLock({ machineOrder }) {
            guard let planner = frames.mainListFills.planner(for: environmentID) else { continue }
            planner.retry()
            continueMainListFill(environmentID: environmentID)
        }
        notifyWorkspaceChanged()
    }

    func loadMoreOfMainList(machineID: String?) {
        for environmentID in lock.withLock({ machineOrder }) {
            guard let planner = frames.mainListFills.planner(for: environmentID) else { continue }
            planner.more()
            continueMainListFill(environmentID: environmentID)
        }
        notifyWorkspaceChanged()
    }

    /// How much of the main list is here, for one machine or for all.
    func mainListFill(machineID: String?) -> MainListFill {
        let hosts = lock.withLock { machineOrder }
        return hosts.reduce(MainListFill()) { total, environmentID in
            guard let planner = frames.mainListFills.planner(for: environmentID) else { return total }
            guard let machineID, machineID != environmentID else { return total + planner.state(nodeID: nil, isWholeHost: machineID == nil) }
            guard let nodeID = frames.catalog.localNodeID(forTransport: machineID) ?? Optional(machineID) else { return total }
            return total + planner.state(nodeID: nodeID, isWholeHost: false)
        }
    }

    private func send(_ read: MainListRead, planner: any MainListFillPlanner, environmentID: String, socketID: String) {
        let subID = LiveMainListReads.subIDPrefix + UUID().uuidString.lowercased()
        let reads = frames.mainListFills.reads
        let group = LiveMainListReads.groupID(environmentID: environmentID, nodeID: read.nodeID, groupKey: read.groupKey)
        let machineID = read.nodeID.map { frames.catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 } ?? environmentID
        let timeout = Task {
            guard (try? await Task.sleep(nanoseconds: Self.mainListReadTimeoutNanoseconds)) != nil else { return }
            reads.fail(subID: subID, GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The computer did not answer in time.")))
        }
        reads.begin(
            subID: subID, environmentID: environmentID, group: group,
            held: { [frames] in frames.heldMainRows(environmentID: environmentID, machineID: machineID, projectID: read.projectID) },
            finish: { [weak self] result in
                timeout.cancel()
                self?.finish(read, result, planner: planner, group: group, environmentID: environmentID, socketID: socketID, subID: subID)
            }
        )
        let frame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "subscribe_cards", "subId": subID, "after": NSNull(), "includeRemote": read.nodeID != nil,
            "projectPage": LiveGoatCoreClientProjections.parseJSONObject(read.projectPageJSON) ?? [:],
        ])
        do { try bridge.sendRawText(socketID: socketID, text: frame) } catch { reads.fail(subID: subID, error) }
    }

    private func finish(
        _ read: MainListRead, _ result: Result<String, any Error>, planner: any MainListFillPlanner, group: String,
        environmentID: String, socketID: String, subID: String
    ) {
        let reads = frames.mainListFills.reads
        switch result {
        case .success(let page):
            sendFleetPageOneShotUnsubscribe(environmentID: environmentID, socketID: socketID, subID: subID)
            if planner.finish(read.token, cardPageJSON: page) {
                let gone = frames.dropMainRows(reads.missing(group: group), environmentID: environmentID)
                if !gone.isEmpty { removeSavedRows(gone, nodeID: read.nodeID, environmentID: environmentID, socketID: socketID) }
            }
        case .failure(let error):
            planner.fail(read.token)
            reads.forget(group: group)
            GoatCoreLog.warning("A page of the thread list failed env=\(environmentID): \(error)")
        }
        frames.bumpWorkspaceDataRevision()
        notifyWorkspaceChangedCoalesced(urgent: false)
        continueMainListFill(environmentID: environmentID)
    }

    private func removeSavedRows(_ scopedIDs: Set<String>, nodeID: String?, environmentID: String, socketID: String) {
        guard let saved = bridge as? any NativeSavedCardsBridge else { return }
        for id in scopedIDs {
            do {
                try saved.removeSavedCard(
                    threadID: HostScopedThreadID.rawThreadID(from: id), nodeID: nodeID, environmentID: environmentID, socketID: socketID
                )
            } catch { GoatCoreLog.warning("A saved thread could not be removed env=\(environmentID): \(error)") }
        }
    }
}
