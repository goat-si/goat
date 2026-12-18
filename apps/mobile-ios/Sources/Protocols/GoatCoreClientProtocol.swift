import Foundation

/// Strictly typed async protocol seam decoupling SwiftUI views/ViewModels from `M1-INT` UniFFI bindings
/// (`WorkspaceStoreHandle`, `ConnectionSupervisorHandle`, `ThreadSessionHandle`, `ComposerOutboxHandle`)
/// and `M2-A` `GoatMobileKit`.
public protocol GoatCoreClientProtocol: Sendable {
    func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot
    func selectMachine(id: String) async throws -> WorkspaceSnapshot
    func loadThreadDetail(threadID: String) async throws -> ThreadDetailSnapshot
    func sendMessage(threadID: String, text: String) async throws -> ThreadMessageItem
    func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws
    func pairMachine(input: PairingMethodInput) async throws -> MachineSummary
}

/// Honest production default used before `M1-INT` UniFFI + `M2-A` `GoatMobileKit` are linked into the app target.
/// Never fakes success: every operation throws `GoatCoreError.coreBindingNotAttached`.
public struct UnconfiguredGoatCoreClient: GoatCoreClientProtocol {
    public init() {}

    public func loadWorkspaceSnapshot() async throws -> WorkspaceSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadWorkspaceSnapshot")
    }

    public func selectMachine(id: String) async throws -> WorkspaceSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "selectMachine(\(id))")
    }

    public func loadThreadDetail(threadID: String) async throws -> ThreadDetailSnapshot {
        throw GoatCoreError.coreBindingNotAttached(operation: "loadThreadDetail(\(threadID))")
    }

    public func sendMessage(threadID: String, text: String) async throws -> ThreadMessageItem {
        throw GoatCoreError.coreBindingNotAttached(operation: "sendMessage(\(threadID))")
    }

    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "resolveDecision(\(decisionID), \(action.rawValue))")
    }

    public func pairMachine(input: PairingMethodInput) async throws -> MachineSummary {
        throw GoatCoreError.coreBindingNotAttached(operation: "pairMachine")
    }
}
