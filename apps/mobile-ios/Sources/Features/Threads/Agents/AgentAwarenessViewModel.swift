import Foundation
import Observation

@MainActor
@Observable
public final class AgentAwarenessViewModel {
    public let environmentID: String
    private let resolveHost: (String) -> String?
    private let onStop: (AgentStopTarget) -> Void
    private let onOpenThread: (AgentOpenTarget) -> Void

    public var draftText = ""
    public var cursorUTF16 = 0
    public var candidates: [ComposerTriggerCandidate] = []
    public var runs: [AgentRun] = []
    public var agents: [AgentSnapshot] = []
    public var turnStop: (label: String, disabled: Bool)?
    public var agentsSheetPresented = false
    public var launchExpanded: Set<String> = []
    public var launchLimits: [String: Int] = [:]
    public var pendingStop: (agent: AgentSnapshot, target: AgentStopTarget, confirmation: AgentStopConfirmation)?
    public var stoppingAgentIDs: Set<String> = []
    public var lastCommand: String?
    public var nowMs: Double
    public var metadataByID: [String: String] = [:]

    private var dismissedKind: ComposerTriggerKind?
    private var dismissedStart: Int?

    public var dismissedTriggerStart: Int? { dismissedStart }

    public init(
        environmentID: String,
        resolveHost: @escaping (String) -> String?,
        onStop: @escaping (AgentStopTarget) -> Void,
        onOpenThread: @escaping (AgentOpenTarget) -> Void
    ) {
        self.environmentID = environmentID
        self.resolveHost = resolveHost
        self.onStop = onStop
        self.onOpenThread = onOpenThread
        self.nowMs = Date().timeIntervalSince1970 * 1000
    }

    public var trigger: ComposerTrigger? {
        guard let found = detectComposerTrigger(text: draftText, cursorUTF16: cursorUTF16) else { return nil }
        if dismissedKind == found.kind, dismissedStart == found.rangeStart { return nil }
        return found
    }

    public var rows: [ComposerTriggerRow] {
        guard let trigger else { return [] }
        return rankComposerTriggerRows(trigger: trigger, candidates: candidates)
    }

    public var emptyMessage: String {
        composerTriggerEmptyMessage(kind: trigger?.kind, isLoading: false, query: trigger?.query ?? "")
    }

    public var roster: AgentTurnRoster? { deriveAgentTurnRoster(runs: runs, agents: agents) }
    public var pill: AgentPillSegment? { resolveAgentPillSegment(roster) }
    public var rowModels: [AgentRowModel] { (roster?.agents ?? []).map(resolveAgentRow) }

    public var sheetRows: [AgentSheetRow] {
        let lookup = resolveHost
        return (roster?.agents ?? []).map { agent in
            resolveAgentSheetRow(
                agent,
                environmentID: environmentID,
                resolveHost: lookup,
                nowMs: nowMs,
                metadata: metadataByID[agent.id]
            )
        }
    }

    public func updateDraft(_ text: String, cursorUTF16: Int) {
        draftText = text
        self.cursorUTF16 = cursorUTF16
    }

    public func moveCaret(to index: Int) { cursorUTF16 = index }

    public func select(_ row: ComposerTriggerRow) {
        guard let trigger else { return }
        let applied = applyComposerTriggerAction(row.action, trigger: trigger, text: draftText)
        draftText = applied.text
        self.cursorUTF16 = applied.cursorUTF16
        lastCommand = applied.command
        dismissedKind = nil
        dismissedStart = nil
    }

    public func dismissTrigger() {
        guard let found = detectComposerTrigger(text: draftText, cursorUTF16: cursorUTF16) else { return }
        dismissedKind = found.kind
        dismissedStart = found.rangeStart
    }

    public func openAgents() { agentsSheetPresented = true }

    public func toggleLaunchGroup(_ key: String) {
        if launchExpanded.contains(key) {
            launchExpanded.remove(key)
            launchLimits.removeValue(forKey: key)
        } else {
            launchExpanded.insert(key)
        }
    }

    public func showMore(_ key: String) {
        launchLimits[key] = (launchLimits[key] ?? LaunchFoldConstants.page) + LaunchFoldConstants.page
    }

    public func launchLayout<Child: Sendable>(
        for key: String,
        children: [Child],
        routeIndex: Int? = nil,
        unsent: Int = 0
    ) -> LaunchGroupLayout<Child> {
        layoutLaunchGroup(
            children,
            expanded: launchExpanded.contains(key),
            limit: launchLimits[key] ?? LaunchFoldConstants.page,
            routeIndex: routeIndex,
            unsent: unsent
        )
    }

    public func requestStop(_ agentID: String) {
        guard let agent = agents.first(where: { $0.id == agentID }) else { return }
        guard let target = resolveAgentStopTarget(agent) else { return }
        guard !stoppingAgentIDs.contains(agentID) else { return }
        pendingStop = (agent, target, agentStopConfirmation(for: agent, target: target))
    }

    public func confirmStop() {
        guard let pending = pendingStop else { return }
        pendingStop = nil
        stoppingAgentIDs.insert(pending.agent.id)
        onStop(pending.target)
    }

    public func cancelStop() { pendingStop = nil }

    public func stopFinished(agentID: String) { stoppingAgentIDs.remove(agentID) }

    public func jumpToThread(_ agentID: String) {
        guard let agent = (roster?.agents ?? []).first(where: { $0.id == agentID }) else { return }
        let lookup = resolveHost
        guard let target = resolveAgentOpenTarget(agent, environmentID: environmentID, resolveHost: lookup) else { return }
        onOpenThread(target)
        agentsSheetPresented = false
    }
}
