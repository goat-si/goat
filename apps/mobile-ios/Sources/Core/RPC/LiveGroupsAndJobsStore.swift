import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

extension Notification.Name {
    /// `userInfo`: `environmentId` and `jobIds`, the jobs whose open sheet is out of date.
    static let goatLiveExternalJobsDidChange = Notification.Name("si.goat.native.liveExternalJobsDidChange")
}

/// The group counts and external jobs of every paired host, and the pages that open sheets wait for. The rules live in the
/// core's handles. Nothing here is saved.
final class LiveGroupsAndJobsStore: @unchecked Sendable {
    /// Answers to these subscriptions belong to a sheet. Neither this list nor the saved list of the core takes them.
    static let sheetSubIDPrefix = sheetPageSubId(unique: "")

    struct HeldGroup: Sendable, Equatable {
        let environmentID: String
        let ownerScopedID: String
        /// The machine the threads run on, as the phone names it.
        let machineID: String
        let group: FfiThreadGroup
    }

    private struct Host {
        let groups = ThreadGroupsHandle()
        let jobs = ExternalJobsHandle()
        /// Linked machines that sent counts. The core answers for one named machine at a time.
        var nodeIDs: Set<String> = []
        var jobsSocketID: String?
        /// Cards of an answer without a cursor that is still arriving. Nil when none is.
        var answered: Set<String>?
    }

    private struct PageWait {
        let environmentID: String
        let parse: @Sendable ([String: Any]) -> LaunchedThread?
        let finish: @Sendable (Result<LaunchedGroupPage, any Error>) -> Void
        var threads: [LaunchedThread] = []
    }

    private let lock = NSLock()
    private var hosts: [String: Host] = [:]
    private var heldGroups: [HeldGroup] = []
    private var countsByOwner: [String: LaunchedGroupCounts] = [:]
    private var waits: [String: PageWait] = [:]
    /// Counts what can move a thread behind its job or back into the list.
    private var jobsRevision: UInt64 = 0
    private var _onJobsSupported: (@Sendable (_ environmentID: String, _ socketID: String) -> Void)?

    var onJobsSupported: (@Sendable (_ environmentID: String, _ socketID: String) -> Void)? {
        get { lock.withLock { _onJobsSupported } }
        set { lock.withLock { _onJobsSupported = newValue } }
    }

    private func host(_ environmentID: String) -> Host? { lock.withLock { hosts[environmentID] } }

    // MARK: - Group counts

    /// True when the counts changed.
    func applyRollups(_ root: [String: Any], rawJSON: String, environmentID: String, catalog: LiveHostCatalogStore) -> Bool {
        let handle = lock.withLock { () -> ThreadGroupsHandle in
            var host = hosts[environmentID] ?? Host()
            if let nodeID = LiveHostCatalogStore.nonEmpty(root["nodeId"]) { host.nodeIDs.insert(nodeID) }
            hosts[environmentID] = host
            return host.groups
        }
        guard handle.applyFrameJson(frameJson: rawJSON) else { return false }
        refreshGroups(catalog: catalog)
        return true
    }

    /// For a `cards_reset`. Without a machine it drops every count of the host.
    func resetRollups(environmentID: String, nodeID: String?, catalog: LiveHostCatalogStore) {
        guard let host = host(environmentID) else { return }
        if let nodeID { host.groups.clearMachine(nodeId: nodeID) } else { host.groups.clear() }
        lock.withLock { if hosts[environmentID]?.answered != nil { hosts[environmentID]?.answered = [] } }
        refreshGroups(catalog: catalog)
    }

