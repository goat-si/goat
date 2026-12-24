import Foundation

/// Where a row comes from in the computer's log. It says nothing about what the row shows, so it never makes two rows differ.
struct GoatBotRowOrigin: Sendable, Equatable, Hashable {
    /// The line's place in the log. Nil for a row that no page brought.
    var seq: UInt64?
    var runID: String?
    /// The line repeats a reply for the person ("user.notified" of the session).
    var isCopy = false

    static func == (_: Self, _: Self) -> Bool { true }
    func hash(into _: inout Hasher) {}
}

extension GoatBotPageProjection {
    /// Notes the line behind the rows it brought.
    static func note(_ entry: [String: Any], run: String?, in rows: inout [GoatBotChatRow], from first: Int) {
        guard first < rows.count else { return }
        let origin = GoatBotRowOrigin(
            seq: LiveGoatCoreClientProjections.uint64Value(entry["seq"]),
            runID: nonEmpty(entry["runId"]) ?? nonEmpty((entry["item"] as? [String: Any])?["runId"]) ?? run,
            isCopy: entry["type"] as? String == "user.notified" && nonEmpty(entry["source"])?.lowercased() == "session"
        )
        for index in first..<rows.count { rows[index].origin = origin }
    }
}

extension GoatBotFullViewModel {
    func windowRows(after page: GoatBotChatSnapshot, isOlder: Bool) -> [GoatBotChatRow] {
        Self.windowRows(
            rows, taking: page, isOlder: isOlder, turnRunning: isOlder ? turnRunning : page.turnRunning,
            baselineCounts: optimisticBaselineUserCountByKey, sentAfter: optimisticNewestSeqByKey
        )
    }

    /// The rows after a page that has every line from its first one to the newest. It replaces all it covers. What was read before it,
    /// the reply being written and unsent messages stay.
    ///
    /// `isOlder` is true for a page the reader asked for. It knows nothing of a reply that ended since the last live page.
    static func windowRows(
        _ held: [GoatBotChatRow], taking page: GoatBotChatSnapshot, isOlder: Bool, turnRunning: Bool,
        baselineCounts: [String: Int], sentAfter: [String: UInt64]
    ) -> [GoatBotChatRow] {
        let start = page.oldestSeq ?? 0, ids = Set(page.rows.map(\.id))
        var before: [GoatBotChatRow] = [], covered: [GoatBotChatRow] = []
        for row in held {
            if let seq = row.origin.seq, seq < start { if !ids.contains(row.id) { before.append(row) } } else { covered.append(row) }
        }
        var incoming = page.rows
        if isOlder {
            let ended = covered.filter { row in
                row.origin.seq == nil && row.kind == .bot && !row.isStreaming && !ids.contains(row.id)
                    && !page.rows.contains { $0.kind == .bot && isSame($0, row) }
            }
            incoming += ended
        }
        let latest = reconcileSnapshotRows(
            existing: covered, incoming: incoming, hasMoreHistory: false, turnRunning: turnRunning, hasLoadedOlderPages: false,
            baselineCounts: baselineCounts, sentAfter: sentAfter
        )
        return before + withoutCopies(latest, of: before)
    }

    /// The computer writes a reply twice, as the message and as a copy for the person. One page says it once by itself. Here the message
    /// was read earlier than the page that starts with its copy.
    static func withoutCopies(_ rows: [GoatBotChatRow], of before: [GoatBotChatRow]) -> [GoatBotChatRow] {
        guard rows.contains(where: { $0.origin.isCopy }) else { return rows }
        var messages = before.filter { $0.kind == .bot && !$0.origin.isCopy && $0.origin.runID != nil }
        return rows.filter { row in
            guard row.origin.isCopy, row.kind == .bot,
                  let index = messages.firstIndex(where: { $0.origin.runID == row.origin.runID && isSame($0, row) }) else { return true }
            messages.remove(at: index)
            return false
        }
    }

    private static func isSame(_ message: GoatBotChatRow, _ copy: GoatBotChatRow) -> Bool {
        GoatBotPageProjection.isFinalTextMirror(
            assistantText: GoatBotPageProjection.sanitizeBotReplyText(message.text), notifiedText: GoatBotPageProjection.sanitizeBotReplyText(copy.text)
        )
    }
}
