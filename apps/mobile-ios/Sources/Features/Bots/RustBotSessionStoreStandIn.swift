#if !canImport(GoatClientCore)
import Foundation

/// Answers for builds without the shared core, such as swift test on a Mac. It takes and returns the JSON of
/// crates/goat2-client-core/src/domains/bot_session. Build29SharedCoreTests holds it to the core's own fixture.
final class RustBotSessionStoreStandIn: @unchecked Sendable {
    typealias Object = [String: Any]

    private struct Computer {
        var isOnline = false
        var isReady = false
        var saved: [Object] = []
        var live: [String: Object] = [:]
        var cards: [String: Object] = [:]
    }

    private let lock = NSLock()
    private var computers: [String: Computer] = [:]

    func setHostState(_ id: String, isOnline: Bool) {
        lock.withLock {
            computers[id, default: Computer()].isOnline = isOnline
            if !isOnline {
                computers[id]?.isReady = false
                computers[id]?.live = [:]
            }
        }
    }

    func hydrate(_ payload: String) -> Int {
        let bots = LiveGoatCoreClientProjections.parseJSONObject(payload)?["bots"] as? [Object] ?? []
        let byComputer = Dictionary(grouping: bots.filter { !Self.text($0["environmentId"]).isEmpty }) { Self.text($0["environmentId"]) }
        return lock.withLock {
            var count = 0
            for (id, bots) in byComputer {
                var seen: Set<String> = []
                let unique = bots.filter { seen.insert(Self.text($0["id"])).inserted }
                computers[id, default: Computer()].saved = unique
                count += unique.count
            }
            return count
        }
    }

    /// Early card frames never clear saved bots or the syncing state (IMG_3526).
    func ingest(_ id: String, _ frame: Object) {
        lock.withLock {
            var computer = computers[id] ?? Computer()
            switch frame["type"] as? String {
            case "cards_reset": (computer.live, computer.cards, computer.isReady) = ([:], [:], false)
            case "cards_caught_up": computer.isReady = true
            case "bot_changed": Self.keep(frame["bot"] as? Object, in: &computer)
            case "bot_removed": computer.live[Self.text(frame["botId"])] = nil
            case "bot_roster":
                computer.live = [:]
                for bot in frame["bots"] as? [Object] ?? [] { Self.keep(bot, in: &computer) }
                computer.isReady = true
            case "card_changed", "cards_changed":
                for card in frame["cards"] as? [Object] ?? [frame["card"] as? Object ?? [:]] {
                    let thread = Self.text(card["threadId"] ?? card["id"])
                    if !thread.isEmpty { computer.cards[thread] = card }
                }
            default: break
            }
            computers[id] = computer
        }
    }

    private static func keep(_ bot: Object?, in computer: inout Computer) {
        let id = text(bot?["botId"] ?? bot?["id"])
        if !id.isEmpty { computer.live[id] = bot }
    }

    func isSyncing(_ scope: String) -> Bool {
        lock.withLock { inScope(scope).contains { $0.value.isOnline && !$0.value.isReady } }
    }

    // MARK: Roster

    func roster(_ scope: String) -> Object {
        let scoped = lock.withLock { inScope(scope) }
        var entries: [Object] = scoped.flatMap { id, computer in
            computer.live.isEmpty
                ? computer.saved.map { Self.entry($0, computerID: id, activity: computer.isOnline ? "idle" : "offline") }
                : computer.live.values.map { Self.entry($0, computerID: id, cards: computer.cards) }
        }
        entries.sort { Self.order($0).lexicographicallyPrecedes(Self.order($1)) }
        let held = Dictionary(grouping: entries) { Self.text($0["botId"]) }
        for index in entries.indices {
            let id = Self.text(entries[index]["botId"])
            let isShared = (held[id]?.count ?? 0) > 1 && !id.contains("::")
            entries[index]["key"] = isShared ? Self.text(entries[index]["environmentId"]) + "::" + id : id
        }
        return ["schemaVersion": 1, "entries": entries]
    }

    private static func order(_ entry: Object) -> [String] {
        [entry["isMain"] as? Bool == true ? "0" : "1", text(entry["name"]).lowercased(), text(entry["environmentId"]), text(entry["botId"])]
    }

    private static func entry(_ bot: Object, computerID: String, activity: String) -> Object {
        var entry: Object = [
            "botId": text(bot["botId"] ?? bot["id"]), "environmentId": computerID, "name": text(bot["name"]), "activity": activity,
            "isMain": bot["role"] as? String == "main" || bot["isMain"] as? Bool == true, "unreadCount": 0,
        ]
        entry["lastActivityAtMs"] = bot["lastActivityAtMs"]
        return entry
    }

