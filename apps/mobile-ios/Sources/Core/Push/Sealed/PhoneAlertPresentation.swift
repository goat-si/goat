import Foundation

/// Why an alert is shown and what it says, the same for the live connection and a sealed push. Kotlin has the same rules
/// (PhoneAlertPresentation.kt); both read crates/goat2-contracts/tests/fixtures/phone_alert_content_v1.json.
struct PhoneAlertFacts: Sendable, Equatable {
    var kind: String
    var title: String?
    var subtitle: String?
    var body: String?
    /// The kind of request, or why a run ended.
    var detail: String?
    /// The body is not the whole request.
    var bodyCut = false
    var hasRequest = false
    /// The conversation's name as this phone knows it, for a computer that does not send one.
    var localTitle: String?
}

enum PhoneAlertAction: String, Sendable, Equatable {
    case reply, approve, deny
}

struct PhoneAlertPresentation: Sendable, Equatable {
    let title: String
    let subtitle: String?
    let body: String
    /// Someone waits for an answer: it breaks through, and it always makes a sound.
    let isRequest: Bool
    let actions: [PhoneAlertAction]

    /// What an older computer sends in place of the text when its owner hides previews.
    private static let olderHiddenBody = "New update from GOAT"
    private static let maxBodyBytes = 240

    /// words looks a string key up in the caller's catalog.
    static func make(_ facts: PhoneAlertFacts, privacy: SealedPushPrivacy, words: (String) -> String) -> PhoneAlertPresentation {
        func word(_ key: String) -> String { words("phone_alert_" + key) }
        let isRequest = facts.kind == "needs_you"
        let isReply = facts.kind == "bot_reply"
        let hiddenBody = word(hiddenKey(facts.kind))
        let (text, shortened) = clean(facts.body)
        let title = nonEmpty(facts.title)
        // The computer's owner hides previews: no words came, or the older sentence for it.
        let hiddenByHost = title == nil && (text == nil || text == olderHiddenBody)
        guard privacy != .generic, !hiddenByHost else {
            return PhoneAlertPresentation(title: "GOAT", subtitle: nil, body: hiddenBody, isRequest: isRequest, actions: isReply ? [.reply] : [])
        }
        // A request says what kind it is, whatever chat it is in.
        let subtitle: String? = if isRequest {
            word("status_" + (requestDetails.contains(facts.detail ?? "") ? facts.detail! : "needs_you"))
        } else {
            nonEmpty(facts.subtitle) ?? (facts.kind == "turn_failed" ? word(facts.detail == "stalled" ? "status_stalled" : "status_failed") : nil)
        }
        let name = title ?? nonEmpty(facts.localTitle) ?? "GOAT"
        guard privacy == .full else {
            return PhoneAlertPresentation(title: name, subtitle: subtitle, body: hiddenBody, isRequest: isRequest, actions: isReply ? [.reply] : [])
        }
        let body: String = if facts.kind == "turn_failed" {
            causes.contains(facts.detail ?? "") ? word("cause_" + facts.detail!) : text ?? word("cause_crashed")
        } else if facts.kind == "turn_completed" {
            text ?? word("finished_fallback")
        } else {
            text ?? hiddenBody
        }
        // Only a request that is on screen as a whole can be answered from the alert.
        let whole = isRequest && facts.hasRequest && text != nil && !facts.bodyCut && !shortened
        let actions: [PhoneAlertAction] = switch facts.detail {
        case "approval" where whole: [.approve, .deny]
        case "question" where whole: [.reply]
        default: isReply ? [.reply] : []
        }
        return PhoneAlertPresentation(title: name, subtitle: subtitle, body: body, isRequest: isRequest, actions: actions)
    }

    /// The UNNotificationCategory with these actions. It must be registered under the same name.
    var categoryIdentifier: String {
        if actions.contains(.approve) { return "GOAT_NEEDS_YOU_APPROVAL" }
        if actions.contains(.reply) { return isRequest ? "GOAT_NEEDS_YOU_QUESTION" : "GOAT_BOT_REPLY" }
        return isRequest ? "needs_you" : "GOAT_UPDATE"
    }

    static func hiddenKey(_ kind: String) -> String {
        switch kind {
        case "needs_you": "hidden_request"
        case "bot_reply": "hidden_reply"
        case "turn_completed": "hidden_finished"
        case "turn_failed": "hidden_failed"
        default: "hidden_unopened"
        }
    }

    private static let requestDetails: Set<String> = ["approval", "question", "decision", "signin", "secret"]
    private static let causes: Set<String> = ["usage_limit", "auth", "network", "crashed", "stalled"]

    private static func nonEmpty(_ s: String?) -> String? {
        guard let trimmed = s?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return nil }
        return trimmed
    }

    /// The computer already chose and cleaned the words. Only control characters and too much text go, and either means
    /// the text is not what was sent.
    static func clean(_ raw: String?) -> (text: String?, changed: Bool) {
        guard let raw else { return (nil, false) }
        var changed = false
        var out = String.UnicodeScalarView()
        for scalar in raw.unicodeScalars {
            if scalar == "\n" || scalar.properties.generalCategory != .control { out.append(scalar) } else { changed = true; out.append(" ") }
        }
        var text = String(out).trimmingCharacters(in: .whitespacesAndNewlines)
        if text.utf8.count > maxBodyBytes {
            changed = true
            while text.utf8.count > maxBodyBytes - 3 { text.removeLast() }
            text += "…"
        }
        return (text.isEmpty ? nil : text, changed)
    }
}

/// From the third result or reply within a minute an alert makes no sound. It still appears.
enum PhoneAlertBurst {
    private static let key = "goat.phone-alerts.recent"
    private static let windowMs: Int64 = 60_000

    static func isQuiet(_ defaults: UserDefaults?, nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1000)) -> Bool {
        guard let defaults else { return false }
        let stored = defaults.array(forKey: key) as? [NSNumber] ?? []
        let recent = stored.map(\.int64Value).filter { $0 <= nowMs && nowMs - $0 < windowMs }
        defaults.set((recent + [nowMs]).suffix(8).map { NSNumber(value: $0) }, forKey: key)
        return recent.count >= 2
    }
}
