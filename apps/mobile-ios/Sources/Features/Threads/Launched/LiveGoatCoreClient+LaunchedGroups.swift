import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The threads a coordinator started, by page. Their answers stay in the sheet that asked.
extension LiveGoatCoreClient: LaunchedGroupsClient {
    static let sheetPageTimeoutNanoseconds: UInt64 = 15_000_000_000

    func launchPageTargets() -> [String: ThreadLaunchPageTarget] {
        let hosts = lock.withLock { machineOrder }
        var targets: [String: ThreadLaunchPageTarget] = [:]
        for environmentID in hosts where !frames.fleetPages.supportsZeroIdle(for: environmentID) {
            let isCrossMachine = frames.fleetPages.supportsCrossMachineLaunchPages(for: environmentID)
            for page in frames.fleetPages.launchPages(for: environmentID) {
                guard let parent = page.parentThreadID else { continue }
                let machineID = page.nodeID.map { frames.catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 } ?? environmentID
                let id = HostScopedThreadID.format(environmentID: machineID, threadID: parent)
                // The machine's own answer beats the one of a host it is linked to.
                if targets[id] != nil, machineID != environmentID { continue }
                targets[id] = ThreadLaunchPageTarget(
                    parentID: id, machineID: machineID, beforeCursor: page.before, unsent: page.remaining, hostTotal: page.totalCount,
                    crossMachineLaunchChildren: isCrossMachine
                )
            }
        }
        return targets
    }

    func launchedGroupSources(threadID: String, machineID: String) -> [LaunchedGroupSource] {
        let rawID = HostScopedThreadID.rawThreadID(from: threadID)
        let scoped = HostScopedThreadID.format(environmentID: machineID, threadID: rawID)
        // While a host is away its groups stay. Asking for one fails, which the sheet shows, so the sheet never looks complete.
        let groups = frames.groupsAndJobs.groups(ownedBy: scoped)
        guard groups.isEmpty else {
            return groups.map { held in
                LaunchedGroupSource(
                    environmentID: held.environmentID, nodeID: held.group.nodeId, includesRemote: held.group.nodeId != nil,
                    kind: .group(key: held.group.groupKey), counts: LaunchedGroupCounts(held.group.counts)
                )
            }
        }
        // The machine itself when the phone is connected to it, else the home host, which names it by its node id.
        let (listing, home) = listingHost(of: machineID)
        guard let host = listing, frames.fleetPages.supportsLaunchPages(for: host) else { return [] }
        let nodeID = host == machineID ? nil
            : frames.catalog.localNodeID(forTransport: machineID) ?? lock.withLock { pairedMachines[machineID]?.nodeID } ?? machineID
        return [LaunchedGroupSource(
            environmentID: host, nodeID: nodeID, includesRemote: nodeID != nil || home == nil || home == host,
            kind: .children(parentRawID: rawID)
        )]
    }

    private func listingHost(of machineID: String) -> (listing: String?, home: String?) {
        let home = socketGovernor.currentHomeEnvironmentID ?? lock.withLock { activeMachineID ?? machineOrder.first }
        return (lock.withLock { socketIDByEnv[machineID]?.isEmpty == false } ? machineID : home, home)
    }

    func canListThreads(machineID: String) -> Bool {
        guard let host = listingHost(of: machineID).listing, lock.withLock({ socketIDByEnv[host]?.isEmpty == false }) else { return false }
        return frames.fleetPages.hasNegotiatedHello(for: host)
    }

    func loadLaunchedGroupPage(_ source: LaunchedGroupSource, cursor: String?) async throws -> LaunchedGroupPage {
        // A host that has not said hello on this connection is not asked: it could refuse the request.
        let isOffered = switch source.kind {
        case .group: frames.fleetPages.supportsZeroIdle(for: source.environmentID)
        case .children: frames.fleetPages.supportsLaunchPages(for: source.environmentID)
        }
        guard isOffered else { throw GoatCoreError.environmentOffline(environmentID: source.environmentID) }
        return try await readSheetPage(
            environmentID: source.environmentID, includesRemote: source.includesRemote, projectPage: Self.projectPage(for: source, cursor: cursor)
        )
    }

