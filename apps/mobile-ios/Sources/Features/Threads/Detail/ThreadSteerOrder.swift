import Foundation

/// Where a steer sits among the rows of its run. A port of `packages/contracts-rs/src/steerOrder.ts`, which the web and
/// React Native clients share.
///
/// A steer shows below everything already on screen when it was sent, the answer streaming at that moment included, and
/// above everything the agent produces after it. The log alone cannot say so: an item is logged when it completes, so an
/// answer that streamed before the steer and finished after it is logged after it. The client therefore notes when each
/// live row and each message it sent first showed. Without those marks the log decides, with the item's start time.
struct ThreadSteerOrderFacts: Equatable, Sendable {
    /// The last log line held when something showed, then its rank among this client's marks.
    struct Mark: Equatable, Comparable, Sendable {
        let afterSeq: UInt64
        let tick: Int

        static func < (a: Mark, b: Mark) -> Bool {
            a.afterSeq != b.afterSeq ? a.afterSeq < b.afterSeq : a.tick < b.tick
        }
    }

    struct Birth: Equatable, Sendable {
        /// When it showed live on this phone.
        var seen: Mark?
        /// The log line it came with, before any live mark taken after that line.
        var line: Mark?
        /// Rows: when the item started. Steers: the time of the steer line.
        var at: Date?
    }

    struct ItemKey: Hashable, Sendable {
        let runID: String?
        let itemID: String
    }

    var items: [ItemKey: Birth] = [:]
    var steers: [String: Birth] = [:]
    var activeRunID: String?
    /// The item behind the feed's one streaming row, which has an id of its own.
    var streamingItemID: String?

    static let empty = ThreadSteerOrderFacts()

    /// Whether a row showed before a steer, or nil when unknown; the row then stays where it is.
    static func showedBefore(_ row: Birth, _ steer: Birth) -> Bool? {
        guard let steerAt = steer.seen ?? steer.line else { return nil }
        if let seen = row.seen { return seen < steerAt }
        if let line = row.line, line < steerAt { return true }
        if let started = row.at, let sent = steer.at { return started < sent }
        return row.line != nil ? false : nil
    }

