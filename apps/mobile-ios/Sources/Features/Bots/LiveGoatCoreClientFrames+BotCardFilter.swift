import Foundation

extension LiveGoatCoreClientBotSettingsStore {
    /// Fast O(1) predicate deciding whether a card frame must be forwarded to `RustBotSessionStoreBridge`
    /// (`sessionStore.ingestHostFrameJSON`). Regular coding threads (~99.9% of a 9,597-card burst)
    /// are skipped completely, eliminating thousands of redundant FFI JSON re-parses.
    enum BotSessionCardFilter {
        private static let botThreadPrefixes = [
            "goat-bot-session:",
            "channel-bot:",
            "channel-member-bot:",
        ]

        static func isBotRelevantThreadID(
            _ rawThreadID: String?,
            knownBotThreadIDs: Set<String>
        ) -> Bool {
            guard let rawThreadID else { return false }
            let trimmed = rawThreadID.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { return false }
            if knownBotThreadIDs.contains(trimmed) {
                return true
            }
            for prefix in botThreadPrefixes where trimmed.hasPrefix(prefix) {
                return true
            }
            return false
        }

        static func isBotRelevantCard(
            _ card: [String: Any],
            knownBotThreadIDs: Set<String>,
            knownBotIDs: Set<String>
        ) -> Bool {
            if let kind = (card["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
               kind == "bot" {
                return true
            }
            if let botID = ((card["botId"] as? String) ?? (card["bot_id"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines),
               !botID.isEmpty {
                return true
            }
            let threadID = (card["id"] as? String) ?? (card["threadId"] as? String)
            if isBotRelevantThreadID(threadID, knownBotThreadIDs: knownBotThreadIDs) {
                return true
            }
            if let ownerBot = (card["ownerBotId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !ownerBot.isEmpty,
               knownBotIDs.contains(ownerBot) {
                return true
            }
            return false
        }

        /// Extracts all thread IDs owned by a `BotProfile` (`sessionThreadId` + open `chatTabs`)
        /// so `BotSessionStore` receives card updates even when a bot's session thread uses a UUID.
        static func extractOwnedThreadIDs(from botObject: [String: Any]) -> Set<String> {
            var ids: Set<String> = []
            if let sessionTID = ((botObject["sessionThreadId"] as? String) ?? (botObject["session_thread_id"] as? String))?
                .trimmingCharacters(in: .whitespacesAndNewlines),
               !sessionTID.isEmpty {
                ids.insert(sessionTID)
            }
            if let tabs = botObject["chatTabs"] as? [[String: Any]] {
                for tab in tabs {
                    if let tid = ((tab["threadId"] as? String) ?? (tab["thread_id"] as? String))?
                        .trimmingCharacters(in: .whitespacesAndNewlines),
                       !tid.isEmpty {
                        ids.insert(tid)
                    }
                }
            }
            return ids
        }

        /// Filters `card_changed`, `cards_changed`, or `card_removed` down to ONLY bot-relevant
        /// payloads for `RustBotSessionStoreBridge`. Returns `nil` when no card is bot-relevant.
        static func filteredSessionFrameJSON(
            frameType: String,
            root: [String: Any],
            rawJSON: String?,
            knownBotThreadIDs: Set<String>,
            knownBotIDs: Set<String>,
            resolveFallbackJSON: () -> String
        ) -> String? {
            switch frameType {
            case "card_changed":
                guard let card = root["card"] as? [String: Any],
                      isBotRelevantCard(card, knownBotThreadIDs: knownBotThreadIDs, knownBotIDs: knownBotIDs) else {
                    return nil
                }
                return resolveFallbackJSON()

            case "cards_changed":
                guard let cards = root["cards"] as? [[String: Any]], !cards.isEmpty else {
                    return nil
                }
                var matched: [[String: Any]] = []
                for card in cards {
                    if isBotRelevantCard(card, knownBotThreadIDs: knownBotThreadIDs, knownBotIDs: knownBotIDs) {
                        matched.append(card)
                    }
                }
                guard !matched.isEmpty else { return nil }
                if matched.count == cards.count, let rawJSON, !rawJSON.isEmpty, (root["type"] as? String) == frameType {
                    return rawJSON
                }
                var filteredRoot: [String: Any] = [
                    "type": "cards_changed",
                    "cards": matched,
                ]
                if let subID = root["subId"] as? String, !subID.isEmpty {
                    filteredRoot["subId"] = subID
                }
                return LiveGoatCoreClientProjections.encodeJSON(filteredRoot)

            case "card_removed":
                let tid = (root["threadId"] as? String) ?? (root["id"] as? String)
                guard isBotRelevantThreadID(tid, knownBotThreadIDs: knownBotThreadIDs) else {
                    return nil
                }
                return resolveFallbackJSON()

            default:
                return resolveFallbackJSON()
            }
        }
    }
}
