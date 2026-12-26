import Foundation

/// What a log line says about quotes: the host's name for its message, and the quote of an input.
enum GoatQuoteLog {
    /// The ID by which the host finds the message of this line again (`quoted_message.rs` `find_in`). Nil for a line without a message.
    /// Row IDs are not used for this: they have several spellings.
    static func messageID(of line: [String: Any]) -> String? {
        switch (line["type"] as? String)?.lowercased() {
        case "input.accepted":
            return id(line["inputId"]) ?? id(line["id"])
        case "user.notified":
            return LiveGoatCoreClientProjections.uint64Value(line["seq"]).map { "notify:\($0)" }
        case "item.completed":
            return (line["item"] as? [String: Any]).flatMap(itemID)
        case "user_message", "assistant_message", "proposed_plan":
            return itemID(line)
        default:
            return nil
        }
    }

    /// A message item. Work items cannot be quoted.
    static func itemID(_ item: [String: Any]) -> String? {
        switch (item["type"] as? String)?.lowercased() {
        case "user_message", "assistant_message": id(item["messageId"]) ?? id(item["id"])
        case "proposed_plan": id(item["id"])
        default: nil
        }
    }

    /// What the loaded lines say about the person's messages, by the host's ID of each.
    struct Facts {
        /// The engine's own copy of an input has no quote, so it is read from the input's line.
        var quotes: [String: GoatQuotedMessage] = [:]
        /// Copies that end with the block the host wrote for the model.
        var echoes: Set<String> = []
        var isEmpty: Bool { quotes.isEmpty && echoes.isEmpty }

        /// The words of the message, without the block. It is not part of what the person wrote.
        func words(_ text: String, of messageID: String) -> String {
            guard echoes.contains(messageID), let block = text.range(of: "\n\n<quoted_message ") else { return text }
            return String(text[..<block.lowerBound])
        }

        func marking(_ message: ThreadMessageItem) -> ThreadMessageItem? {
            guard message.role == .user else { return nil }
            let messageID = message.hostMessageID ?? message.id
            guard quotes[messageID] != nil || echoes.contains(messageID) else { return nil }
            var marked = message
            if echoes.contains(messageID) { marked = message.replacing(body: words(message.body, of: messageID)) }
            marked.quote = quotes[messageID] ?? message.quote
            return marked
        }
    }

    static func facts(in lines: [[String: Any]]) -> Facts {
        var found = Facts()
        func note(_ input: [String: Any]) {
            guard let raw = input["quotedMessage"], let inputID = id(input["inputId"]) ?? id(input["id"]) else { return }
            if let quote = GoatQuotedMessage(wire: raw) { found.quotes[inputID] = quote }
        }
        for line in lines {
            switch (line["type"] as? String)?.lowercased() {
            case "input.accepted": note(line)
            case "checkpoint":
                guard let fold = line["fold"] as? [String: Any] else { continue }
                for key in ["queuedInputs", "steeredInputs"] { ((fold[key] as? [[String: Any]]) ?? []).forEach(note) }
            case "item.completed":
                guard let item = line["item"] as? [String: Any], (item["type"] as? String)?.lowercased() == "user_message",
                      item["creationSource"] as? String == "provider", let messageID = itemID(item),
                      (item["text"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).hasSuffix("</quoted_message>") == true else { continue }
                found.echoes.insert(messageID)
            default: continue
            }
        }
        return found
    }

    private static func id(_ value: Any?) -> String? {
        guard let text = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty else { return nil }
        return text
    }
}

extension LiveGoatCoreClientProjections {
    /// The ID of a line's message. A line number counts within one thread, so a notice of the thread this one was forked from has
    /// no name here.
    static func hostMessageID(of line: [String: Any]?, isInherited: Bool) -> String? {
        guard let line, !(isInherited && (line["type"] as? String)?.lowercased() == "user.notified") else { return nil }
        return GoatQuoteLog.messageID(of: line)
    }
}

extension LiveGoatCoreClientFeedProjection {
    /// Quotes for messages that the page's own list did not bring.
    static func markQuotes(in entries: inout [ThreadFeedSourceEntry], from lines: [[String: Any]]) {
        let facts = GoatQuoteLog.facts(in: lines)
        guard !facts.isEmpty else { return }
        for index in entries.indices {
            guard case .message(let message) = entries[index], message.item.quote == nil, let item = facts.marking(message.item) else { continue }
            entries[index] = .message(ThreadFeedMessage(
                item: item, runID: message.runID, intent: message.intent, phase: message.phase, createdAt: message.createdAt,
                updatedAt: message.updatedAt, checkpoint: message.checkpoint, artifacts: message.artifacts, attachmentCount: message.attachmentCount
            ))
        }
    }
}

extension Array where Element == ThreadMessageItem {
    func markingQuotes(from lines: [[String: Any]]) -> [ThreadMessageItem] {
        let facts = GoatQuoteLog.facts(in: lines)
        return facts.isEmpty ? self : map { facts.marking($0) ?? $0 }
    }
}

extension GoatBotChatRow {
    /// Rows with words of their own. Files, proposals and dividers of the same line are not messages.
    var isQuotable: Bool { kind == .bot || kind == .user || workResult != nil }
}

extension GoatBotPageProjection {
    /// Gives the person's rows their quotes and the request ID their message left with.
    static func markQuotes(in rows: inout [GoatBotChatRow], from lines: [[String: Any]]) {
        let facts = GoatQuoteLog.facts(in: lines)
        var requests: [String: String] = [:]
        for line in lines where line["type"] as? String == "input.accepted" {
            if let input = line["inputId"] as? String, let request = nonEmpty(line["clientRequestId"]) { requests[input] = request }
        }
        guard !facts.isEmpty || !requests.isEmpty else { return }
        for index in rows.indices where rows[index].kind == .user {
            guard let messageID = rows[index].hostMessageID else { continue }
            rows[index].quote = facts.quotes[messageID]
            if facts.echoes.contains(messageID) { rows[index].text = facts.words(rows[index].text, of: messageID) }
            rows[index].origin.clientRequestID = requests[messageID]
        }
    }
}
