import Foundation

extension LiveGoatCoreClientBotSettingsStore {
    /// Fast O(1) predicate deciding whether a card frame must be forwarded to `RustBotSessionStoreBridge`
    /// (`sessionStore.ingestHostFrameJSON`). Regular coding threads (~99.9% of a 9,597-card burst)
    /// are skipped completely, eliminating thousands of redundant FFI JSON re-parses.
    enum BotSessionCardFilter {
        struct FilteredSessionFrame: Sendable {
            let rawFrameJSON: String
            let forwardedThreadIDs: [String]
            let removedThreadID: String?
        }

        private static let botThreadPrefixes = [
            "goat-bot-session:",
            "channel-bot:",
            "channel-member-bot:",
        ]

        static func normalizedThreadID(from card: [String: Any]) -> String? {
            let raw = (card["id"] as? String) ?? (card["threadId"] as? String)
            guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
                return nil
            }
            return trimmed
        }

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
            knownBotThreadIDs: Set<String>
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
            if let ownerBot = (card["ownerBotId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !ownerBot.isEmpty {
                return true
            }
            let threadID = (card["id"] as? String) ?? (card["threadId"] as? String)
            if isBotRelevantThreadID(threadID, knownBotThreadIDs: knownBotThreadIDs) {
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
        /// payloads for `RustBotSessionStoreBridge`, returning the forwarded thread IDs so
        /// subsequent `card_removed` frames for bot-owned worker/child cards are NEVER dropped.
        static func filterSessionFrame(
            frameType: String,
            root: [String: Any],
            rawJSON: String?,
            knownBotThreadIDs: Set<String>,
            forwardedSessionCardThreadIDs: Set<String>,
            resolveFallbackJSON: () -> String
        ) -> FilteredSessionFrame? {
            let trackedIDs = knownBotThreadIDs.union(forwardedSessionCardThreadIDs)
            switch frameType {
            case "card_changed":
                guard let card = root["card"] as? [String: Any],
                      isBotRelevantCard(card, knownBotThreadIDs: trackedIDs) else {
                    return nil
                }
                let tid = normalizedThreadID(from: card)
                return FilteredSessionFrame(
                    rawFrameJSON: resolveFallbackJSON(),
                    forwardedThreadIDs: tid.map { [$0] } ?? [],
                    removedThreadID: nil
                )

            case "cards_changed":
                guard let cards = root["cards"] as? [[String: Any]], !cards.isEmpty else {
                    return nil
                }
                var matched: [[String: Any]] = []
                var matchedIDs: [String] = []
                for card in cards {
                    if isBotRelevantCard(card, knownBotThreadIDs: trackedIDs) {
                        matched.append(card)
                        if let tid = normalizedThreadID(from: card) {
                            matchedIDs.append(tid)
                        }
                    }
                }
                guard !matched.isEmpty else { return nil }
                let json: String
                if matched.count == cards.count, let rawJSON, !rawJSON.isEmpty, (root["type"] as? String) == frameType {
                    json = rawJSON
                } else {
                    var filteredRoot: [String: Any] = [
                        "type": "cards_changed",
                        "cards": matched,
                    ]
                    if let subID = root["subId"] as? String, !subID.isEmpty {
                        filteredRoot["subId"] = subID
                    }
                    json = LiveGoatCoreClientProjections.encodeJSON(filteredRoot)
                }
                return FilteredSessionFrame(
                    rawFrameJSON: json,
                    forwardedThreadIDs: matchedIDs,
                    removedThreadID: nil
                )

            case "card_removed":
                let rawTID = (root["threadId"] as? String) ?? (root["id"] as? String)
                guard let trimmed = rawTID?.trimmingCharacters(in: .whitespacesAndNewlines),
                      !trimmed.isEmpty,
                      isBotRelevantThreadID(trimmed, knownBotThreadIDs: trackedIDs) else {
                    return nil
                }
                return FilteredSessionFrame(
                    rawFrameJSON: resolveFallbackJSON(),
                    forwardedThreadIDs: [],
                    removedThreadID: trimmed
                )

            default:
                return FilteredSessionFrame(
                    rawFrameJSON: resolveFallbackJSON(),
                    forwardedThreadIDs: [],
                    removedThreadID: nil
                )
            }
        }
    }
}
