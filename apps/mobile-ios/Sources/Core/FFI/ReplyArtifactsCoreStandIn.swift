#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for reply_artifacts_ffi.rs where the Rust core is not linked, which is only "swift test" on a Mac. The app never
// compiles this part. BotReplyArtifactTests holds it to the vectors of the core.

enum FfiReplyArtifactEntry {
    case reply(id: String, runId: String?, markdown: String)
    case call(id: String, runId: String?, toolName: String, inputJson: String, outputJson: String)
}

struct FfiReplyArtifactCard {
    var anchorId, artifactId: String
    var title, kind: String?
    var version: Int32?
    var host: String?
}

func placeReplyArtifacts(entries: [FfiReplyArtifactEntry]) -> [FfiReplyArtifactCard] {
    typealias Placed = (at: Int, run: String?, card: FfiReplyArtifactCard)
    var lastReply: [String: Int] = [:]
    for (at, entry) in entries.enumerated() { if case .reply(_, let run?, _) = entry { lastReply[run] = at } }
    var linked: [Placed] = [], saved: [Placed] = []
    for (at, entry) in entries.enumerated() {
        switch entry {
        case .reply(let id, let run, let markdown):
            for card in linkedArtifacts(id, markdown) {
                if run != nil { linked.removeAll { $0.run == run && $0.card.artifactId == card.artifactId } }
                linked.append((at, run, card))
            }
        case .call(let id, let run, let tool, let input, let output):
            guard let call = ThreadTurnArtifactProjection.savedArtifact(toolName: tool, inputJSON: input, outputJSON: output, sourceItemID: id),
                  let artifactID = call.artifactID else { continue }
            let reply = run.flatMap { lastReply[$0] }.flatMap { $0 > at ? $0 : nil }
            var anchor = id
            if let reply, case .reply(let replyID, _, _) = entries[reply] { anchor = replyID }
            let artifact = LiveGoatCoreClientProjections.parseJSONObject(output)?["artifact"] as? [String: Any]
            var card = FfiReplyArtifactCard(
                anchorId: anchor, artifactId: artifactID, title: call.title.isEmpty ? nil : call.title, kind: artifact?["kind"] as? String,
                version: call.version.map(Int32.init)
            )
            if run != nil, let index = saved.firstIndex(where: { $0.run == run && $0.card.artifactId == artifactID }) {
                let old = saved.remove(at: index).card
                if (old.version ?? 0) > (card.version ?? 0) {
                    card.version = old.version
                    card.title = old.title ?? card.title
                }
                card.title = card.title ?? old.title
                card.kind = card.kind ?? old.kind
            }
            saved.append((reply ?? at, run, card))
        }
    }
    for index in linked.indices where linked[index].run != nil {
        guard let found = saved.firstIndex(where: { $0.run == linked[index].run && $0.card.artifactId == linked[index].card.artifactId }) else { continue }
        let call = saved.remove(at: found).card
        linked[index].card.title = call.title ?? linked[index].card.title
        linked[index].card.kind = call.kind
        linked[index].card.version = linked[index].card.version ?? call.version
        linked[index].card.host = nil
    }
    return (linked + saved).enumerated().sorted { ($0.element.at, $0.offset) < ($1.element.at, $1.offset) }.map(\.element.card)
}

private func linkedArtifacts(_ anchor: String, _ markdown: String) -> [FfiReplyArtifactCard] {
    let prose = markdown.replacingOccurrences(of: "(?s)\u{60}{3}.*?\u{60}{3}|\u{60}[^\u{60}]*\u{60}", with: "", options: .regularExpression)
    guard let regex = try? NSRegularExpression(pattern: #"(?<!!)\[([^\]]*)\]\((goat-artifact://[^)\s]*)\)"#) else { return [] }
    var cards: [FfiReplyArtifactCard] = []
    for match in regex.matches(in: prose, range: NSRange(prose.startIndex..., in: prose)) where cards.count < 8 {
        guard let label = Range(match.range(at: 1), in: prose), let href = Range(match.range(at: 2), in: prose),
              let link = GoatArtifactLink(String(prose[href])), !cards.contains(where: { $0.artifactId == link.artifactID }) else { continue }
        cards.append(FfiReplyArtifactCard(
            anchorId: anchor, artifactId: link.artifactID, title: String(prose[label]), version: link.version.map(Int32.init), host: link.host
        ))
    }
    return cards
}
#endif