    /// The session and the open tabs count, each chat once.
    private static func entry(_ bot: Object, computerID: String, cards: [String: Object]) -> Object {
        let session = text(bot["sessionThreadId"])
        let tabs = (bot["chatTabs"] as? [Object] ?? []).filter { text($0["closedAt"]).isEmpty }.map { text($0["threadId"]) }
        let open = Set([session] + tabs).compactMap { cards[$0] }.filter { $0["isArchived"] as? Bool != true }
        let running = open.filter(isRunning)
        let waits = open.contains { $0["status"] as? String == "needs_you" || $0["needsYou"] is Object }
        var entry = entry(bot, computerID: computerID, activity: waits ? "needs_you" : running.isEmpty ? "idle" : "working")
        entry["unreadCount"] = open.reduce(0) { $0 + max($1["openAsks"] as? Int ?? 0, $1["unread"] as? Bool == true ? 1 : 0) }
        entry["startedAtMs"] = cards[session]?["activeRunStartedAtMs"] ?? running.compactMap { $0["activeRunStartedAtMs"] as? Int }.min()
        // Else when the bot was made. An empty tab does not count.
        entry["lastActivityAtMs"] = open.compactMap { $0["lastActivityAtMs"] as? Int }.max()
            ?? cards[session].flatMap { $0["isArchived"] as? Bool == true ? nil : $0["createdAtMs"] as? Int }
        return entry
    }

    private static func isRunning(_ card: Object) -> Bool {
        if !text(card["activeRunId"]).isEmpty || card["isRunning"] as? Bool == true { return true }
        return switch card["status"] as? String {
        case "running", "working": true
        case "queued": (card["workspace"] as? Object)?["preparation"] as? String != "failed"
        default: false
        }
    }

    // MARK: Sections and pins

    func rosterView(_ request: Object) -> Object {
        let roster = roster(Self.text(request["scopeKey"]))
        return ["schemaVersion": 1, "roster": roster, "sections": Self.sections(rows: roster["entries"] as? [Object] ?? [], request)]
    }

    static func sections(rows: [Object], _ request: Object) -> Object {
        var seen: Set<String> = []
        let rows = rows.filter { !text($0["key"]).isEmpty && seen.insert(text($0["key"])).inserted }
        let main = mainKey(rows), keys = rows.map { text($0["key"]) }
        let hides = request["hiddenKeys"] as? [String] ?? []
        let hidden = keys.filter { $0 != main && hides.contains($0) }, shown = keys.filter { !hidden.contains($0) }
        let defaults = Array(shown.prefix(3))
        let chosen = request["pinnedKeys"] as? [String] ?? defaults
        let pinned = Array((shown.filter { $0 == main } + shown.filter { $0 != main && chosen.contains($0) }).prefix(6))
        // Newest first, bots without a time last. Equal times keep roster order.
        let times = Dictionary(rows.map { (text($0["key"]), $0["lastActivityAtMs"] as? Int ?? .min) }, uniquingKeysWith: { first, _ in first })
        let unpinned = shown.filter { !pinned.contains($0) }.enumerated()
            .sorted { (times[$1.element] ?? .min, $0.offset) < (times[$0.element] ?? .min, $1.offset) }.map(\.element)
        let visible = request["showAll"] as? Bool == true ? unpinned : Array(unpinned.prefix(6))
        return [
            "defaultPinnedKeys": defaults, "pinnedKeys": pinned, "foldedPinnedCount": 0, "unpinnedKeys": unpinned, "visibleUnpinnedKeys": visible,
            "foldedUnpinnedCount": unpinned.count - visible.count, "hiddenKeys": hidden, "canPinMore": pinned.count < 6, "collapsible": unpinned.count > 6,
        ]
    }

    func pinChange(_ request: Object, key: String, pinned: Bool) -> Object {
        let rows = roster(Self.text(request["scopeKey"]))["entries"] as? [Object] ?? []
        let sections = Self.sections(rows: rows, request), keys = rows.map { Self.text($0["key"]) }
        let hidden = sections["hiddenKeys"] as? [String] ?? []
        var saved = (request["pinnedKeys"] as? [String] ?? sections["defaultPinnedKeys"] as? [String] ?? []).filter(keys.contains)
        guard key != Self.mainKey(rows), keys.contains(key), saved.contains(key) != pinned, !pinned || sections["canPinMore"] as? Bool == true else {
            return ["schemaVersion": 1, "changed": false, "pinnedKeys": request["pinnedKeys"] as? [String] ?? []]
        }
        if pinned { saved.append(key) } else { saved.removeAll { $0 == key } }
        while saved.count > 6 { saved.remove(at: saved.firstIndex(where: hidden.contains) ?? 0) }
        return ["schemaVersion": 1, "changed": true, "pinnedKeys": saved]
    }

    private static func mainKey(_ rows: [Object]) -> String? { rows.first { $0["isMain"] as? Bool == true }.map { text($0["key"]) } }

    private func inScope(_ scope: String) -> [String: Computer] {
        scope.isEmpty || scope == "__all__" ? computers : computers.filter { $0.key == scope }
    }

    private static func text(_ value: Any?) -> String { (value as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }
}
#endif
