import Foundation
import UserNotifications

/// Opens sealed pushes with this phone's keys and records them in the replay ledger.
struct SealedPushProcessor: Sendable {
    enum Outcome: Equatable, Sendable {
        case show(SealedPushPayload)
        /// Remove the delivered alerts this payload's structural key covers.
        case clear(SealedPushPayload)
        /// Authentic but not news: seen before, already dealt with elsewhere, or long past its lifetime.
        case notNews
        /// No key, no ledger, a bad tag, or too far behind to tell whether it was seen.
        case unopened
    }

    let storage: SealedPushStorage
    var nowMs: @Sendable () -> Int64 = { Int64(Date().timeIntervalSince1970 * 1000) }

    func process(_ userInfo: [AnyHashable: Any]) -> Outcome {
        guard let envelope = SealedPushEnvelope(userInfo: userInfo),
              let key = storage.keys.key(envelope.kid),
              let payload = try? key.open(envelope),
              let admission = storage.ledgers.update(envelope.kid, { $0.admit(payload, sequence: envelope.sequence, nowMs: nowMs()) })
        else { return .unopened }
        switch admission {
        case .show: return .show(payload)
        case .clear: return .clear(payload)
        case .alreadyCleared, .stale, .refused(.duplicate): return .notNews
        case .refused: return .unopened
        }
    }
}

/// What a sealed alert looks like on the lock screen.
enum SealedPushContent {
    /// userInfo member with the structural key a later clear is matched against.
    static let structuralKeyMember = "goatStructuralKey"

    private static let sealedKey = "notifications_generic_sealed"

    /// The alert the extension hands to iOS, with \`words\` looking a string key up in its catalog. It cannot hide one, so a push that is not news keeps the neutral words and
    /// makes no sound.
    static func content(for outcome: SealedPushProcessor.Outcome, original: UNNotificationContent, privacy: SealedPushPrivacy, words: (String) -> String) -> UNNotificationContent {
        switch outcome {
        case .show(let payload): alert(payload, privacy: privacy, words: words)
        case .unopened: neutral(original, silent: false, words: words)
        case .clear, .notNews: neutral(original, silent: true, words: words)
        }
    }

    /// The fallback: no thread, no kind, nothing to open but the app. The envelope's collapse token stays, so a clear
    /// still finds the alert.
    static func neutral(_ original: UNNotificationContent, silent: Bool, words: (String) -> String) -> UNNotificationContent {
        let content = UNMutableNotificationContent()
        content.title = "GOAT"
        content.body = words(sealedKey)
        content.sound = silent ? nil : .default
        content.interruptionLevel = silent ? .passive : .active
        if let seal = original.userInfo[SealedPushEnvelope.userInfoKey] as? [String: Any], let kid = seal["kid"], let token = seal["c"] {
            content.userInfo = [SealedPushEnvelope.userInfoKey: ["kid": kid, "c": token]]
        }
        return content
    }

    private static func alert(_ payload: SealedPushPayload, privacy: SealedPushPrivacy, words: (String) -> String) -> UNNotificationContent {
        let content = UNMutableNotificationContent()
        content.title = (privacy == .generic ? nil : payload.title.flatMap(nonEmpty)) ?? "GOAT"
        content.body = (privacy == .full ? payload.body.flatMap(nonEmpty) : nil) ?? words(genericKey(payload.kind))
        if privacy != .generic, let subtitle = payload.subtitle.flatMap(nonEmpty) { content.subtitle = subtitle }
        content.sound = .default
        content.badge = payload.badgeCount.map { NSNumber(value: $0) }
        content.interruptionLevel = payload.kind == "needs_you" ? .timeSensitive : .active
        content.threadIdentifier = "\(payload.environmentId):\(payload.threadId)"
        var info: [String: Any] = [
            "v": 1, "kind": payload.kind, "eventId": payload.eventId, "environmentId": payload.environmentId,
            "threadId": payload.threadId, structuralKeyMember: payload.structuralKey,
        ]
        info["botId"] = payload.botId
        info["requestId"] = payload.requestId
        content.userInfo = info
        return content
    }

    private static func nonEmpty(_ s: String) -> String? {
        let trimmed = s.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func genericKey(_ kind: String) -> String {
        switch kind {
        case "needs_you": "notifications_generic_needs_attention"
        case "bot_reply": "notifications_generic_bot_reply"
        case "turn_completed": "notifications_generic_turn_finished"
        case "turn_failed": "notifications_generic_turn_failed"
        default: sealedKey
        }
    }
}

/// Removing delivered alerts after a clear.
enum SealedPushClears {
    /// Whether a delivered alert belongs to a cleared structural key: by its own key, or by the collapse token when the
    /// extension could not open it.
    static func covers(_ cleared: SealedPushPayload, collapseToken: String, userInfo: [AnyHashable: Any]) -> Bool {
        if let alert = userInfo[SealedPushContent.structuralKeyMember] as? String {
            return SealedPushKeys.clear(cleared.structuralKey, covers: alert)
        }
        return (userInfo[SealedPushEnvelope.userInfoKey] as? [String: Any])?["c"] as? String == collapseToken
    }

    static func removeDelivered(_ cleared: SealedPushPayload, collapseToken: String) async {
        let center = UNUserNotificationCenter.current()
        let gone = await center.deliveredNotifications().map(\.request)
            .filter { covers(cleared, collapseToken: collapseToken, userInfo: $0.content.userInfo) }.map(\.identifier)
        if !gone.isEmpty { center.removeDeliveredNotifications(withIdentifiers: gone) }
    }
}
