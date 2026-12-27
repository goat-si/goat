import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The artifacts a chat shows as cards: what a run made or changed, and what a reply links. The rules are the shared core's
/// (reply_cards.rs). A card is a row of its own under the reply, so it stays in sight when the reply is folded.
struct GoatBotReplyArtifacts {
    private struct Call {
        /// How many rows stood before it.
        let place: Int
        let id: String
        let runID: String?
        let at: Date
        let entry: FfiReplyArtifactEntry
    }

    private var calls: [Call] = []

    /// Notes a finished tool call that names an artifact. The core leaves out one that only read or deleted it.
    mutating func note(_ item: [String: Any], id: String, runID: String?, at date: Date, after rows: [GoatBotChatRow]) {
        guard item["status"] as? String ?? "completed" == "completed", let tool = item["toolName"] as? String else { return }
        let meta = item["outputMeta"] as? [String: Any]
        guard meta?["isError"] as? Bool != true, item["isError"] as? Bool != true,
              let output = meta?["artifact"] is [String: Any] ? meta : item["output"] as? [String: Any] else { return }
        let input = (item["input"] as? String) ?? (item["input"] as? [String: Any]).map(LiveGoatCoreClientProjections.encodeJSON) ?? ""
        calls.append(Call(place: rows.count, id: id, runID: runID, at: date, entry: .call(
            id: "call:" + id, runId: runID, toolName: tool, inputJson: input, outputJson: LiveGoatCoreClientProjections.encodeJSON(output)
        )))
    }

    /// Puts the cards between the rows of a page.
    func place(in rows: inout [GoatBotChatRow], machineID: String?) {
        let isReply = rows.map { $0.kind == .bot && !$0.isStreaming && !$0.isFailure }
        guard !calls.isEmpty || zip(rows, isReply).contains(where: { $1 && $0.text.contains(GoatArtifactLink.scheme + "://") }) else { return }
        var entries: [FfiReplyArtifactEntry] = [], pending = calls[...]
        for index in 0...rows.count {
            while let call = pending.first, call.place <= index { entries.append(call.entry); pending.removeFirst() }
            if index < rows.count, isReply[index] {
                entries.append(.reply(id: rows[index].id, runId: rows[index].origin.runID, markdown: rows[index].text))
            }
        }
        let cards = Dictionary(grouping: placeReplyArtifacts(entries: entries), by: \.anchorId)
        guard !cards.isEmpty else { return }
        var out: [GoatBotChatRow] = [], seen: Set<String> = []
        func add(_ anchor: String, at date: Date, origin: GoatBotRowOrigin) {
            for card in cards[anchor] ?? [] {
                // A run shows an artifact once, so the row keeps its name when it moves from the call to the reply.
                let id = "artifact:\(card.artifactId):\(origin.runID ?? anchor)"
                guard seen.insert(id).inserted else { continue }
                let ref = GoatBotArtifactRef(
                    artifactID: card.artifactId, title: card.title ?? "", version: card.version.map(Int.init), machineLabel: machineID ?? "",
                    machineID: card.host == nil ? machineID : nil, kind: card.kind, host: card.host
                )
                var row = GoatBotChatRow(id: id, kind: .artifact(ref), text: ref.title, createdAt: date)
                row.origin = GoatBotRowOrigin(seq: origin.seq, runID: origin.runID)
                out.append(row)
            }
        }
        pending = calls[...]
        for index in 0...rows.count {
            while let call = pending.first, call.place <= index {
                add("call:" + call.id, at: call.at, origin: GoatBotRowOrigin(seq: out.last?.origin.seq, runID: call.runID))
                pending.removeFirst()
            }
            guard index < rows.count else { break }
            out.append(rows[index])
            if isReply[index] { add(rows[index].id, at: rows[index].createdAt, origin: rows[index].origin) }
        }
        rows = out
    }
}
