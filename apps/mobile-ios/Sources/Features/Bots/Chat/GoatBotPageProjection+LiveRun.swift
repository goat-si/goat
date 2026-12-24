import Foundation

/// The run a chat's card says is active. The page of a long turn no longer has the line that started it
/// (cardActiveRun, apps/web/src/timeline/timelineHelpers.tsx).
struct GoatBotCardRun: Equatable, Sendable {
    let runID: String
    /// The newest line the card knows.
    let appliedSeq: UInt64

    /// The run while nothing in the page ends it. A page that goes on where the card stops decides by itself: the end of the
    /// run would be on it. A page that starts later may have missed the end, so the card does not count.
    func openRunID(in entries: [[String: Any]]) -> String? {
        let seqs = entries.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }
        if let oldest = seqs.min(), oldest > appliedSeq + 1 { return nil }
        let isOver = entries.contains { entry in
            guard (entry["type"] as? String)?.lowercased() == "run.finished" else { return false }
            if let ended = GoatBotPageProjection.nonEmpty(entry["runId"]) { return ended == runID }
            return (LiveGoatCoreClientProjections.uint64Value(entry["seq"]) ?? .max) > appliedSeq
        }
        return isOver ? nil : runID
    }
}

/// How the last run of a chat ended. Nil on a page while a run goes on, and where nothing says it.
public struct GoatBotRunEnd: Sendable, Equatable {
    let outcome: String?
    let at: Date
}

extension GoatBotRunEnd {
    /// From the chat's card, for a page that no longer has the end.
    init?(_ card: BotFaceFacts.Conversation?) {
        guard let card, card.runStatus == nil, let at = card.completedAt, card.hasFailed || card.status == "completed" else { return nil }
        self.init(outcome: card.status, at: Date(timeIntervalSince1970: Double(at) / 1000))
    }
}

extension GoatBotPageProjection {
    private static let toolTypes: Set<String> = [
        "tool_call", "command_execution", "file_change", "file_search", "web_search", "dynamic_tool", "screen_cell", "subagent",
    ]

    /// Adds the tools of the active run that the page does not have: a page holds an item only once it completed. True while
    /// one of them runs.
    static func recordRunning(
        _ items: [LiveRunningToolItem], entries: [[String: Any]], activeRunID: String?, steps: inout GoatBotActivityStretchBuilder
    ) -> Bool {
        guard let activeRunID, !items.isEmpty else { return false }
        var completed: Set<String> = []
        for entry in entries where (entry["type"] as? String)?.lowercased() == "item.completed" {
            guard let item = entry["item"] as? [String: Any], let id = nonEmpty(item["id"]) else { continue }
            // A later run may use an id again.
            let runID = nonEmpty(entry["runId"]) ?? nonEmpty(item["runId"])
            if runID == nil || runID == activeRunID { completed.insert(id) }
        }
        let oldestSeq = entries.compactMap { LiveGoatCoreClientProjections.uint64Value($0["seq"]) }.min() ?? 0
        var isRunning = false
        for tool in items where [nil, activeRunID].contains(tool.runID) {
            // One that completed before the page starts has its place there, not after the newest step.
            if let seq = tool.completedSeq, seq < oldestSeq { continue }
            guard !completed.contains(tool.itemID), toolTypes.contains((nonEmpty(tool.item["type"]) ?? "").lowercased()) else { continue }
            let isOpen = tool.completedSeq == nil
            if isOpen { isRunning = true }
            if let step = GoatBotPageStepsProjection.parseStep(
                nested: tool.item, entry: [:], itemID: tool.itemID, at: tool.startedAt ?? Date(), runID: activeRunID, isStartedOnly: isOpen
            ) { steps.recordStep(step) }
        }
        return isRunning
    }
}