    /// Asks for one page that does not enter the thread list. `onCard` gets every card as it came.
    func readSheetPage(
        environmentID: String, includesRemote: Bool, projectPage: [String: Any], onCard: (@Sendable ([String: Any]) -> Void)? = nil
    ) async throws -> LaunchedGroupPage {
        guard let socketID = lock.withLock({ socketIDByEnv[environmentID] }), !socketID.isEmpty else {
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
        let subID = sheetPageSubId(unique: UUID().uuidString.lowercased())
        let frame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "subscribe_cards", "subId": subID, "after": NSNull(), "includeRemote": includesRemote, "projectPage": projectPage,
        ])
        let store = frames.groupsAndJobs
        let timeout = Task {
            guard (try? await Task.sleep(nanoseconds: Self.sheetPageTimeoutNanoseconds)) != nil else { return }
            store.failPage(subID: subID, GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The computer did not answer in time.")))
        }
        defer {
            timeout.cancel()
            sendFleetPageOneShotUnsubscribe(environmentID: environmentID, socketID: socketID, subID: subID)
        }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                store.waitForPage(
                    subID: subID, environmentID: environmentID,
                    parse: { [weak self] card in
                        onCard?(card)
                        return self?.launchedThread(card, environmentID: environmentID)
                    },
                    finish: { continuation.resume(with: $0) }
                )
                if Task.isCancelled { return store.failPage(subID: subID, CancellationError()) }
                do { try bridge.sendRawText(socketID: socketID, text: frame) } catch { store.failPage(subID: subID, error) }
            }
        } onCancel: {
            store.failPage(subID: subID, CancellationError())
        }
    }

    private static func projectPage(for source: LaunchedGroupSource, cursor: String?) -> [String: Any] {
        switch source.kind {
        case .group(let key):
            return LiveGoatCoreClientProjections.parseJSONObject(
                groupPageJson(groupKey: key, nodeId: source.nodeID, filter: .all, before: cursor)
            ) ?? [:]
        case .children(let parentRawID):
            var page: [String: Any] = ["kind": "children", "parentThreadId": parentRawID, "before": cursor ?? NSNull()]
            if let nodeID = source.nodeID { page["nodeId"] = nodeID }
            return page
        }
    }

    func readTargets(threadIDs: [String]) -> [String: ThreadReadTarget] {
        threadIDs.reduce(into: [:]) { $0[$1] = heldReadTarget(scopedID: $1) }
    }

    // MARK: - Cards of a sheet

    func launchedThreads(cards: [String], environmentID: String) -> [LaunchedThread] {
        cards.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0) }.compactMap { launchedThread($0, environmentID: environmentID) }
    }

    /// Reads a card with the parser of the thread list. A card the list holds too keeps what the person did on this phone.
    private func launchedThread(_ card: [String: Any], environmentID: String) -> LaunchedThread? {
        let (label, projects, isConnected) = (
            frames.lock.withLock { frames.hostLabelsByEnv[environmentID] }, frames.lock.withLock { frames.projectsByEnv[environmentID] ?? [:] },
            lock.withLock { socketIDByEnv[environmentID] != nil }
        )
        guard let parsed = frames.parseThreadCard(
            card, environmentID: environmentID, defaultEnvName: label ?? machineDisplayName(for: environmentID), projects: projects
        ) else { return nil }
        return LaunchedThread(
            thread: parsed.entry.summary, lifecycle: frames.threadList.lifecycle(of: parsed.lifecycle, scopedID: parsed.key, isConnected: isConnected),
            sequence: parsed.entry.appliedSeq, read: Self.readTarget(parsed.lifecycle, scopedID: parsed.key)
        )
    }

    // MARK: - External jobs

    /// Asks once for each socket. The host sends its active jobs and then every change.
    func subscribeExternalJobs(environmentID: String, socketID: String) {
        let frame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "subscribe_external_jobs", "subId": "external-jobs-\(UUID().uuidString.lowercased())",
        ])
        do { try bridge.sendRawText(socketID: socketID, text: frame) } catch {
            frames.groupsAndJobs.jobsWereNotAsked(environmentID: environmentID)
            GoatCoreLog.warning("subscribe_external_jobs failed env=\(environmentID): \(error)")
        }
    }

    func activeExternalJobs() -> [ExternalJobItem] {
        lock.withLock { machineOrder }.flatMap { frames.groupsAndJobs.activeJobs(environmentID: $0) }
    }

    func pastExternalJobs() -> [PastJobsCount] {
        lock.withLock { machineOrder }.compactMap { frames.groupsAndJobs.pastJobs(environmentID: $0) }
    }

    func externalJobPlaces() -> ExternalJobPlaces { frames.groupsAndJobs.jobPlaces() }

    func loadPastExternalJobs(environmentID: String, paramsJSON: String) async throws -> String {
        try await jobAnswer("externalJobList", to: "external_job_list", environmentID: environmentID, paramsJSON: paramsJSON)
    }

    func loadExternalJob(environmentID: String, paramsJSON: String) async throws -> String {
        try await jobAnswer("externalJobDetail", to: "external_job_detail", environmentID: environmentID, paramsJSON: paramsJSON)
    }

    private func jobAnswer(_ name: String, to method: String, environmentID: String, paramsJSON: String) async throws -> String {
        let answer = try await performCanonicalRPC(
            environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: UUID().uuidString
        )
        guard let detail = LiveGoatCoreClientProjections.parseJSONObject(answer)?[name] as? [String: Any] else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("The computer's answer could not be read."))
        }
        return LiveGoatCoreClientProjections.encodeJSON(detail)
    }
}
