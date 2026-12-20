import Foundation
import Observation

/// Scoped observable main-actor bridge mirroring active inline decision mutations per `(machine, thread)`
/// scope so concurrent hosts sharing a `decisionID` never prematurely unlock each other while still
/// disabling controls in `ThreadMessageCardView` when called from `ThreadDetailView`'s 5-arg init.
@Observable
@MainActor
internal final class ThreadDecisionInFlightBridge {
    static let shared = ThreadDecisionInFlightBridge()
    private(set) var activeScopesByDecisionID: [String: Set<String>] = [:]

    private init() {}

    func isDecisionInFlight(_ decisionID: String, scopeKey: String? = nil) -> Bool {
        guard let scopes = activeScopesByDecisionID[decisionID], !scopes.isEmpty else {
            return false
        }
        if let scopeKey {
            return scopes.contains(scopeKey)
        }
        return true
    }

    func begin(_ decisionID: String, scopeKey: String) {
        activeScopesByDecisionID[decisionID, default: []].insert(scopeKey)
    }

    func end(_ decisionID: String, scopeKey: String) {
        guard var scopes = activeScopesByDecisionID[decisionID] else { return }
        scopes.remove(scopeKey)
        if scopes.isEmpty {
            activeScopesByDecisionID.removeValue(forKey: decisionID)
        } else {
            activeScopesByDecisionID[decisionID] = scopes
        }
    }

    /// Decisions the host took but whose thread update has not arrived yet, by scope. They stay locked so a lagging
    /// refresh that still lists the request cannot reopen it for a second submit (RN keeps the request in flight until
    /// the projection drops it, `use-selected-thread-requests.ts:465-468`).
    private(set) var awaitingDecisionIDsByScope: [String: Set<String>] = [:]

    func markAwaitingResolution(_ decisionID: String, scopeKey: String) {
        awaitingDecisionIDsByScope[scopeKey, default: []].insert(decisionID)
    }

    func isAwaitingResolution(_ decisionID: String, scopeKey: String) -> Bool {
        awaitingDecisionIDsByScope[scopeKey]?.contains(decisionID) == true
    }

    /// Releases every awaited decision the thread no longer lists as open.
    func releaseResolved(scopeKey: String, stillOpen: Set<String>) {
        guard let awaiting = awaitingDecisionIDsByScope[scopeKey] else { return }
        let remaining = awaiting.intersection(stillOpen)
        awaitingDecisionIDsByScope[scopeKey] = remaining.isEmpty ? nil : remaining
    }
}
