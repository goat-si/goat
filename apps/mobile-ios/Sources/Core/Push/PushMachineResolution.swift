import Foundation

// A push names the machine by its Pen node id (goat2-host-ports push/doorbell.rs), while the app keys a paired machine by
// its environment id and keeps the node id beside it. A machine behind a hub has no pairing; its node id is its key.

extension LiveGoatCoreClient {
    /// The id the app uses for the machine a push names. An unknown id comes back unchanged.
    public func pairedEnvironmentID(forPushMachine id: String) -> String {
        let raw = id.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty else { return raw }
        let paired: String? = lock.withLock {
            if pairedMachines[raw] != nil { return raw }
            return machineOrder.first { pairedMachines[$0]?.nodeID == raw }
        }
        if let paired { return paired }
        guard let transport = frames.catalog.transportEnvironmentID(forLocalNodeID: raw),
              lock.withLock({ pairedMachines[transport] != nil }) else { return raw }
        return transport
    }

    /// The same for callers that cannot wait. While the app's client is not open yet the id stays as it is.
    static func pairedEnvironmentID(forPushMachine id: String, client: any GoatCoreClientProtocol) -> String {
        var current: (any GoatCoreClientProtocol)? = client
        while let next = current {
            if let live = next as? LiveGoatCoreClient { return live.pairedEnvironmentID(forPushMachine: id) }
            current = (next as? any GoatCoreClientForwarding)?.readyForwardingTarget
        }
        return id
    }
}

extension GoatThreadRef {
    func resolvingPushMachine(_ resolve: (String) -> String) -> GoatThreadRef {
        let named = environmentId.isEmpty ? HostScopedThreadID.environmentID(from: threadId) ?? "" : environmentId
        guard !named.isEmpty else { return self }
        let paired = resolve(named)
        guard paired != named else { return self }
        let raw = HostScopedThreadID.environmentID(from: threadId) == named ? HostScopedThreadID.rawThreadID(from: threadId) : threadId
        return GoatThreadRef(environmentId: paired, threadId: HostScopedThreadID.format(environmentID: paired, threadID: raw))
    }
}

extension GoatDeepLink {
    /// The same link with the machine a push named replaced by the paired one.
    func resolvingPushMachine(_ resolve: (String) -> String) -> GoatDeepLink {
        switch self {
        case .detail(let route): return .detail(route.resolvingPushMachine(resolve))
        case .route(let route): return .route(route.resolvingPushMachine(resolve))
        case .settingsPage(let route): return .settingsPage(route.resolvingPushMachine(resolve))
        case .threadPrompt(let ref, let prompt): return .threadPrompt(ref.resolvingPushMachine(resolve), prompt)
        case .tab, .settingsTab, .draft, .promptLink, .shareHandoff: return self
        }
    }

    /// Opening the app's client can take a moment after a cold start, so the link waits for it.
    func resolvingPushMachine(with client: any GoatCoreClientProtocol) async -> GoatDeepLink {
        guard let live = await LiveGoatCoreClient.resolveLiveClient(from: client) else { return self }
        return resolvingPushMachine(live.pairedEnvironmentID(forPushMachine:))
    }
}

extension GoatRoute {
    /// Only the routes a push can name (`GoatDeepLink.fromNotificationUserInfo`).
    fileprivate func resolvingPushMachine(_ resolve: (String) -> String) -> GoatRoute {
        switch self {
        case .thread(.existing(let ref)):
            return .thread(.existing(ref.resolvingPushMachine(resolve)))
        case .threadPullRequests(let ref):
            return .threadPullRequests(ref.resolvingPushMachine(resolve))
        case .goatBot(let botID, let environmentID?):
            return .goatBot(botId: botID, rosterEnvironmentId: resolve(environmentID))
        case .pullRequest(let environmentID, let projectID, let repository, let number, let host, let threadID, let url):
            return .pullRequest(
                environmentId: resolve(environmentID), projectId: projectID, repository: repository, number: number, host: host,
                threadId: threadID.map { GoatThreadRef(environmentId: environmentID, threadId: $0).resolvingPushMachine(resolve).threadId },
                navigationUrl: url
            )
        case .settingsEnvironmentDetail(let environmentID):
            return .settingsEnvironmentDetail(environmentId: resolve(environmentID))
        case .artifactViewer(var params):
            if let environmentID = params["environmentId"] { params.values["environmentId"] = resolve(environmentID) }
            return .artifactViewer(params)
        default:
            return self
        }
    }
}

extension InteractiveNotificationPayload {
    func resolvingPushMachine(_ resolve: (String) -> String) -> InteractiveNotificationPayload {
        let ref = GoatThreadRef(environmentId: environmentID ?? "", threadId: threadID ?? "")
        let resolved = ref.resolvingPushMachine(resolve)
        guard resolved != ref else { return self }
        return InteractiveNotificationPayload(
            environmentID: resolved.environmentId, threadID: threadID == nil ? nil : resolved.threadId,
            requestID: requestID, alertKind: alertKind
        )
    }
}
