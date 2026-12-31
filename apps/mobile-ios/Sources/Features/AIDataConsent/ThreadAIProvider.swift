import Foundation

/// The computer a thread runs on, and the provider that answers in it.
struct ThreadAIProvider: Equatable, Sendable {
    let computerID: String
    let computerName: String?
    let driver: String

    init?(_ thread: ThreadSummary) {
        guard let driver = thread.providerID?.trimmingCharacters(in: .whitespacesAndNewlines), !driver.isEmpty else { return nil }
        self.driver = driver
        computerID = Self.computerID(of: thread)
        computerName = thread.machineName
    }

    /// A thread that came through a hub names the computer it runs on in its id.
    static func computerID(of thread: ThreadSummary) -> String {
        ComposerRemoteThreadIDParser.parse(thread.id).remoteNodeID ?? thread.machineID
    }

    init(computerID: String, driver: String) {
        self.computerID = computerID
        self.driver = driver
        computerName = GoatMachineNameDirectory.shared.name(for: computerID)
    }

    /// The provider of the project's default model, which a routine without a thread uses. Nil when the project has none.
    static func ofProject(_ projectID: String, computerID: String, client: any GoatCoreClientProtocol) async -> ThreadAIProvider? {
        guard let live = await LiveGoatCoreClient.resolveLiveClient(from: client),
              let instance = live.projectDefault(environmentID: computerID, projectID: projectID)?.instanceID else { return nil }
        let driver = live.frames.threadList.mappedDriver(forInstanceID: instance, environmentID: computerID, transportEnvironmentID: computerID)
        return ThreadAIProvider(computerID: computerID, driver: driver ?? instance)
    }

    var recipient: AIDataRecipient { AIDataRecipient(computerID: computerID, computerName: computerName, drivers: [driver]) }

    /// The client behind the app's wrappers, once it is open.
    private static func live(_ client: (any GoatCoreClientProtocol)?) -> LiveGoatCoreClient? {
        var current = client
        while let next = current {
            if let live = next as? LiveGoatCoreClient { return live }
            current = (next as? any GoatCoreClientForwarding)?.readyForwardingTarget
        }
        return nil
    }

    static func isConnected(_ client: any GoatCoreClientProtocol) -> Bool { live(client) != nil }

    /// All agents of the registry share one driver name. Their own id tells them apart, and a thread's card uses that id too.
    static func driver(_ driver: String?, instanceID: String?, computerID: String, client: (any GoatCoreClientProtocol)?) -> String? {
        // Without its model, an account such as "muse-2" still belongs to a driver.
        if let driver, !["acpregistry", "acp"].contains(driver.lowercased()) { return driver }
        guard let instanceID else { return nil }
        return live(client)?.frames.threadList.mappedDriver(
            forInstanceID: instanceID, environmentID: computerID, transportEnvironmentID: computerID
        ) ?? instanceID
    }

    /// From the live thread list, so without a request.
    static func listed(threadID: String, computerID: String?, client: any GoatCoreClientProtocol) async -> ThreadAIProvider? {
        guard let live = await LiveGoatCoreClient.resolveLiveClient(from: client) else { return nil }
        return match(threadID: threadID, computerID: computerID, in: live.frames.liveThreads()).flatMap(ThreadAIProvider.init)
    }

    /// Who to name in a question about a thread that has not loaded, by the rule its composer uses afterwards. The computer is asked for a
    /// moment only, because the person has just tapped Send. Without an answer nobody is named: the thread list knows who answered last,
    /// and that is not always who answers next.
    @MainActor static func named(
        threadID: String, computerID: String?, client: any GoatCoreClientProtocol, within limit: Duration = .seconds(2)
    ) async -> AIDataRecipient? {
        await withCheckedContinuation { continuation in
            let answer = SingleAnswer<AIDataRecipient?> { continuation.resume(returning: $0) }
            let asking = Task { @MainActor in answer(await loaded(threadID: threadID, computerID: computerID, client: client)) }
            Task { @MainActor in
                try? await Task.sleep(for: limit)
                asking.cancel()
                answer(nil)
            }
        }
    }

    @MainActor private static func loaded(threadID: String, computerID: String?, client: any GoatCoreClientProtocol) async -> AIDataRecipient? {
        let node = ComposerRemoteThreadIDParser.parse(threadID).remoteNodeID
        let computer = node ?? HostScopedThreadID.environmentID(from: threadID) ?? computerID
        guard let detail = try? await client.loadThreadDetail(threadID: HostScopedThreadID.rawThreadID(from: threadID), machineID: computer) else { return nil }
        while !Task.isCancelled {
            let recipient = AIDataRecipient(
                computerID: node ?? Self.computerID(of: detail.summary), computerName: detail.summary.machineName,
                models: detail.availableModels, config: detail.composerConfig, threadDriver: detail.summary.providerID, client: client
            )
            if recipient.namesKnownProvider { return recipient }
            // The computer's list of accounts can come after the thread. Only a connected client gets one.
            guard isConnected(client) else { return nil }
            try? await Task.sleep(for: .milliseconds(100))
        }
        return nil
    }

