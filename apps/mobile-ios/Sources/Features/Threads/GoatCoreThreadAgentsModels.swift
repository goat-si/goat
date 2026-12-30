import Foundation

/// RN ThreadAgentsSheet.tsx:54-75: turn roster, connected hosts, provider labels, and projected workflow groups.
public struct ThreadAgentRoster: Sendable, Equatable {
    public var runs: [AgentRun]
    public var agents: [AgentSnapshot]
    public var hostEnvironments: [String: String]
    public var metadataByAgentID: [String: String]
    public var workflowGroups: [ThreadAgentWorkflowGroup]
    public var failureDetailsByAgentID: [String: String]
    /// Values read by RN's SubagentMetadata and SubagentMemoryAccess for each roster member.
    public var rowDetailsByAgentID: [String: ThreadAgentRowDetails]

    public init(runs: [AgentRun], agents: [AgentSnapshot], hostEnvironments: [String: String], metadataByAgentID: [String: String], workflowGroups: [ThreadAgentWorkflowGroup], failureDetailsByAgentID: [String: String] = [:], rowDetailsByAgentID: [String: ThreadAgentRowDetails] = [:]) {
        self.runs = runs
        self.agents = agents
        self.hostEnvironments = hostEnvironments
        self.metadataByAgentID = metadataByAgentID
        self.workflowGroups = workflowGroups
        self.failureDetailsByAgentID = failureDetailsByAgentID
        self.rowDetailsByAgentID = rowDetailsByAgentID
    }
}

/// Projected workflow members and phases (threadAgentsPresentation.ts:112-176).
public struct ThreadAgentWorkflowGroup: Sendable, Equatable {
    public var workflowID: String
    public var phases: [ThreadAgentWorkflowPhase]
    public init(workflowID: String, phases: [ThreadAgentWorkflowPhase]) {
        self.workflowID = workflowID
        self.phases = phases
    }
}

public struct ThreadAgentWorkflowPhase: Sendable, Equatable, Identifiable {
    public var id: String
    public var title: String
    public var members: [AgentSnapshot]
    public init(id: String, title: String, members: [AgentSnapshot]) {
        self.id = id
        self.title = title
        self.members = members
    }
}

/// Until the core binding serves the turn's agents, every call fails with `coreBindingNotAttached`
/// (RN `ThreadAgentsSheet.tsx:54-75`, `SubagentStopButton.tsx:23-47`).
public extension GoatCoreClientProtocol {
    func subscribeThreadAgents(environmentID: String, threadID: String) -> AsyncThrowingStream<ThreadAgentRoster, any Error> {
        AsyncThrowingStream { continuation in
            continuation.finish(throwing: GoatCoreError.coreBindingNotAttached(operation: "subscribeThreadAgents"))
        }
    }

    func stopThreadAgent(environmentID: String, target: AgentStopTarget) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "stopThreadAgent")
    }

    func canStopThreadAgents(environmentID: String) async throws -> Bool {
        throw GoatCoreError.coreBindingNotAttached(operation: "canStopThreadAgents")
    }
}
