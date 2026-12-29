import Foundation

/// What the open chats of a bot add up to in the shared core. Needs you comes before working, a failed chat is neither, and
/// unread marks are added up.
struct BotChatActivity: Decodable {
    private let botId: String
    private let activity: String
    let unreadCount: Int
    private let startedAtMs: Int64?
    private let lastActivityAtMs: Int64?

    var state: BotActivityState {
        switch activity {
        case "needs_you": .needsAttention
        case "working": .working
        case "offline": .offline
        default: .idle
        }
    }
    var startedAt: Date? { startedAtMs.map { Date(timeIntervalSince1970: Double($0) / 1_000) } }
    var lastActivityAt: Date? { lastActivityAtMs.map { Date(timeIntervalSince1970: Double($0) / 1_000) } }

    /// By bot id. A bot none of whose chats is known is left out.
    static func byBot(
        _ profiles: [ParsedBotProfile], threads: [String: ThreadSummary], metadata: [String: LiveThreadCardMetadata],
        faces: [String: BotFaceFacts.Conversation]
    ) -> [String: BotChatActivity] {
        let known = profiles.filter { $0.openRawThreadIDs.contains { threads[$0] != nil } }
        guard !known.isEmpty else { return [:] }
        let id = "computer", store = RustBotSessionStoreBridge(), now = Int64(Date().timeIntervalSince1970 * 1_000)
        store.setHostState(environmentID: id, machineLabel: id, isOnline: true)
        func send(_ frame: [String: Any]) {
            store.ingestHostFrameJSON(environmentID: id, rawFrameJSON: LiveGoatCoreClientProjections.encodeJSON(frame), nowMs: now)
        }
        let bots: [[String: Any]] = known.map { bot in
            [
                "botId": bot.id, "name": bot.name, "role": bot.isMain ? "main" : "member", "sessionThreadId": bot.sessionThreadRaw ?? "",
                "chatTabs": bot.openRawThreadIDs.filter { $0 != bot.sessionThreadRaw }.map { ["threadId": $0] },
            ]
        }
        let cards = Set(known.flatMap(\.openRawThreadIDs)).compactMap { raw in
            threads[raw].map { card(raw, $0, startedAt: metadata[raw]?.activeRunStartedAt, face: faces[raw]) }
        }
        send(["type": "bot_roster", "bots": bots])
        send(["type": "cards_changed", "cards": cards])
        guard let json = store.projectRosterJSON(scopeKey: id, nowMs: now),
              let roster = try? JSONDecoder().decode(Roster.self, from: Data(json.utf8)) else { return [:] }
        return Dictionary(roster.entries.map { ($0.botId, $0) }, uniquingKeysWith: { first, _ in first })
    }

    private struct Roster: Decodable { let entries: [BotChatActivity] }

    private static func card(_ id: String, _ thread: ThreadSummary, startedAt: Date?, face: BotFaceFacts.Conversation?) -> [String: Any] {
        let status = switch thread.status {
        case .approval, .input, .request, .limited: "needs_you"
        case .working: "running"
        case .waiting: "queued"
        case .failed: "failed"
        case .ready: "idle"
        }
        var card: [String: Any] = ["threadId": id, "status": status, "openAsks": max(0, thread.unreadCount), "isArchived": thread.isArchived]
        card["activeRunStartedAtMs"] = startedAt.map { Int64(saturating: $0.timeIntervalSince1970 * 1_000) }
        // A thread with a creation time and no activity was never used (roster.rs parse_thread_card_summary).
        card["lastActivityAtMs"] = (thread.lastActivityAt ?? (thread.createdAt == nil ? thread.updatedAt : nil)).map(BotRosterLayout.milliseconds)
        card["createdAtMs"] = thread.createdAt.map(BotRosterLayout.milliseconds)
        // A queued chat whose workspace could not be made is a failed one in the facts of its card.
        if thread.status == .waiting, face?.hasFailed == true { card["workspace"] = ["preparation": "failed"] }
        return card
    }
}
