import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

extension Notification.Name {
    /// `userInfo`: `environmentId` and `jobIds`, the jobs whose open sheet is out of date. With `isFirst` it is every job of the host.
    static let goatLiveExternalJobsDidChange = Notification.Name("si.goat.native.liveExternalJobsDidChange")
}

/// The group counts and external jobs of every paired host, and the pages that open sheets wait for. The rules live in the
/// core's handles. Nothing here is saved.
final class LiveGroupsAndJobsStore: @unchecked Sendable {
    /// Answers to these subscriptions belong to a sheet. Neither this list nor the saved list of the core takes them.
    static let sheetSubIDPrefix = sheetPageSubId(unique: "")

    private struct Host {
        let groups = ThreadGroupsHandle()
        let jobs = ExternalJobsHandle()
        /// Linked machines that sent counts. The core answers for one named machine at a time.
        var nodeIDs: Set<String> = []
        var jobsSocketID: String?
        /// The host was asked for its jobs and has not answered yet.
        var awaitsFirstJobs = false
        /// Its counts are from before it went away.
        var isAway = false
        /// Nil when the open request had a cursor.
        var answer: Answer?
    }

    /// The cards a host sent since it was asked for its whole list, and the machines whose part of that list is complete.
    private struct Answer {
        /// Of the request it belongs to, whose end alone completes it. Nil when the core named that one.
        var subID: String?
        var ids: Set<String> = [], complete: Set<String> = []
    }

    private struct Coordinator { var counts = LaunchedGroupCounts(), groups: [CountedGroup] = [] }

    /// The code of a refusal for a linked machine that runs an older GOAT 2. Only an update there helps.
    static let outdatedMachine = "remote_outdated"

    private struct PageWait {
        let environmentID: String
        let parse: @Sendable ([String: Any]) -> LaunchedThread?
        let finish: @Sendable (Result<LaunchedGroupPage, any Error>) -> Void
        var threads: [LaunchedThread] = []
    }

    private let lock = NSLock()
    /// Every host has its own connection. One result after the other, so an older one never replaces a newer one.
    private let refreshLock = NSLock()
    private var hosts: [String: Host] = [:]
    private var listStarts: [String: Int] = [:]
    /// By the scoped id of the thread that started the groups.
    private var coordinators: [String: Coordinator] = [:]
    /// The groups of top-level threads with unread ones, on computers that can be asked.
    private var _unreadProjects: [CountedGroup] = []
    private var waits: [String: PageWait] = [:]
    /// Archived or deleted threads that still have threads under them, by scoped id.
    private var goneOwners: Set<String> = []
    /// Counts what can move a thread behind its job or back into the list.
    private var jobsRevision: UInt64 = 0
    private var _onJobsSupported: (@Sendable (_ environmentID: String, _ socketID: String) -> Void)?
    private var _onAnswerComplete: (@Sendable (_ environmentID: String, _ answered: Set<String>, _ machines: Set<String>) -> Void)?

    var onJobsSupported: (@Sendable (_ environmentID: String, _ socketID: String) -> Void)? {
        get { lock.withLock { _onJobsSupported } }
        set { lock.withLock { _onJobsSupported = newValue } }
    }

    /// Runs once for each machine whose part of the first answer is complete, after its left-out cards left memory.
    var onAnswerComplete: (@Sendable (_ environmentID: String, _ answered: Set<String>, _ machines: Set<String>) -> Void)? {
        get { lock.withLock { _onAnswerComplete } }
        set { lock.withLock { _onAnswerComplete = newValue } }
    }

    private func host(_ environmentID: String) -> Host? { lock.withLock { hosts[environmentID] } }

    // MARK: - Group counts

    /// True when the counts changed.
    func applyRollups(_ root: [String: Any], rawJSON: String, environmentID: String, catalog: LiveHostCatalogStore) -> Bool {
        let (handle, wasAway) = lock.withLock { () -> (ThreadGroupsHandle, Bool) in
            var host = hosts[environmentID] ?? Host()
            let wasAway = host.isAway
            host.isAway = false
            if let nodeID = LiveHostCatalogStore.nonEmpty(root["nodeId"]) { host.nodeIDs.insert(nodeID) }
            hosts[environmentID] = host
            return (host.groups, wasAway)
        }
        guard handle.applyFrameJson(frameJson: rawJSON) || wasAway else { return false }
        refreshGroups(catalog: catalog)
        return true
    }

    /// For a `cards_reset`. Without a machine it drops every count of the host.
    func resetRollups(environmentID: String, nodeID: String?, catalog: LiveHostCatalogStore) {
        guard let host = host(environmentID) else { return }
        if let nodeID { host.groups.clearMachine(nodeId: nodeID) } else { host.groups.clear() }
        let names = nodeID.map { [$0, catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0] }
        lock.withLock {
            guard let answer = hosts[environmentID]?.answer else { return }
            if let names {
                hosts[environmentID]?.answer?.complete.subtract(names)
                hosts[environmentID]?.answer?.ids = answer.ids.filter { !names.contains(HostScopedThreadID.environmentID(from: $0) ?? "") }
            } else { hosts[environmentID]?.answer = Answer(subID: answer.subID) }
        }
        refreshGroups(catalog: catalog)
    }

