import Foundation
import Observation

public enum ThreadAgentsState: Equatable {
    case loading, empty, loaded, failed(String)
}

@MainActor @Observable
public final class ThreadAgentsViewModel {
    public let environmentID: String
    public let threadID: String
    private let client: any GoatCoreClientProtocol
    private let stopOperation: @Sendable (String, AgentStopTarget) async throws -> Void
    public var state: ThreadAgentsState = .loading
    public var roster: ThreadAgentRoster?
    public var stopPermission = false
    public var permissionFailure: String?
    public var stoppingAgentIDs: Set<String> = []
    public var stopFailure: String?
    public var stopFailureTitle = agentStopFailureTitle(isWorkflow: false)
    public var retryID = 0

    public init(environmentID: String, threadID: String, client: any GoatCoreClientProtocol,
        stopOperation: (@Sendable (String, AgentStopTarget) async throws -> Void)? = nil) {
        self.environmentID = environmentID
        self.threadID = threadID
        self.client = client
        self.stopOperation = stopOperation ?? { environmentID, target in
            try await client.stopThreadAgent(environmentID: environmentID, target: target)
        }
    }

    public func receive(_ roster: ThreadAgentRoster) {
        self.roster = roster
        state = deriveAgentTurnRoster(runs: roster.runs, agents: roster.agents) == nil ? .empty : .loaded
    }
    public func receiveFailure(_ message: String) { state = .failed(message) }
    public func prepareRetry() { state = .loading; retryID += 1 }
    public func canStop(_ target: AgentStopTarget) -> Bool {
        stopPermission && !stoppingAgentIDs.contains(target.subagentID)
    }

    public func listen() async {
        stopPermission = false
        permissionFailure = nil
        let permissionTask = Task {
            do {
                let allowed = try await client.canStopThreadAgents(environmentID: environmentID)
                if !Task.isCancelled { stopPermission = allowed }
            } catch {
                // Permission cannot be inferred on failure; the stream still shows the roster.
                if !Task.isCancelled {
                    stopPermission = false
                    permissionFailure = error.localizedDescription
                }
            }
        }
        defer { permissionTask.cancel() }
        do {
            for try await value in client.subscribeThreadAgents(environmentID: environmentID, threadID: threadID) {
                if Task.isCancelled { return }
                receive(value)
            }
            if !Task.isCancelled, case .loading = state { receiveFailure(GoatL10n.sourceText("The agents stream ended before a roster arrived.")) }
        } catch {
            if !Task.isCancelled { receiveFailure(error.localizedDescription) }
        }
    }

    public func stop(_ target: AgentStopTarget) async {
        guard canStop(target) else { return }
        let id = target.subagentID
        stoppingAgentIDs.insert(id)
        defer { stoppingAgentIDs.remove(id) }
        do { try await stopOperation(environmentID, target) }
        catch {
            let isWorkflow = if case .workflow = target { true } else { false }
            stopFailureTitle = agentStopFailureTitle(isWorkflow: isWorkflow)
            stopFailure = error.localizedDescription
        }
    }

    /// The recorded work of a provider's own agent; nil for an agent that has a thread to open.
    func transcript(for agent: AgentSnapshot) -> ThreadSubagentTranscriptModel? {
        guard agent.isReadOnlyNative else { return nil }
        let title = agent.title ?? agent.prompt, driver = agent.driver
        // Looked up once: an old agent's item may take several pages to find.
        var known: ThreadSubagentItemRef?
        return ThreadSubagentTranscriptModel(title: title, modelLabel: driver) { [client, environmentID, threadID] in
            let live = try await mobileLiveClient(client)
            if known == nil { known = try await live.subagentItem(environmentID: environmentID, threadID: threadID, subagentID: agent.id) }
            guard let item = known else {
                throw GoatCoreError.rpcFailure(message: ThreadConversationL10n.agentNoActivity(GoatL10n.activeLocale))
            }
            let scoped = HostScopedThreadID.parse(threadID) == nil && !environmentID.isEmpty
                ? HostScopedThreadID.format(environmentID: environmentID, threadID: threadID) : threadID
            return try await live.loadTurnItemRawJSON(threadID: scoped, itemID: item.itemID, runID: item.runID)
        }
    }

    public func row(for agent: AgentSnapshot, now: Date) -> AgentSheetRow {
        let hosts = roster?.hostEnvironments ?? [:]
        var row = resolveAgentSheetRow(agent, environmentID: environmentID, resolveHost: { hosts[$0] },
            nowMs: now.timeIntervalSince1970 * 1000, metadata: roster?.metadataByAgentID[agent.id])
        if !stopPermission { row.stop = nil; row.stopConfirmation = nil }
        return row
    }
}
