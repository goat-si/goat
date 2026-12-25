import Foundation

/// One piece of a reply as the computer sends it.
struct GoatBotReplyPiece: Equatable, Sendable {
    let itemID: String?
    /// Where the piece starts in the reply, in UTF-16 units. A piece at 0 is the reply from its start.
    let offset: Int?
    let text: String
    let isFinal: Bool
}

/// The reply that is being written, built from its pieces. Rust also keeps the text, but as drawn blocks without their marks,
/// and after a return to a chat it has only the end, so its copy is not used.
struct GoatBotLiveReply {
    private static let tailID = "streaming-tail"

    /// A reply that ended after the page that is on its way was asked for.
    private struct Ended {
        let row: GoatBotChatRow
        let rowsBefore: Set<String>
        /// The page asked for next has the message: a reply ends with a line of the log.
        var isInNextPage = false
    }

    private(set) var itemID: String?
    /// The reply's row. Not the item's id when an earlier message has it: older computers use an id again in a later run.
    private var rowID = ""
    private(set) var text = ""
    private var length = 0
    private var startedAt = Date()
    private(set) var isShown = false
    /// A piece is missing, so what follows waits until the whole text comes again.
    private(set) var isIncomplete = false
    /// The run already gave its answer; what the agent still writes is not for the person.
    private var isHidden = false
    /// The page says no turn runs. Another piece shows the reply again.
    private var isLeftOver = false
    private var knownRowIDs: Set<String> = []
    /// The finished messages on the last page, by row.
    private var finishedTexts: [String: String] = [:]
    /// The finished messages that were there when the reply began. The same words in one of them are an earlier answer.
    private var rowsBefore: Set<String> = []
    /// The newest line of the log then. An older page can bring an earlier message with the reply's id.
    private var newestBefore: UInt64 = 0
    private var newestOnPage: UInt64 = 0
    private var ended: [Ended] = []

    /// Whether the text can stand in a page that was just read.
    var isReadable: Bool { itemID != nil && !text.isEmpty && !isHidden && !isLeftOver && (isShown || (!isIncomplete && !isSilent)) }
    private var isSilent: Bool { GoatBotPageProjection.isSuppressedStreamingBotText(text) }
    /// The row has the text as it came, so the next piece can be added to it.
    private var isRowWhole = true

    /// What the row shows: the text without an engine's own lines and leaked blocks, also ones that have only started.
    private var shownText: String {
        guard text.contains("::") || text.contains("<") || text.hasSuffix(":") else { return text }
        return ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(text, streaming: true)
    }

    mutating func receive(_ piece: GoatBotReplyPiece, now: Date) -> [GoatBotStreamEvent] {
        var events: [GoatBotStreamEvent] = []
        if !piece.text.isEmpty, !isOnPage(piece) {
            let id = piece.itemID ?? itemID ?? Self.tailID
            if id != itemID {
                events += finish()
                begin(id, now: now)
                isLeftOver = true
            }
            // Text says that the turn runs, also when an older page said it does not.
            if isLeftOver, !isHidden { events += [.turnRunning(true), .liveStatus(.working)] }
            isLeftOver = false
            events += place(piece)
        }
        if piece.isFinal { events += finish() }
        return events
    }

    /// Whether the page brought the finished message before this piece of it came. A piece with other words belongs to a new
    /// message with a used id.
    private func isOnPage(_ piece: GoatBotReplyPiece) -> Bool {
        guard let id = piece.itemID, id != itemID, let finished = finishedTexts[id] else { return false }
        let offset = piece.offset ?? 0
        if Self.dropping(offset, from: finished).hasPrefix(piece.text) { return true }
        // The page leaves engine directives out, so what follows one stands earlier there than its offset says.
        guard offset > 0 || piece.text.contains("::") else { return false }
        let words = Self.trimmed(ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(piece.text, streaming: true)) ?? ""
        return words.isEmpty || finished.contains(words)
    }

    private mutating func place(_ piece: GoatBotReplyPiece) -> [GoatBotStreamEvent] {
        let offset = piece.offset ?? length
        if offset == 0 {
            replaceText(piece.text)
            return show()
        }
        guard offset <= length else {
            isIncomplete = true
            return []
        }
        isIncomplete = false
        let fresh = Self.dropping(length - offset, from: piece.text)
        guard !fresh.isEmpty else { return [] }
        let end = length
        text += fresh
        length += fresh.utf16.count
        guard isShown else { return show() }
        let shown = shownText, wasWhole = isRowWhole
        isRowWhole = shown == text
        return wasWhole && isRowWhole ? [.appendText(rowID: rowID, offset: end, text: fresh)] : [.replaceText(rowID: rowID, text: shown)]
    }

    /// A page is asked for now. It has every reply that ended before.
    mutating func pageAsked() {
        for index in ended.indices { ended[index].isInNextPage = true }
    }