    /// Groups by the ids the phone uses. A machine that is paired itself and also linked to another host reports its groups
    /// twice, and its own report is used.
    func refreshGroups(catalog: LiveHostCatalogStore) {
        let known = lock.withLock { hosts.map { ($0.key, $0.value) } }.sorted { $0.0 < $1.0 }
        guard !known.isEmpty else { return }
        func scoped(_ nodeID: String?, _ environmentID: String) -> String {
            nodeID.map { catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 } ?? environmentID
        }
        var held: [HeldGroup] = [], seen = Set<[String]>()
        for isLinked in [false, true] {
            for (environmentID, host) in known {
                let nodes: [String?] = isLinked ? host.nodeIDs.sorted() : [nil]
                for group in nodes.flatMap({ host.groups.threadGroups(nodeId: $0) }) {
                    let machineID = scoped(group.nodeId, environmentID)
                    guard seen.insert([machineID, group.groupKey]).inserted else { continue }
                    let owner = HostScopedThreadID.format(
                        environmentID: scoped(group.ownerNodeId ?? group.nodeId, environmentID), threadID: group.ownerThreadId
                    )
                    held.append(HeldGroup(environmentID: environmentID, ownerScopedID: owner, machineID: machineID, group: group))
                }
            }
        }
        let counts = held.reduce(into: [String: LaunchedGroupCounts]()) { sums, item in
            sums[item.ownerScopedID] = (sums[item.ownerScopedID] ?? LaunchedGroupCounts()) + LaunchedGroupCounts(item.group.counts)
        }
        lock.withLock { heldGroups = held; countsByOwner = counts }
    }

    func groups(ownedBy scopedID: String) -> [HeldGroup] { lock.withLock { heldGroups.filter { $0.ownerScopedID == scopedID } } }

    /// The same threads, with the hosts' own counts on each coordinator.
    func withGroupCounts(_ threads: [ThreadSummary]) -> [ThreadSummary] {
        let counts = lock.withLock { countsByOwner }
        guard !counts.isEmpty else { return threads }
        return threads.map { thread in
            guard let group = counts[thread.id] else { return thread }
            var children = thread.childCounts
            children.group = group
            return thread.copying(childCounts: children)
        }
    }

    func markReadParams(for held: HeldGroup, machineName: String?) -> String? {
        host(held.environmentID)?.groups.markReadParamsJson(
            nodeId: held.group.nodeId, groupKey: held.group.groupKey, machineName: machineName
        )
    }

    // MARK: - The first answer of a host that sends only active cards

    func beginAnswer(environmentID: String) { lock.withLock { hosts[environmentID, default: Host()].answered = [] } }

    func noteAnswered(_ scopedIDs: @autoclosure () -> [String], environmentID: String) {
        guard lock.withLock({ hosts[environmentID]?.answered != nil }) else { return }
        let ids = scopedIDs()
        lock.withLock { hosts[environmentID]?.answered?.formUnion(ids) }
    }

    /// The cards the answer had, once.
    func endAnswer(environmentID: String) -> Set<String>? {
        lock.withLock {
            defer { hosts[environmentID]?.answered = nil }
            return hosts[environmentID]?.answered
        }
    }

    // MARK: - External jobs

    /// True when the shown jobs changed.
    func updateJobSupport(_ root: [String: Any], environmentID: String, socketID: String) -> Bool {
        let isSupported = root["externalJobs"] as? Bool == true
        let (jobs, hadJobs, asks, handler) = lock.withLock {
            var host = hosts[environmentID] ?? Host()
            let asks = isSupported && host.jobsSocketID != socketID
            host.jobsSocketID = isSupported ? socketID : nil
            hosts[environmentID] = host
            return (host.jobs, !host.jobs.active().isEmpty || host.jobs.pastTotal() > 0, asks, _onJobsSupported)
        }
        let hadSupport = jobs.isSupported()
        jobs.setSupported(supported: isSupported)
        if hadSupport, !isSupported { jobPlacesChanged() }
        if asks { handler?(environmentID, socketID) }
        return hadJobs && !isSupported
    }

    /// Lets the next host status ask again, after a subscription that could not be sent.
    func jobsWereNotAsked(environmentID: String) { lock.withLock { hosts[environmentID]?.jobsSocketID = nil } }

    func applyJobs(rawJSON: String, environmentID: String) -> Bool {
        guard let changed = host(environmentID)?.jobs.applyFrameJson(frameJson: rawJSON) else { return false }
        jobPlacesChanged()
        if !changed.isEmpty {
            NotificationCenter.default.post(
                name: .goatLiveExternalJobsDidChange, object: nil, userInfo: ["environmentId": environmentID, "jobIds": changed]
            )
        }
        return true
    }