    /// Groups by the ids the phone uses. A machine that is paired itself and also linked to another host reports its groups
    /// twice. Its own report is used, or the other one while it is away itself.
    func refreshGroups(catalog: LiveHostCatalogStore) {
        refreshLock.withLock {
            let known = lock.withLock { hosts.map { ($0.key, $0.value) } }.sorted { $0.0 < $1.0 }
            func scoped(_ nodeID: String?, _ environmentID: String) -> String {
                nodeID.map { catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 } ?? environmentID
            }
            var found: [String: Coordinator] = [:], seen = Set<[String]>()
            for (isAway, isLinked) in [(false, false), (false, true), (true, false), (true, true)] {
                for (environmentID, host) in known where host.isAway == isAway {
                    let nodes: [String?] = isLinked ? host.nodeIDs.sorted() : [nil]
                    for group in nodes.flatMap({ host.groups.threadGroups(nodeId: $0) }) {
                        let machineID = scoped(group.nodeId, environmentID)
                        guard seen.insert([machineID, group.groupKey]).inserted else { continue }
                        let owner = HostScopedThreadID.format(
                            environmentID: scoped(group.ownerNodeId ?? group.nodeId, environmentID), threadID: group.ownerThreadId
                        )
                        var coordinator = found[owner] ?? Coordinator()
                        coordinator.counts = coordinator.counts + LaunchedGroupCounts(group.counts)
                        coordinator.groups.append(CountedGroup(environmentID: environmentID, machineID: machineID, group: group))
                        found[owner] = coordinator
                    }
                }
            }
            var gone: Set<String> = [], whole: Set<String> = [], projects: [(isLinked: Bool, group: CountedGroup)] = []
            for (environmentID, host) in known {
                for groups in host.groups.allMainGroups() {
                    if !host.isAway, groups.isKnown, !groups.isStale, let epoch = groups.epoch {
                        projects += groups.groups.filter { ($0.kind == .project || $0.kind == .other) && $0.counts.unread > 0 }.map { row in
                            (groups.nodeId != nil, CountedGroup(environmentID: environmentID, machineID: scoped(groups.nodeId, environmentID), group: FfiThreadGroup(
                                nodeId: groups.nodeId, groupKey: row.groupKey, ownerThreadId: "", ownerNodeId: nil, counts: row.counts, epoch: epoch,
                                latestSeq: row.latestSeq, isStale: false
                            )))
                        }
                    }
                    if groups.isKnown, groups.hasEveryGroup { whole.insert(scoped(groups.nodeId, environmentID)) }
                    for group in groups.groups where group.kind == .ownerMissing {
                        guard let owner = group.ownerThreadId else { continue }
                        gone.insert(HostScopedThreadID.format(environmentID: scoped(groups.nodeId, environmentID), threadID: owner))
                    }
                }
            }
            // A reset takes the groups away for a while, and a host reports at most 500. Only its whole report says that no thread
            // is left without this coordinator.
            let before = lock.withLock { goneOwners }
            gone.formUnion(before.filter { found[$0] == nil && !whole.contains(HostScopedThreadID.environmentID(from: $0) ?? "") })
            var named = Set<[String]>()
            let unread = (projects.filter { !$0.isLinked } + projects.filter(\.isLinked)).map(\.group).filter {
                named.insert([$0.machineID, $0.group.groupKey]).inserted
            }
            lock.withLock { (coordinators, goneOwners, _unreadProjects) = (found, gone, unread) }
        }
    }

    func groups(ownedBy scopedID: String) -> [CountedGroup] { lock.withLock { coordinators[scopedID]?.groups ?? [] } }

    var unreadProjects: [CountedGroup] { lock.withLock { _unreadProjects } }

    /// The groups of the main list, of the host itself and of every machine that reported through it.
    func mainGroups(environmentID: String) -> [FfiMainGroups] { host(environmentID)?.groups.allMainGroups() ?? [] }

    /// The thread on the same computer that this one stands under. A subagent and a side chat have no row even when that one is gone.
    static func ownerThreadID(of thread: ThreadSummary) -> String? {
        guard !thread.isHiddenLineageChild else { return nil }
        switch thread.organizedParent {
        case .parent(let id): return HostScopedThreadID.rawThreadID(from: id)
        case .detached: return nil
        case .unspecified:
            guard (thread.parentThreadID ?? "").isEmpty, let origin = thread.launchOrigin, (origin.environmentID ?? "").isEmpty,
                  !origin.threadID.isEmpty else { return nil }
            return HostScopedThreadID.rawThreadID(from: origin.threadID)
        }
    }

    func markingOwnerGone(_ thread: ThreadSummary) -> ThreadSummary {
        let gone = lock.withLock { goneOwners }
        return gone.isEmpty ? thread : Self.marking(thread, gone: gone)
    }