    /// A page that was read, with the reply as far as it is now.
    mutating func merge(_ snapshot: GoatBotChatSnapshot) -> [GoatBotStreamEvent] {
        isHidden = snapshot.hidesLiveReply
        knownRowIDs = LiveGoatCoreClient.reconcileStreamStateAfterSnapshot(
            currentActiveRowID: itemID == nil ? nil : rowID, currentActiveRowUTF16: length, snapshot: snapshot
        ).knownRowIDs
        finishedTexts = Dictionary(snapshot.rows.filter { $0.kind == .bot && !$0.isStreaming }.map { ($0.id, $0.text) }) { $1 }
        newestOnPage = snapshot.rows.compactMap(\.origin.seq).max() ?? newestOnPage
        let isEarlier = { [newestBefore] (row: GoatBotChatRow) in (row.origin.seq ?? .max) <= newestBefore }
        if let itemID, snapshot.rows.contains(where: { $0.id == itemID && $0.kind == .bot && isEarlier($0) }) {
            finishedTexts[itemID] = nil
            if rowID == itemID { rowID += "#live" }
        }
        var page = snapshot
        var place = page.rows.lastIndex { $0.kind == .bot && $0.isStreaming }
        let last = place == nil ? page.rows.last { $0.kind == .bot } : nil
        func isLast(_ words: String, _ before: Set<String>) -> Bool {
            last.map { !before.contains($0.id) && Self.trimmed($0.text) == Self.trimmed(words) } ?? false
        }
        ended.removeAll {
            $0.isInNextPage || isHidden || finishedTexts[$0.row.id] != nil || isLast($0.row.text, $0.rowsBefore)
        }
        if !ended.isEmpty {
            // A stand-in row is one of these, or the reply that is added below.
            if let stand = place, page.rows[stand].id == Self.tailID { page.rows.remove(at: stand); knownRowIDs.remove(Self.tailID) }
            let start = min(place ?? page.rows.count, page.rows.count)
            page.rows.insert(contentsOf: ended.map(\.row), at: start)
            knownRowIDs.formUnion(ended.map(\.row.id))
            place = nil
        }
        guard let itemID else { return [.snapshot(page)] }
        if rowID == itemID, finishedTexts[itemID] != nil {
            // The page has the finished message.
            page.rows.removeAll { $0.id == Self.tailID }
            end()
            return [.snapshot(page)]
        }
        let wasShown = isShown
        guard page.turnRunning, isReadable else {
            isShown = false
            if !page.turnRunning { isLeftOver = true }
            if isIncomplete, let place { page.rows.remove(at: place) }
            let gone: [GoatBotStreamEvent] = wasShown && isHidden ? [.removeRow(rowID: rowID)] : []
            return gone + [.snapshot(page)]
        }
        let shown = shownText
        if isLast(shown, rowsBefore) {
            // The page has these words under another id. More of the reply shows it again.
            isShown = false
            return [.snapshot(page)]
        }
        isRowWhole = shown == text
        let row = GoatBotChatRow(id: rowID, kind: .bot, text: shown, createdAt: startedAt, isStreaming: true)
        if let place { page.rows[place] = row } else { page.rows.append(row) }
        knownRowIDs.insert(rowID)
        isShown = true
        // The page may be from before the first word, when the bot was still thinking.
        page.liveStatus = .working
        return [.snapshot(page)]
    }

    private mutating func begin(_ id: String, now: Date) {
        end()
        itemID = id
        rowID = id
        rowsBefore = Set(finishedTexts.keys)
        newestBefore = newestOnPage
        let taken = rowsBefore.union(ended.map(\.row.id))
        while taken.contains(rowID) { rowID += "#live" }
        startedAt = now
    }

    private mutating func finish() -> [GoatBotStreamEvent] {
        defer { end() }
        guard isShown else { return [] }
        ended.append(Ended(row: GoatBotChatRow(id: rowID, kind: .bot, text: shownText, createdAt: startedAt), rowsBefore: rowsBefore))
        return [.finishRow(rowID: rowID)]
    }

    private mutating func end() {
        itemID = nil
        replaceText("")
        isShown = false
        isLeftOver = false
    }

    private mutating func replaceText(_ next: String) {
        text = next
        length = next.utf16.count
        isIncomplete = false
    }

    private mutating func show() -> [GoatBotStreamEvent] {
        guard isShown || (!isHidden && !isSilent) else { return [] }
        let shown = shownText
        isRowWhole = shown == text
        if isShown { return [.replaceText(rowID: rowID, text: shown)] }
        isShown = true
        var events: [GoatBotStreamEvent] = []
        if rowID != Self.tailID, knownRowIDs.remove(Self.tailID) != nil { events.append(.removeRow(rowID: Self.tailID)) }
        if knownRowIDs.insert(rowID).inserted {
            events.append(.insertRow(GoatBotChatRow(id: rowID, kind: .bot, text: shown, createdAt: startedAt, isStreaming: true)))
        } else {
            events.append(.replaceText(rowID: rowID, text: shown))
        }
        return events
    }

    private static func trimmed(_ value: String?) -> String? { value?.trimmingCharacters(in: .whitespacesAndNewlines) }

    /// Drops at least that many UTF-16 units and never splits a character's units.
    private static func dropping(_ count: Int, from value: String) -> String {
        guard count > 0 else { return value }
        let units = value.utf16
        guard var index = units.index(units.startIndex, offsetBy: count, limitedBy: units.endIndex) else { return "" }
        while index < units.endIndex, index.samePosition(in: value.unicodeScalars) == nil { index = units.index(after: index) }
        return String(value.unicodeScalars[index...])
    }
}
