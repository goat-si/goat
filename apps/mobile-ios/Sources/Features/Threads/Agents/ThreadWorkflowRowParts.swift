import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

extension FfiWorkflowRunView {
    var listedAgents: [FfiWorkflowAgent] { visibleAgents + moreAgents }
    var agentIDs: [String] { listedAgents.compactMap(\.agentId) }
}

extension ThreadLiveWork {
    /// A task the feed shows, or one agent of a workflow that has a card, needs no row of its own.
    func unshown(_ shownIDs: Set<String>) -> [FfiLiveWork] {
        let members = Set(items.compactMap(\.workflow).flatMap(\.agentIDs))
        return items.filter { !shownIDs.contains($0.taskId) && !members.contains($0.taskId) }
    }
}

/// One row of agents: its workflows, which draw as cards, and the agents that are no part of them.
struct ThreadWorkflowRowParts: Equatable {
    let runs: [FfiWorkflowRunView]
    let agents: ThreadSubagentGroupModel

    /// The live state of a run replaces the one its item has.
    init(_ model: ThreadSubagentGroupModel, work: ThreadLiveWork) {
        let live = Dictionary(work.items.compactMap { item in item.workflow.map { (item.taskId, $0) } }, uniquingKeysWith: { first, _ in first })
        var runs: [FfiWorkflowRunView] = []
        var others: [ThreadFeedSubagent] = []
        for agent in model.subagents {
            if let run = live[agent.id] ?? agent.workflow { runs.append(run) } else { others.append(agent) }
        }
        let members = Set(runs.flatMap(\.agentIDs))
        self.runs = runs
        agents = ThreadSubagentGroupModel(id: model.id, subagents: others.filter { !members.contains($0.id) })
    }

    /// Ids of the agents the rows of a feed draw.
    static func shownIDs(_ rows: [ThreadFeedRow]) -> Set<String> {
        var ids = Set<String>()
        for case .subagents(let model) in rows { ids.formUnion(model.subagents.map(\.id)) }
        return ids
    }
}
