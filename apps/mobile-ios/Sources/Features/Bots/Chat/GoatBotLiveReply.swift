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
    private var finishedRowIDs: Set<String> = []
    private var ended: [Ended] = []
    /// The page brought this message before its last pieces came. They add nothing.
    private var endedByPage: String?

    /// Whether the text can stand in a page that was just read.
    var isReadable: Bool { itemID != nil && !text.isEmpty && !isHidden && !isLeftOver && (isShown || (!isIncomplete && !isSilent)) }
    private var isSilent: Bool { GoatBotPageProjection.isSuppressedStreamingBotText(text) }

    mutating func receive(_ piece: GoatBotReplyPiece, now: Date) -> [GoatBotStreamEvent] {
        if let endedByPage, piece.itemID == endedByPage {
            if piece.isFinal { self.endedByPage = nil }
            return []
        }
        var events: [GoatBotStreamEvent] = []
        if !piece.text.isEmpty {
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
        return isShown ? [.appendText(rowID: rowID, offset: end, text: fresh)] : show()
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
        finishedRowIDs = Set(snapshot.rows.filter { $0.kind == .bot && !$0.isStreaming }.map(\.id))
        var page = snapshot
        var place = page.rows.lastIndex { $0.kind == .bot && $0.isStreaming }
        let lastWords = place == nil ? Self.trimmed(page.rows.last(where: { $0.kind == .bot })?.text) : nil
        ended.removeAll {
            $0.isInNextPage || isHidden || finishedRowIDs.contains($0.row.id) || lastWords == Self.trimmed($0.row.text)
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
        if rowID == itemID, finishedRowIDs.contains(itemID) {
            // The page has the finished message.
            page.rows.removeAll { $0.id == Self.tailID }
            endedByPage = itemID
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
        if let lastWords, lastWords == Self.trimmed(text) {
            // The page has these words under another id. More of the reply shows it again.
            isShown = false
            return [.snapshot(page)]
        }
        let row = GoatBotChatRow(id: rowID, kind: .bot, text: text, createdAt: startedAt, isStreaming: true)
        if let place { page.rows[place] = row } else { page.rows.append(row) }
        knownRowIDs.insert(rowID)
        isShown = true
        // The page may be from before the first word, when the bot was still thinking.
        page.liveStatus = .working
        return [.snapshot(page)]
    }

    private mutating func begin(_ id: String, now: Date) {
        end()
        endedByPage = nil
        itemID = id
        rowID = id
        let taken = finishedRowIDs.union(ended.map(\.row.id))
        while taken.contains(rowID) { rowID += "#live" }
        startedAt = now
    }

    private mutating func finish() -> [GoatBotStreamEvent] {
        defer { end() }
        guard isShown else { return [] }
        ended.append(Ended(row: GoatBotChatRow(id: rowID, kind: .bot, text: text, createdAt: startedAt)))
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
        if isShown { return [.replaceText(rowID: rowID, text: text)] }
        isShown = true
        var events: [GoatBotStreamEvent] = []
        if rowID != Self.tailID, knownRowIDs.remove(Self.tailID) != nil { events.append(.removeRow(rowID: Self.tailID)) }
        if knownRowIDs.insert(rowID).inserted {
            events.append(.insertRow(GoatBotChatRow(id: rowID, kind: .bot, text: text, createdAt: startedAt, isStreaming: true)))
        } else {
            events.append(.replaceText(rowID: rowID, text: text))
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
