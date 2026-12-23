import Foundation

/// The Bots tab as the shared core lays it out: main bot first, then members by name, with pinned, listed and hidden sections.
struct BotRosterLayout {
    /// Every bot once, in roster order.
    let entries: [BotRosterEntry]
    let botsByID: [String: BotRosterItem]
    let sections: BotRosterSections

    init(_ bots: [BotRosterItem], pinnedIDs: [String]? = nil, hiddenIDs: [String] = [], showAll: Bool = false) {
        let json = Self.store(bots).projectRosterViewJSON(request: Self.request(pinnedIDs, hiddenIDs, showAll: showAll), nowMs: Self.now)
        let answer = json.flatMap { try? JSONDecoder().decode(Answer.self, from: Data($0.utf8)) }
        let rows = answer?.roster.entries ?? []
        // Of several main bots the first one is fixed. The others can be pinned and hidden like members.
        let main = rows.first?.isMain == true ? rows.first?.key : nil
        let entries = rows.map {
            BotRosterEntry(id: $0.key, kind: $0.key == main ? .main : .member, machineID: $0.environmentId == Self.noComputer ? "" : $0.environmentId)
        }
        let items = Dictionary(bots.map { ([$0.machineID, $0.id], $0) }, uniquingKeysWith: { first, _ in first })
        let byID = Dictionary(entries.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        self.entries = entries
        botsByID = Dictionary(zip(rows, entries).compactMap { row, entry in
            items[[entry.machineID, row.botId]].map { (entry.id, $0) }
        }, uniquingKeysWith: { first, _ in first })
        func listed(_ keys: [String]?) -> [BotRosterEntry] { (keys ?? []).compactMap { byID[$0] } }
        let laidOut = answer?.sections
        sections = BotRosterSections(
            defaultPinnedIds: laidOut?.defaultPinnedKeys ?? [], pinned: listed(laidOut?.pinnedKeys), unpinned: listed(laidOut?.unpinnedKeys),
            visibleUnpinned: listed(laidOut?.visibleUnpinnedKeys), hiddenCount: laidOut?.foldedUnpinnedCount ?? 0,
            canPinMore: laidOut?.canPinMore ?? false, collapsible: laidOut?.collapsible ?? false, hidden: listed(laidOut?.hiddenKeys)
        )
    }

    var mainBot: BotRosterItem? { entries.first { $0.kind == .main }.flatMap { botsByID[$0.id] } }
    var members: [BotRosterItem] { entries.filter { $0.kind == .member }.compactMap { botsByID[$0.id] } }

    /// The pins to save, or nil when nothing changes.
    static func changingPin(
        _ botID: String, pinned: Bool, in bots: [BotRosterItem], pinnedIDs: [String]?, hiddenIDs: [String]
    ) -> [String]? {
        let json = store(bots).changeRosterPinJSON(request: request(pinnedIDs, hiddenIDs, showAll: false), key: botID, pinned: pinned, nowMs: now)
        guard let change = json.flatMap({ try? JSONDecoder().decode(PinChange.self, from: Data($0.utf8)) }), change.changed else { return nil }
        return change.pinnedKeys
    }

    // MARK: The core's JSON

    /// The core leaves out a bot without a computer.
    private static let noComputer = "-"
    private static var now: Int64 { Int64(Date().timeIntervalSince1970 * 1_000) }

    private static func store(_ bots: [BotRosterItem]) -> RustBotSessionStoreBridge {
        let store = RustBotSessionStoreBridge()
        func computer(_ bot: BotRosterItem) -> String { bot.machineID.isEmpty ? noComputer : bot.machineID }
        for id in Set(bots.map(computer)) { store.setHostState(environmentID: id, machineLabel: id, isOnline: true) }
        // Rosters saved by an older version do not say which bot is the main one. There it came first.
        let isMarked = bots.contains { $0.isMain != nil }
        let guess = isMarked ? nil : bots.first { $0.id == "bot-main" } ?? bots.first
        store.hydrateHotShellBots(scopeKey: "__all__", wireBots: bots.map { bot in
            [
                "id": bot.id, "environmentId": computer(bot), "name": bot.name,
                "isMain": bot.isMain ?? (bot.id == guess?.id && bot.machineID == guess?.machineID),
            ]
        }, nowMs: now)
        return store
    }

    private static func request(_ pinnedIDs: [String]?, _ hiddenIDs: [String], showAll: Bool) -> [String: Any] {
        var request: [String: Any] = ["schemaVersion": 1, "scopeKey": "__all__", "style": "phone", "hiddenKeys": hiddenIDs, "showAll": showAll]
        request["pinnedKeys"] = pinnedIDs
        return request
    }

    private struct Answer: Decodable {
        struct Roster: Decodable { let entries: [Row] }
        struct Row: Decodable {
            let key: String, botId: String, environmentId: String
            let isMain: Bool
        }
        struct Sections: Decodable {
            let defaultPinnedKeys: [String], pinnedKeys: [String], unpinnedKeys: [String], visibleUnpinnedKeys: [String], hiddenKeys: [String]
            let foldedUnpinnedCount: Int
            let canPinMore: Bool, collapsible: Bool
        }
        let roster: Roster
        let sections: Sections
    }

    private struct PinChange: Decodable {
        let changed: Bool
        let pinnedKeys: [String]
    }
}
