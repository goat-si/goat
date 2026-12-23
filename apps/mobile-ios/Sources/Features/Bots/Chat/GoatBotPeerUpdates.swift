import Foundation

/// Messages another bot wrote into this chat, back to back.
public struct GoatBotPeerUpdate: Sendable, Equatable, Hashable {
    public struct Message: Identifiable, Sendable, Equatable, Hashable {
        public let id: String
        public let text: String
        public let createdAt: Date
    }

    public let bot: CrossThreadBot
    /// The other bot's chat the message came from.
    public let threadID: String
    public var messages: [Message]
}

extension GoatBotChatRow {
    var isPeer: Bool { if case .peer = kind { true } else { false } }
}

/// Messages one bot sent back to back show as one row that opens to all of them. Anything between them ends the run, so no
/// message moves past an answer or the person's words, and so does a new day. A message with files keeps its own row.
func goatBotFoldingPeerRows(_ rows: [GoatBotChatRow], calendar: Calendar = .current) -> [GoatBotChatRow] {
    guard rows.contains(where: \.isPeer) else { return rows }
    var out: [GoatBotChatRow] = []
    for row in rows {
        guard case .peer(let next) = row.kind, row.attachments.isEmpty, let last = out.last, last.attachments.isEmpty,
              case .peer(var held) = last.kind, held.threadID == next.threadID,
              calendar.isDate(held.messages.last?.createdAt ?? last.createdAt, inSameDayAs: row.createdAt) else {
            out.append(row)
            continue
        }
        held.messages += next.messages
        out[out.count - 1] = GoatBotChatRow(
            id: last.id, kind: .peer(held), text: last.text + "\n\n" + row.text, createdAt: last.createdAt
        )
    }
    return out
}

extension GoatBotPageProjection {
    /// The sending thread of every agent's input, as the host logged it. The text of a message never says who sent it.
    static func agentSenders(in entries: [[String: Any]]) -> [String: String] {
        var senders: [String: String] = [:]
        for entry in entries where (entry["type"] as? String)?.lowercased() == "input.accepted" {
            guard let sender = agentSender(entry) else { continue }
            for id in [entry["inputId"], entry["id"]].compactMap(nonEmpty) { senders[id] = sender }
        }
        return senders
    }

    private static func agentSender(_ entry: [String: Any]) -> String? {
        (entry["createdBy"] as? String)?.lowercased() == "agent" ? nonEmpty(entry["senderThreadId"]) : nil
    }

    /// The row of a message another bot wrote. Nil for working threads, reports, wakes and decisions, which stay out of the chat.
    static func peerRow(
        _ entry: [String: Any], sender recorded: String?, peerBot: (String) -> CrossThreadBot?, edited: String?,
        id: () -> String, at date: Date
    ) -> GoatBotChatRow? {
        guard let sender = recorded ?? agentSender(entry), let bot = peerBot(sender) else { return nil }
        let raw = (edited ?? (entry["text"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        let attachments = LiveGoatCoreClientProjections.decodeMessageAttachments(entry["attachments"])
        var text = ""
        if !raw.isEmpty {
            guard let delivery = ThreadInternalDeliveryClassifier.classify(
                rawText: raw, isSystemRole: true, senderThreadID: sender, senderBot: bot
            ), delivery.kind == .crossThread || delivery.kind == .systemNotice else { return nil }
            text = delivery.body.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if text.isEmpty { text = attachmentFallbackText(attachments) }
        guard !text.isEmpty else { return nil }
        let rowID = id()
        return GoatBotChatRow(
            id: rowID,
            kind: .peer(GoatBotPeerUpdate(bot: bot, threadID: sender, messages: [.init(id: rowID, text: text, createdAt: date)])),
            text: text, createdAt: date, attachments: attachments
        )
    }
}

extension LiveGoatCoreClient {
    /// The other bots of a bot's own computer by their chats, from the roster already here. A bot of another computer is not in it.
    func peerBots(ofBot botID: String, environmentID: String) -> (String) -> CrossThreadBot? {
        let own = HostScopedThreadID.rawThreadID(from: botID)
        let profiles = frames.parsedBotProfiles(
            environmentID: environmentID, botsByID: frames.botSettings.snapshot(for: environmentID).botsByID
        )
        var byThread: [String: CrossThreadBot] = [:]
        for profile in profiles where profile.id != own {
            let bot = CrossThreadBot(
                botID: profile.id, name: profile.name, isMain: profile.isMain, face: profile.face, machineID: environmentID
            )
            for thread in profile.openRawThreadIDs { byThread[thread] = bot }
        }
        return { byThread[$0] }
    }
}