    /// Asks the computer when the list does not have the thread, falling back to thread-specific detail composer config
    /// and hot-shell composer baseline on cold or quiesced lock-screen wakes (fail-closed: never guesses from project defaults).
    static func find(threadID: String, computerID: String?, client: any GoatCoreClientProtocol) async -> ThreadAIProvider? {
        if let listed = await listed(threadID: threadID, computerID: computerID, client: client) { return listed }
        let liveClient = await LiveGoatCoreClient.resolveLiveClient(from: client)
        let parsed = ComposerRemoteThreadIDParser.parse(threadID)
        let rawThreadID = HostScopedThreadID.rawThreadID(from: threadID)
        let computer = parsed.remoteNodeID ?? HostScopedThreadID.environmentID(from: threadID) ?? computerID
        if let liveClient, let computer, !computer.isEmpty {
            let scoped = HostScopedThreadID.format(environmentID: computer, threadID: rawThreadID)
            if let instance = liveClient.frames.threadList.lifecycleRecord(forScopedID: scoped)?.providerInstanceID,
               let resolvedDriver = driver(nil, instanceID: instance, computerID: computer, client: liveClient) {
                return ThreadAIProvider(computerID: computer, driver: resolvedDriver)
            }
        }
        if let detail = try? await client.loadThreadDetail(threadID: rawThreadID, machineID: computer) {
            if let fromSummary = ThreadAIProvider(detail.summary) { return fromSummary }
            let detailComputer = parsed.remoteNodeID ?? Self.computerID(of: detail.summary)
            let resolvedComputer = detailComputer.isEmpty ? (computer ?? "") : detailComputer
            let hasExplicitComposerTarget = detail.composerConfig.providerInstanceID != nil
                || detail.composerConfig.modelID != "default"
            if !resolvedComputer.isEmpty, hasExplicitComposerTarget {
                let model = detail.availableModels.first {
                    $0.id == detail.composerConfig.modelID
                        && (detail.composerConfig.providerInstanceID == nil
                            || $0.providerInstanceID == detail.composerConfig.providerInstanceID)
                }
                if let picked = driver(
                    model?.providerDriver,
                    instanceID: model?.providerInstanceID ?? detail.composerConfig.providerInstanceID,
                    computerID: resolvedComputer,
                    client: liveClient ?? client
                ), !picked.isEmpty {
                    return ThreadAIProvider(computerID: resolvedComputer, driver: picked)
                }
            }
        }
        // Cold/quiesced hot-shell fallback: only use the thread's own persisted composer baseline (never project default).
        if let liveClient {
            let hotShell = liveClient.cachedHotShellSnapshot ?? liveClient.hotShellStore.readSync()
            if let card = matchHotShellCard(threadID: threadID, computerID: computer, in: hotShell?.cards ?? []) {
                let cardComputer = ComposerRemoteThreadIDParser.parse(card.id).remoteNodeID ?? card.environmentID
                if let baseline = liveClient.frames.catalog.composerConfigBaseline(forScopedThread: card.id)?.providerInstanceID,
                   let picked = driver(nil, instanceID: baseline, computerID: cardComputer, client: liveClient),
                   !picked.isEmpty {
                    return ThreadAIProvider(computerID: cardComputer, driver: picked)
                }
            }
        }
        return nil
    }

    private static func matchHotShellCard(
        threadID: String, computerID: String?, in cards: [NativeHotShellCardSummary]
    ) -> NativeHotShellCardSummary? {
        let wanted = ComposerRemoteThreadIDParser.parse(threadID)
        let same = cards.filter { ComposerRemoteThreadIDParser.parse($0.id).rawThreadID == wanted.rawThreadID }
        guard same.count > 1 else { return same.first }
        let computers = [wanted.remoteNodeID, computerID, wanted.scopedEnvironmentID].compactMap(\.self)
        return computers.lazy.compactMap { comp in
            same.first { (ComposerRemoteThreadIDParser.parse($0.id).remoteNodeID ?? $0.environmentID) == comp }
        }.first
    }

    /// The id a notification gives may name the hub. The thread's own id decides, and the computer only between two of the same id.
    static func match(threadID: String, computerID: String?, in threads: [ThreadSummary]) -> ThreadSummary? {
        let wanted = ComposerRemoteThreadIDParser.parse(threadID)
        let same = threads.filter { ComposerRemoteThreadIDParser.parse($0.id).rawThreadID == wanted.rawThreadID }
        guard same.count > 1 else { return same.first }
        let computers = [wanted.remoteNodeID, computerID, wanted.scopedEnvironmentID].compactMap(\.self)
        return computers.lazy.compactMap { computer in same.first { Self.computerID(of: $0) == computer } }.first
    }
}
