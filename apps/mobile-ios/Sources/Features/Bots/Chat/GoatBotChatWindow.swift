import Foundation

/// Where a row comes from in the computer's log. It says nothing about what the row shows, so it never makes two rows differ.
struct GoatBotRowOrigin: Sendable, Equatable, Hashable {
    /// The line's place in the log. Nil for a row that no page brought.
    var seq: UInt64?
    var runID: String?
    /// The line repeats a reply for the person ("user.notified" of the session).
    var isCopy = false
    /// The ID a person's message left its phone or computer with.
    var clientRequestID: String?

    static func == (_: Self, _: Self) -> Bool { true }
    func hash(into _: inout Hasher) {}
}

/// The order in which newest pages were taken from the store. Loads and the live stream read side by side and finish in any order.
enum GoatBotReadOrder {
    private final class Counter: @unchecked Sendable {
        let lock = NSLock()
        var last: UInt64 = 0
    }

    private static let counter = Counter()

    /// Takes a page and numbers it in one step, so a higher number never has older lines.
    static func numbered(_ take: () -> ThreadParsedPage) -> (page: ThreadParsedPage, order: UInt64) {
        counter.lock.withLock {
            counter.last += 1
            return (take(), counter.last)
        }
    }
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
        let messageID = GoatQuoteLog.messageID(of: entry)
        for index in first..<rows.count {
            rows[index].origin = origin
            if rows[index].isQuotable { rows[index].hostMessageID = messageID }
        }
    }
}

extension GoatBotChatSnapshot {
    /// The computer has lines and could not decode any of this page. That says nothing about the rows on screen.
    var hasNoLines: Bool { isWindow && rows.isEmpty && oldestSeq == nil && hasMoreHistory }
}

extension GoatBotChatRow {
    /// Between the last message read before a hole and the first one after it.
    static func historyGap(after row: GoatBotChatRow) -> GoatBotChatRow {
        GoatBotChatRow(id: "history-gap:\(row.id)", kind: .historyGap, text: "", createdAt: row.createdAt)
    }

    /// Says something about the chat and is nobody's message.
    var isDivider: Bool { kind == .sessionCleared || kind == .historyGap }
}

extension GoatBotFullViewModel {
    func windowRows(after page: GoatBotChatSnapshot, isOlder: Bool) -> [GoatBotChatRow] {
        Self.windowRows(
            rows, taking: page, isOlder: isOlder, turnRunning: isOlder ? turnRunning : page.turnRunning,
            baselineCounts: optimisticBaselineUserCountByKey, sentAfter: optimisticNewestSeqByKey, heldUpTo: newestSeq
        )
    }

    /// Shows the window and notes where it starts and ends.
    func take(window page: GoatBotChatSnapshot, rows next: [GoatBotChatRow], isOlder: Bool = false) {
        guard !page.hasNoLines else { return }
        // Until the missing lines are here, what was read before them ends where it did.
        if !page.isGapClosing, let newest = page.newestSeq {
            // An answer that was overtaken takes the chat back to its own last line. A page the reader asked for keeps the later rows.
            newestSeq = isOlder ? max(newest, newestSeq ?? 0) : newest
        }
        // Rows left out for their number are read again from the first one that stays.
        guard !replaceRows(next) else { return }
        if hasMoreHistory != page.hasMoreHistory { hasMoreHistory = page.hasMoreHistory }
        if oldestSeq != page.oldestSeq { oldestSeq = page.oldestSeq }
    }

    /// The rows after a page that has every line from its first one to the newest. It replaces all it covers. What was read before it,
    /// the reply being written and unsent messages stay. `heldUpTo` is the last line read before: when the page starts further on, lines
    /// between are missing and nothing would say so. Then the earlier rows go, and scrolling up reads them again.
    ///
    /// `isOlder` is true for a page the reader asked for. It knows nothing of what came while it was on its way.
    static func windowRows(
        _ held: [GoatBotChatRow], taking page: GoatBotChatSnapshot, isOlder: Bool, turnRunning: Bool,
        baselineCounts: [String: Int], sentAfter: [String: UInt64], heldUpTo: UInt64? = nil
    ) -> [GoatBotChatRow] {
        guard !page.hasNoLines else { return held }
        let start = page.oldestSeq ?? 0, ids = Set(page.rows.map(\.id))
        let isBroken = !page.isGapClosing && (heldUpTo.map { start > $0 + 1 } ?? false)
        var before: [GoatBotChatRow] = [], covered: [GoatBotChatRow] = []
        var isAfterHole = false
        for row in held {
            // The hole next to the page is marked again below. One further up stays marked while the computer still closes holes.
            if row.kind == .historyGap { isAfterHole = page.isGapClosing; continue }
            guard let seq = row.origin.seq, seq < start else { covered.append(row); continue }
            guard !isBroken, !ids.contains(row.id) else { continue }
            if isAfterHole, let last = before.last { before.append(.historyGap(after: last)) }
            isAfterHole = false
            before.append(row)
        }
        var incoming = page.rows
        if isOlder {
            incoming += covered.filter { row in
                guard !ids.contains(row.id) else { return false }
                if let seq = row.origin.seq { return page.newestSeq.map { seq > $0 } ?? false }
                return row.kind == .bot && !row.isStreaming
                    && !page.rows.contains { $0.kind == .bot && isSame($0, row) }
            }
        }
        var latest = reconcileSnapshotRows(
            existing: covered, incoming: incoming, hasMoreHistory: false, turnRunning: turnRunning, hasLoadedOlderPages: false,
            baselineCounts: baselineCounts, sentAfter: sentAfter, keepsSent: isOlder
        )
        if isOlder {
            // What the page does not know stands after it, in the order it had.
            let places = Dictionary(covered.enumerated().map { ($1.id, $0) }, uniquingKeysWith: { $1 })
            let later = latest.filter { !ids.contains($0.id) }.sorted { places[$0.id] ?? .max < places[$1.id] ?? .max }
            latest = latest.filter { ids.contains($0.id) } + later
        }
        let gap = page.isGapClosing && !latest.isEmpty ? before.last.map { [GoatBotChatRow.historyGap(after: $0)] } ?? [] : []
        return before + gap + withoutCopies(latest, of: before)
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
