import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Reads the threads a turn reached with the shared core's `collect_cross_thread_targets`. Swift only hands over the stored item.
extension TurnThreadCardsExtractor {
    /// Parses a completed `dynamic_tool` / `tool_call` item into its first `ThreadFeedTurnThreadCard`.
    public static func parseDynamicToolCard(
        toolName: String, inputObj: [String: Any]?, outputRaw: Any?, outputMeta: [String: Any]?,
        sourceItemID: String? = nil, outputOmitted: Bool = false
    ) -> ThreadFeedTurnThreadCard? {
        parseDynamicToolCards(
            toolName: toolName, inputObj: inputObj, outputRaw: outputRaw, outputMeta: outputMeta,
            sourceItemID: sourceItemID, outputOmitted: outputOmitted
        ).first
    }

    /// Every thread a completed GOAT thread or task call reached. While the output is left out the cards keep
    /// `pendingSourceItemID`, so that `get_turn_item` can still place them.
    public static func parseDynamicToolCards(
        toolName: String, inputObj: [String: Any]?, outputRaw: Any?, outputMeta: [String: Any]?,
        sourceItemID: String? = nil, outputOmitted: Bool = false
    ) -> [ThreadFeedTurnThreadCard] {
        let input = callInput(inputObj)
        guard mayReachAThread(toolName: toolName, input: input) else { return [] }
        let inputJSON = input.map(LiveGoatCoreClientProjections.encodeJSON)
        func read(_ output: Any?) -> [ThreadFeedTurnThreadCard] {
            guard let json = outputJSON(output) else { return [] }
            return cards(from: FfiTurnThreadItemInput(
                runId: "run", itemId: sourceItemID ?? "", itemType: "dynamic_tool", status: "completed", toolName: toolName,
                inputJson: inputJSON, outputJson: json, outputOmitted: outputOmitted || outputRaw == nil, targetThreadId: nil, title: nil
            ))
        }
        let held = read(outputRaw)
        return held.isEmpty ? read(outputMeta) : held
    }

    public static func parseThreadCreatedCard(item: [String: Any], hostTitle: String) -> ThreadFeedTurnThreadCard? {
        let machine = item["targetMachine"] as? [String: Any]
        return cards(from: FfiTurnThreadItemInput(
            runId: "run", itemId: "", itemType: "thread_created", status: nil, toolName: nil, inputJson: nil, outputJson: nil,
            outputOmitted: false, targetThreadId: item["targetThreadId"] as? String,
            title: CrossThreadText.trimmed(hostTitle) ?? item["title"] as? String, targetModel: item["targetModel"] as? String,
            targetMachineName: machine?["name"] as? String,
            targetMachineNodeId: machine?["nodeId"] as? String ?? item["targetPeerNodeId"] as? String, launchedVia: item["via"] as? String
        )).first
    }

    /// Where the kept output of a `get_turn_item` answer says the thread runs. A local launch names no machine.
    public static func keptResultPlace(
        threadID: String, keptOutputRaw: String, via: ThreadFeedTurnThreadCard.Via = .launch
    ) -> (hostLabel: String?, nodeID: String?)? {
        parseDynamicToolCards(
            toolName: via == .send ? "thread_send" : "delegate_task", inputObj: nil, outputRaw: keptOutputRaw, outputMeta: nil
        ).first { $0.threadID == threadID }.map { ($0.hostLabel, $0.nodeID) }
    }

    private static func cards(from item: FfiTurnThreadItemInput) -> [ThreadFeedTurnThreadCard] {
        collectCrossThreadTargets(entries: [.item(item: item)]).map { target in
            let sent = CrossThreadSend(
                targetBotID: target.targetBotId, targetBotName: target.targetBotName, targetIsBot: target.targetIsBot,
                messagePreview: target.messagePreview
            )
            return ThreadFeedTurnThreadCard(
                threadID: target.threadId, title: target.title, childKind: target.isSubagent ? .subagent : .subthread,
                via: target.via == .send ? .send : .launch, hostLabel: target.host, nodeID: target.nodeId, modelLabel: target.modelLabel,
                placed: target.placed, pendingSourceItemID: CrossThreadText.trimmed(target.sourceItemId),
                sent: sent.targetIsBot || sent.messagePreview != nil ? sent : nil
            )
        }
    }

    /// Most tool calls reach no thread, and their outputs can be large. Only calls whose name could be one go to the core.
    private static func mayReachAThread(toolName: String, input: [String: Any]?) -> Bool {
        func named(_ name: String) -> Bool {
            let name = name.lowercased()
            return (name.contains("thread") || name.contains("task"))
                && ["launch", "create", "start", "send", "delegate"].contains(where: name.contains)
        }
        if named(toolName) { return true }
        guard toolName.lowercased().hasSuffix("call"), let input else { return false }
        return ["path", "name", "tool"].contains { (input[$0] as? String).map(named) == true }
            || named("\(input["resource"] as? String ?? "").\(input["verb"] as? String ?? "")")
    }

    /// Some engines wrap the whole `goat_call` input in `arguments`.
    private static func callInput(_ input: [String: Any]?) -> [String: Any]? {
        let keys = ["path", "name", "tool"]
        guard let input, !keys.contains(where: { input[$0] is String }), let inner = input["arguments"] as? [String: Any],
              keys.contains(where: { inner[$0] is String }) else { return input }
        return inner
    }

    private static func outputJSON(_ output: Any?) -> String? {
        if let text = output as? String { return text }
        guard var object = output as? [String: Any] else { return nil }
        if let ids = object["threads"] as? [String] { object["threads"] = ids.map { ["threadId": $0] } }
        return LiveGoatCoreClientProjections.encodeJSON(object)
    }
}
