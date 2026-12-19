import Foundation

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
