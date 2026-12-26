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

    /// Asks the computer when the list does not have the thread.
    static func find(threadID: String, computerID: String?, client: any GoatCoreClientProtocol) async -> ThreadAIProvider? {
        if let listed = await listed(threadID: threadID, computerID: computerID, client: client) { return listed }
        let computer = HostScopedThreadID.environmentID(from: threadID) ?? computerID
        let detail = try? await client.loadThreadDetail(threadID: HostScopedThreadID.rawThreadID(from: threadID), machineID: computer)
        return detail.flatMap { ThreadAIProvider($0.summary) }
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