    private static func marking(_ thread: ThreadSummary, gone: Set<String>) -> ThreadSummary {
        guard let owner = ownerThreadID(of: thread), gone.contains(HostScopedThreadID.format(environmentID: thread.machineID, threadID: owner)) else { return thread }
        var thread = thread
        thread.isOwnerGone = true
        return thread
    }

    /// The same threads, with the hosts' own counts on each coordinator, and a row for those whose coordinator is gone.
    func withGroupCounts(_ threads: [ThreadSummary]) -> [ThreadSummary] {
        let (coordinators, gone) = lock.withLock { (self.coordinators, goneOwners) }
        guard !coordinators.isEmpty || !gone.isEmpty else { return threads }
        return threads.map { thread in
            let thread = gone.isEmpty ? thread : Self.marking(thread, gone: gone)
            guard let coordinator = coordinators[thread.id] else { return thread }
            var children = thread.childCounts
            children.group = coordinator.counts
            children.counted = coordinator.groups
            return thread.copying(childCounts: children)
        }
    }

    // MARK: - The first answer of a host that sends only active cards

    /// With the ID of its request an answer begins once, however often this is called.
    func beginAnswer(environmentID: String, subID: String? = nil) {
        lock.withLock {
            if let subID, hosts[environmentID]?.answer?.subID == subID { return }
            hosts[environmentID, default: Host()].answer = Answer(subID: subID)
            listStarts[environmentID, default: 0] += 1
        }
    }

    /// How often the host started its list over. Then it holds back idle threads that were read before.
    func listVersion(of environmentID: String) -> Int { lock.withLock { listStarts[environmentID] ?? 0 } }

    func noteListReset(environmentID: String) { lock.withLock { listStarts[environmentID, default: 0] += 1 } }

    func noteAnswered(_ scopedIDs: @autoclosure () -> [String], environmentID: String) {
        guard let complete = lock.withLock({ hosts[environmentID]?.answer?.complete }) else { return }
        let ids = scopedIDs().filter { !complete.contains(HostScopedThreadID.environmentID(from: $0) ?? environmentID) }
        guard !ids.isEmpty else { return }
        lock.withLock { hosts[environmentID]?.answer?.ids.formUnion(ids) }
    }

    /// The cards that came since the host was asked for its list.
    func answeredIDs(environmentID: String) -> Set<String> { lock.withLock { hosts[environmentID]?.answer?.ids ?? [] } }

    /// The cards the answer had so far, and which of these machines are complete only now. Nil when none is.
    func completeAnswer(environmentID: String, machines: Set<String>, subID: String?) -> (ids: Set<String>, machines: Set<String>)? {
        lock.withLock {
            guard let answer = hosts[environmentID]?.answer, answer.subID == nil || subID == nil || answer.subID == subID else { return nil }
            let now = machines.subtracting(answer.complete)
            guard !now.isEmpty else { return nil }
            hosts[environmentID]?.answer?.complete.formUnion(now)
            return (answer.ids, now)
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
            if asks { host.awaitsFirstJobs = true }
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
        // The first frame says nothing about what changed before it, so everything that is open has to load again.
        let isFirst = lock.withLock { () -> Bool in
            defer { hosts[environmentID]?.awaitsFirstJobs = false }
            return hosts[environmentID]?.awaitsFirstJobs ?? false
        }
        jobPlacesChanged()
        if isFirst || !changed.isEmpty {
            NotificationCenter.default.post(
                name: .goatLiveExternalJobsDidChange, object: nil,
                userInfo: ["environmentId": environmentID, "jobIds": changed, "isFirst": isFirst]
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
            let message = LiveHostCatalogStore.nonEmpty(root["message"]) ?? GoatL10n.sourceText("The computer could not list these threads.")
            let isOutdated = root["code"] as? String == Self.outdatedMachine
            failPage(subID: subID, isOutdated ? LiveStructuredRPCError(reason: Self.outdatedMachine, message: message) : GoatCoreError.rpcFailure(message: message))
        default: break
        }
        return true
    }

    // MARK: - Connection

    /// The last counts and jobs stay on screen until the host sends them again.
    func disconnect(environmentID: String, catalog: LiveHostCatalogStore) {
        let (jobs, lost) = lock.withLock { () -> (ExternalJobsHandle?, [PageWait]) in
            hosts[environmentID]?.jobsSocketID = nil
            hosts[environmentID]?.answer = nil
            hosts[environmentID]?.isAway = true
            let ids = waits.filter { $0.value.environmentID == environmentID }.map(\.key)
            return (hosts[environmentID]?.jobs, ids.compactMap { waits.removeValue(forKey: $0) })
        }
        refreshGroups(catalog: catalog)
        jobs?.disconnected()
        jobPlacesChanged()
        lost.forEach { $0.finish(.failure(GoatCoreError.environmentOffline(environmentID: environmentID))) }
    }

    func clearEnvironment(_ environmentID: String, catalog: LiveHostCatalogStore) {
        disconnect(environmentID: environmentID, catalog: catalog)
        lock.withLock { _ = hosts.removeValue(forKey: environmentID) }
        refreshGroups(catalog: catalog)
    }
}
