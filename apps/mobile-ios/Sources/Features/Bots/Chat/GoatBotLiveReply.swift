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

    private(set) var itemID: String?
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

    /// Whether the text can stand in a page that was just read.
    var isReadable: Bool { itemID != nil && !text.isEmpty && !isHidden && !isLeftOver && (isShown || (!isIncomplete && !isSilent)) }
    private var isSilent: Bool { GoatBotPageProjection.isSuppressedStreamingBotText(text) }

    mutating func receive(_ piece: GoatBotReplyPiece, now: Date) -> [GoatBotStreamEvent] {
        var events: [GoatBotStreamEvent] = []
        if !piece.text.isEmpty {
            let id = piece.itemID ?? itemID ?? Self.tailID
            if id != itemID {
                if isShown, let itemID { events.append(.finishRow(rowID: itemID)) }
                begin(id, now: now)
                isLeftOver = true
            }
            // Text says that the turn runs, also when an older page said it does not.
            if isLeftOver, !isHidden { events += [.turnRunning(true), .liveStatus(.working)] }
            isLeftOver = false
            events += place(piece, id: id)
        }
        if piece.isFinal {
            if isShown, let itemID { events.append(.finishRow(rowID: itemID)) }
            end()
        }
        return events
    }

    private mutating func place(_ piece: GoatBotReplyPiece, id: String) -> [GoatBotStreamEvent] {
        let offset = piece.offset ?? length
        if offset == 0 {
            replaceText(piece.text)
            return show(id)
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
        return isShown ? [.appendText(rowID: id, offset: end, text: fresh)] : show(id)
    }

    /// A page that was read, with the reply as far as it is now.
    mutating func merge(_ snapshot: GoatBotChatSnapshot) -> [GoatBotStreamEvent] {
        isHidden = snapshot.hidesLiveReply
        knownRowIDs = LiveGoatCoreClient.reconcileStreamStateAfterSnapshot(
            currentActiveRowID: itemID, currentActiveRowUTF16: length, snapshot: snapshot
        ).knownRowIDs
        guard let itemID else { return [.snapshot(snapshot)] }
        var rows = snapshot.rows
        if rows.contains(where: { $0.id == itemID && !$0.isStreaming }) {
            // The page has the finished message.
            rows.removeAll { $0.id == Self.tailID }
            end()
            return [.snapshot(snapshot.replacingRows(rows))]
        }
        let wasShown = isShown
        let place = rows.lastIndex { $0.kind == .bot && $0.isStreaming }
        guard snapshot.turnRunning, isReadable else {
            isShown = false
            if !snapshot.turnRunning { isLeftOver = true }
            if isIncomplete, let place { rows.remove(at: place) }
            let gone: [GoatBotStreamEvent] = wasShown && isHidden ? [.removeRow(rowID: itemID)] : []
            return gone + [.snapshot(snapshot.replacingRows(rows))]
        }
        if place == nil, Self.trimmed(rows.last(where: { $0.kind == .bot })?.text) == Self.trimmed(text) {
            // The page has these words under another id. More of the reply shows it again.
            isShown = false
            return [.snapshot(snapshot)]
        }
        let row = GoatBotChatRow(id: itemID, kind: .bot, text: text, createdAt: startedAt, isStreaming: true)
        if let place { rows[place] = row } else { rows.append(row) }
        knownRowIDs.insert(itemID)
        isShown = true
        return [.snapshot(snapshot.replacingRows(rows))]
    }

    private mutating func begin(_ id: String, now: Date) {
        end()
        itemID = id
        startedAt = now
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

    private mutating func show(_ id: String) -> [GoatBotStreamEvent] {
        guard isShown || (!isHidden && !isSilent) else { return [] }
        if isShown { return [.replaceText(rowID: id, text: text)] }
        isShown = true
        var events: [GoatBotStreamEvent] = []
        if id != Self.tailID, knownRowIDs.remove(Self.tailID) != nil { events.append(.removeRow(rowID: Self.tailID)) }
        if knownRowIDs.insert(id).inserted {
            events.append(.insertRow(GoatBotChatRow(id: id, kind: .bot, text: text, createdAt: startedAt, isStreaming: true)))
        } else {
            events.append(.replaceText(rowID: id, text: text))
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

extension GoatBotChatSnapshot {
    func replacingRows(_ next: [GoatBotChatRow]) -> GoatBotChatSnapshot {
        var copy = self
        copy.rows = next
        return copy
    }
}