    func activeJobs(environmentID: String) -> [ExternalJobItem] {
        (host(environmentID)?.jobs.active() ?? []).map { ExternalJobItem(environmentID: environmentID, job: $0) }
    }

    func pastJobs(environmentID: String) -> PastJobsCount? {
        let count = Int(clamping: host(environmentID)?.jobs.pastTotal() ?? 0)
        return count > 0 ? PastJobsCount(environmentID: environmentID, count: count) : nil
    }

    /// After the change, so that no list built in between passes for a new one.
    private func jobPlacesChanged() { lock.withLock { jobsRevision &+= 1 } }

    func jobPlaces() -> ExternalJobPlaces {
        let (revision, jobs) = lock.withLock { (jobsRevision, hosts.mapValues(\.jobs)) }
        return ExternalJobPlaces(revision: revision, jobs: jobs.filter { $0.value.isSupported() })
    }

    // MARK: - Pages of open sheets

    func waitForPage(
        subID: String, environmentID: String, parse: @escaping @Sendable ([String: Any]) -> LaunchedThread?,
        finish: @escaping @Sendable (Result<LaunchedGroupPage, any Error>) -> Void
    ) {
        lock.withLock { waits[subID] = PageWait(environmentID: environmentID, parse: parse, finish: finish) }
    }

    func failPage(subID: String, _ error: any Error) { lock.withLock { waits.removeValue(forKey: subID) }?.finish(.failure(error)) }

    /// Takes every frame of a sheet's subscription, also one that comes after the sheet closed. The host sends the cards first
    /// and then one `card_page` with the cursor.
    func takeSheetFrame(_ frameType: String, root: [String: Any], environmentID: String) -> Bool {
        guard let subID = root["subId"] as? String, subID.hasPrefix(Self.sheetSubIDPrefix) else { return false }
        switch frameType {
        case "card_changed", "cards_changed":
            guard let parse = lock.withLock({ waits[subID]?.parse }) else { return true }
            let cards = root["cards"] as? [[String: Any]] ?? (root["card"] as? [String: Any]).map { [$0] } ?? []
            let threads = cards.compactMap(parse)
            lock.withLock { waits[subID]?.threads += threads }
        case "card_page":
            guard let wait = lock.withLock({ waits.removeValue(forKey: subID) }) else { return true }
            let page = (root["pages"] as? [[String: Any]])?.first
            wait.finish(.success(LaunchedGroupPage(
                threads: wait.threads, nextCursor: LiveHostCatalogStore.nonEmpty(page?["before"]),
                remaining: LiveHostCatalogStore.intValue(page?["remaining"]) ?? 0
            )))
        case "error":
            let message = LiveHostCatalogStore.nonEmpty(root["message"]) ?? "The computer could not list these threads."
            failPage(subID: subID, GoatCoreError.rpcFailure(message: message))
        default: break
        }
        return true
    }

    // MARK: - Connection

    /// The last counts and jobs stay on screen until the host sends them again.
    func disconnect(environmentID: String) {
        let (jobs, lost) = lock.withLock { () -> (ExternalJobsHandle?, [PageWait]) in
            hosts[environmentID]?.jobsSocketID = nil
            hosts[environmentID]?.answered = nil
            let ids = waits.filter { $0.value.environmentID == environmentID }.map(\.key)
            return (hosts[environmentID]?.jobs, ids.compactMap { waits.removeValue(forKey: $0) })
        }
        jobs?.disconnected()
        jobPlacesChanged()
        lost.forEach { $0.finish(.failure(GoatCoreError.environmentOffline(environmentID: environmentID))) }
    }

    func clearEnvironment(_ environmentID: String) {
        disconnect(environmentID: environmentID)
        lock.withLock {
            hosts.removeValue(forKey: environmentID)
            heldGroups.removeAll { $0.environmentID == environmentID }
            countsByOwner = heldGroups.reduce(into: [:]) { sums, item in
                sums[item.ownerScopedID] = (sums[item.ownerScopedID] ?? LaunchedGroupCounts()) + LaunchedGroupCounts(item.group.counts)
            }
        }
    }
}
