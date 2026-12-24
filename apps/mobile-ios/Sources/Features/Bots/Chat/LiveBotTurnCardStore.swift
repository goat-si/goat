import Foundation

/// What thread cards say about a running turn that the app's card model leaves out: a pending Stop and how follow-ups
/// join. Only cards that say something are kept.
final class LiveBotTurnCardStore: @unchecked Sendable {
    struct Turn: Equatable {
        var stop: GoatBotStopState = .idle
        var collectsFollowUps = false
    }

    private let lock = NSLock()
    private var turns: [String: [String: Turn]] = [:]

    func turn(environmentID: String, threadID: String) -> Turn { lock.withLock { turns[environmentID]?[threadID] ?? Turn() } }

    func clear(environmentID: String) { lock.withLock { turns[environmentID] = nil } }

    /// True when a card changed what is known, so that the open chat reads it again.
    func handle(_ frameType: String, root: [String: Any], environmentID: String) -> Bool {
        let cards: [Any]
        switch frameType {
        case "card_changed": cards = (root["card"]).map { [$0] } ?? []
        case "cards_changed": cards = root["cards"] as? [Any] ?? []
        default: return false
        }
        return lock.withLock {
            var known = turns[environmentID] ?? [:]
            let before = known
            for card in cards {
                guard let card = card as? NSDictionary, let threadID = card["threadId"] as? String else { continue }
                let turn = Self.turn(card)
                known[threadID] = turn == Turn() ? nil : turn
            }
            guard known != before else { return false }
            turns[environmentID] = known
            return true
        }
    }

    /// BotChat.tsx:797-812: a Stop counts for the run it was asked for, or when background work ignored it.
    static func turn(_ card: NSDictionary) -> Turn {
        var turn = Turn(collectsFollowUps: card["followUpMode"] as? String == "collect")
        guard let stop = card["runStop"] as? NSDictionary else { return turn }
        let isUnanswered = stop["unresponsiveAt"] is String
        let isForThisRun = stop["runId"] as? String != nil && stop["runId"] as? String == card["activeRunId"] as? String
        guard isForThisRun || (isUnanswered && stop["background"] as? Bool == true) else { return turn }
        turn.stop = isUnanswered ? .notResponding : .stopping
        return turn
    }
}