    static func collect(
        lines: [[String: Any]], running: [LiveRunningToolItem] = [], marks: ThreadFirstSeenMarks = .init(),
        activeRunID: String?, streamingItemID: String?
    ) -> ThreadSteerOrderFacts {
        let text = ThreadTurnControlState.text
        func date(_ value: Any?) -> Date? {
            (value as? String).flatMap(LiveGoatCoreClientFrames.parseRFC3339Ms).map { Date(timeIntervalSince1970: Double($0) / 1000) }
        }
        var facts = ThreadSteerOrderFacts(activeRunID: activeRunID, streamingItemID: streamingItemID)
        var requestIDs: [String: String] = [:]
        // A steer shows from its first steer line.
        func steerLine(_ inputID: String?, _ line: [String: Any]) {
            guard let inputID, facts.steers[inputID] == nil else { return }
            let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) ?? 0
            facts.steers[inputID] = Birth(seen: nil, line: Mark(afterSeq: seq, tick: -1), at: date(line["at"]))
        }
        for line in lines {
            let inputID = text(line["inputId"])
            switch line["type"] as? String {
            case "checkpoint":
                for input in ((line["fold"] as? [String: Any])?["steeredInputs"] as? [[String: Any]]) ?? [] {
                    steerLine(text(input["inputId"]), line)
                }
            case "input.accepted":
                if let inputID { requestIDs[inputID] = text(line["clientRequestId"]) }
                if line["mode"] as? String == "steer" { steerLine(inputID, line) }
            case "input.changed":
                if line["mode"] as? String == "steer" { steerLine(inputID, line) }
            case "input.steering":
                steerLine(inputID, line)
            case "input.delivered":
                if line["as"] as? String == "steer" {
                    if line["outcome"] as? String == "accepted" { steerLine(inputID, line) }
                } else if let inputID {
                    // It started a turn of its own.
                    facts.steers[inputID] = nil
                }
            case "item.completed":
                guard let item = line["item"] as? [String: Any], let id = text(item["id"]),
                      let runID = text(line["runId"]) ?? text(item["runId"]) else { continue }
                let seq = LiveGoatCoreClientProjections.uint64Value(line["seq"]) ?? 0
                let key = ItemKey(runID: runID, itemID: id)
                let birth = Birth(seen: marks.items[key], line: Mark(afterSeq: seq, tick: -1), at: date(item["startedAt"]))
                if facts.items[key] == nil { facts.items[key] = birth }
                // The feed names some rows by their message.
                if let messageID = text(item["messageId"]), messageID != id {
                    let alias = ItemKey(runID: runID, itemID: messageID)
                    if facts.items[alias] == nil { facts.items[alias] = birth }
                }
            default:
                continue
            }
        }
        guard !facts.steers.isEmpty else { return .empty }
        for (inputID, requestID) in requestIDs { facts.steers[inputID]?.seen = marks.sends[requestID] }
        for tool in running {
            let key = ItemKey(runID: tool.runID ?? activeRunID, itemID: tool.itemID)
            if facts.items[key] == nil { facts.items[key] = Birth(seen: marks.items[key], line: nil, at: tool.startedAt) }
        }
        for (key, mark) in marks.items where facts.items[key] == nil { facts.items[key] = Birth(seen: mark, line: nil, at: nil) }
        return facts
    }

    /// The feed with each steer below the rows of its run that showed before it and above those that showed after it.
    func ordering(_ source: ThreadFeedSource) -> ThreadFeedSource {
        guard !steers.isEmpty else { return source }
        var entries = source.entries
        var changed = false
        for steer in source.entries.filter(isSteer) {
            guard let at = entries.firstIndex(where: { $0.id == steer.id }), let steerBirth = steers[steer.id],
                  let runID = Self.runID(steer) ?? activeRunID else { continue }
            var above: [ThreadFeedSourceEntry] = [], below: [ThreadFeedSourceEntry] = []
            var before: [ThreadFeedSourceEntry] = [], after: [ThreadFeedSourceEntry] = []
            for (index, entry) in entries.enumerated() where index != at {
                let showedBefore = rowRunID(entry) == runID ? birth(of: entry).flatMap { Self.showedBefore($0, steerBirth) } : nil
                if index > at {
                    if showedBefore == true { above.append(entry) } else { after.append(entry) }
                } else {
                    if showedBefore == false { below.append(entry) } else { before.append(entry) }
                }
            }
            guard !above.isEmpty || !below.isEmpty else { continue }
            entries = before + above + [entries[at]] + below + after
            changed = true
        }
        guard changed else { return source }
        return ThreadFeedSource(
            entries: entries, latestRun: source.latestRun, activeWorkStartedAt: source.activeWorkStartedAt,
            runlessWorkActive: source.runlessWorkActive
        )
    }

    private func isSteer(_ entry: ThreadFeedSourceEntry) -> Bool {
        guard case .message(let message) = entry else { return false }
        return message.item.role == .user && steers[message.id] != nil
    }

    private func birth(of entry: ThreadFeedSourceEntry) -> Birth? {
        if isSteer(entry) { return steers[entry.id] }
        guard let itemID = entry.id == "streaming-tail" ? streamingItemID : entry.id else { return nil }
        return items[ItemKey(runID: rowRunID(entry), itemID: itemID)]
    }

    /// The live row belongs to the running turn even when the feed has not named it yet.
    private func rowRunID(_ entry: ThreadFeedSourceEntry) -> String? {
        Self.runID(entry) ?? (entry.id == "streaming-tail" || isSteer(entry) ? activeRunID : nil)
    }

    private static func runID(_ entry: ThreadFeedSourceEntry) -> String? {
        switch entry {
        case .message(let message): message.runID
        case .activity(let activity): activity.runID
        case .item(let item): item.runID
        }
    }
}

/// When live rows and this phone's own messages first showed in one thread (RN `firstSeen`).
struct ThreadFirstSeenMarks: Equatable, Sendable {
    typealias Mark = ThreadSteerOrderFacts.Mark
    var items: [ThreadSteerOrderFacts.ItemKey: Mark] = [:]
    var sends: [String: Mark] = [:]

    mutating func keepNewest(_ limit: Int) {
        guard items.count + sends.count > limit,
              let oldest = (items.values.map(\.tick) + sends.values.map(\.tick)).min() else { return }
        items = items.filter { $0.value.tick != oldest }
        sends = sends.filter { $0.value.tick != oldest }
    }
}
