import SwiftUI

/// How a message relates to a steer (RN `userMessageIntentBadge.ts`).
public enum ThreadMessageSteer: Sendable, Equatable, Hashable {
    /// The running turn took it. `promoted` means it was queued first.
    case steered(promoted: Bool)
    /// Sent into the running turn, but the agent has not read it yet.
    case waiting
    /// A reply that stopped because a steer arrived.
    case cutOff

    /// The steer state of each message, by message id, from the thread's log.
    static func collect(from lines: [[String: Any]]) -> [String: ThreadMessageSteer] {
        let text = ThreadTurnControlState.text
        var states: [String: ThreadMessageSteer] = [:]
        var sending: Set<String> = [], promoted: Set<String> = [], steeredRuns: Set<String> = []
        var interruptedReplies: [(id: String, runID: String)] = []
        var activeRunID: String?

        func settle() {
            for id in sending { states[id] = nil }
            sending = []
            for (id, state) in states where state == .waiting { states[id] = .steered(promoted: promoted.contains(id)) }
        }

        for line in lines {
            let inputID = text(line["inputId"]), runID = text(line["runId"])
            switch (line["type"] as? String) ?? "" {
            case "checkpoint":
                guard let fold = line["fold"] as? [String: Any] else { continue }
                activeRunID = text(fold["activeRunId"])
                for key in ["steeredInputs", "pendingSteers"] {
                    for item in (fold[key] as? [[String: Any]]) ?? [] {
                        guard let id = text(item["inputId"]) else { continue }
                        states[id] = .waiting
                        if key == "pendingSteers" { sending.insert(id) }
                    }
                }
            case "input.changed":
                if let inputID, (line["mode"] as? String) == "steer" { promoted.insert(inputID) }
            case "input.steering":
                guard let inputID else { continue }
                states[inputID] = .waiting
                sending.insert(inputID)
            case "input.delivered":
                guard let inputID, (line["as"] as? String) == "steer" else { continue }
                sending.remove(inputID)
                if (line["outcome"] as? String) == "accepted" {
                    states[inputID] = .waiting
                    if let runID = runID ?? activeRunID { steeredRuns.insert(runID) }
                } else {
                    states[inputID] = nil
                }
            case "input.steer_read":
                if let inputID { states[inputID] = .steered(promoted: promoted.contains(inputID)) }
            case "run.started":
                settle()
                activeRunID = runID
            case "run.finished":
                settle()
                // The person stopped the turn, so the reply was not cut off by a steer.
                if ["interrupted", "stopped_by_person"].contains((line["outcome"] as? String) ?? ""), let runID,
                   let last = interruptedReplies.last, last.runID == runID { interruptedReplies.removeLast() }
                activeRunID = nil
            case "item.completed":
                guard let item = line["item"] as? [String: Any], let id = text(item["id"]) else { continue }
                let itemRun = runID ?? text(item["runId"]) ?? activeRunID
                switch (item["type"] as? String) ?? "" {
                case "user_message":
                    let messageID = text(item["messageId"]) ?? id
                    let intent = item["inputIntent"] as? String
                    guard intent == "steer" || intent == "promoted_queued_to_steer" else { continue }
                    if intent == "promoted_queued_to_steer" { promoted.insert(messageID) }
                    if let itemRun { steeredRuns.insert(itemRun) }
                    if (item["status"] as? String) == "pending" {
                        states[messageID] = .waiting
                    } else if states[messageID] == nil {
                        states[messageID] = .steered(promoted: promoted.contains(messageID))
                    }
                case "assistant_message":
                    if (item["status"] as? String) == "interrupted", let itemRun { interruptedReplies.append((id, itemRun)) }
                default:
                    continue
                }
            default:
                continue
            }
        }
        for reply in interruptedReplies where steeredRuns.contains(reply.runID) { states[reply.id] = .cutOff }
        return states
    }

    public func label(locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .steered: return GoatL10n.sourceTextInContext("message-steer", "Steer", locale: locale)
        case .waiting: return GoatL10n.sourceText("Steer · waiting to be read", locale: locale)
        case .cutOff: return GoatL10n.sourceText("Cut off by a steer", locale: locale)
        }
    }

    public func accessibilityLabel(locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .steered(promoted: false):
            return GoatL10n.sourceText("Steered the active turn", locale: locale)
        case .steered(promoted: true):
            return GoatL10n.sourceText("Originally queued, then promoted to steer the active turn", locale: locale)
        case .waiting:
            return GoatL10n.sourceText("Steer waiting for the agent to read it after the running command finishes", locale: locale)
        case .cutOff:
            return GoatL10n.sourceText("This reply stopped because a new message steered the turn", locale: locale)
        }
    }
}

extension Array where Element == ThreadMessageItem {
    func markingSteers(from lines: [[String: Any]]) -> [ThreadMessageItem] {
        let states = ThreadMessageSteer.collect(from: lines)
        guard !states.isEmpty else { return self }
        return map { message in states[message.id].map { message.replacing(steer: $0) } ?? message }
    }
}

/// The steer state in a message's meta row, in the same quiet ink as its time.
struct ThreadSteerBadgeView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let steer: ThreadMessageSteer

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Text(steer.label(locale: effectiveLocale))
            .font(ThreadRNFeedStyle.footerTimestampFont)
            .foregroundStyle(ThreadRNFeedStyle.footerSecondaryInk(for: palette).color)
            .lineLimit(1)
            .padding(.trailing, 4)
            .accessibilityLabel(steer.accessibilityLabel(locale: effectiveLocale))
    }
}
