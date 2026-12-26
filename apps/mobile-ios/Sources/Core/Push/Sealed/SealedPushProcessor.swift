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

    /// What stays of the envelope on the delivered alert: enough for a clear to find it and to tell which came first.
    private static func mark(_ original: UNNotificationContent) -> [String: Any]? {
        guard let seal = original.userInfo[SealedPushEnvelope.userInfoKey] as? [String: Any] else { return nil }
        return seal.filter { ["kid", "seq", "c"].contains($0.key) }
    }

    private static let sealedKey = "phone_alert_hidden_unopened"

    /// The alert the extension hands to iOS, with `words` looking a string key up in its catalog. It cannot hide one, so a push that is not news keeps the neutral words and
    /// makes no sound.
    static func content(
        for outcome: SealedPushProcessor.Outcome,
        original: UNNotificationContent,
        privacy: SealedPushPrivacy,
        notificationIdentifier: String = "",
        receiptLedger: ApprovalAlertReceiptLedger? = nil,
        quietBurst: () -> Bool = { false },
        words: (String) -> String
    ) -> UNNotificationContent {
        switch outcome {
        case .show(let payload):
            alert(
                payload,
                original: original,
                privacy: privacy,
                notificationIdentifier: notificationIdentifier,
                receiptLedger: receiptLedger,
                quietBurst: quietBurst,
                words: words
            )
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
        if let mark = mark(original) { content.userInfo = [SealedPushEnvelope.userInfoKey: mark] }
        return content
    }

    /// A push the relay could not have sealed names only the kind of alert, so the phone says that in its own language.
    ///
    /// Security (P0-1):
    /// - When `hasProvisionedSealedKeys` is `true` (any sealed key provisioned) or `nil` (Keychain locked/corrupt/storage
    ///   unavailable), fails closed to `neutral(...)` to block sealed-to-unsealed downgrade attacks.
    /// - Never returns `original` or `original.mutableCopy()` verbatim: unknown/missing `kind` fails closed to `neutral(...)`,
    ///   untrusted `requestId`/`decisionId`/`data`/`goat` are stripped, and quick-action buttons are never attached.
    static func unsealed(
        _ original: UNNotificationContent,
        hasProvisionedSealedKeys: Bool? = false,
        quietBurst: () -> Bool = { false },
        words: (String) -> String
    ) -> UNNotificationContent {
        guard hasProvisionedSealedKeys == false,
              let kind = original.userInfo["kind"] as? String,
              PhoneAlertPresentation.hiddenKey(kind) != "hidden_unopened" else {
            return neutral(original, silent: false, words: words)
        }
        let content = UNMutableNotificationContent()
        PhoneAlertPresentation.make(PhoneAlertFacts(kind: kind), privacy: .generic, words: words)
            .apply(to: content, conversation: original.threadIdentifier, quietBurst: quietBurst)
        // Unsealed pushes never offer quick-approve or quick-reply actions.
        content.categoryIdentifier = (kind == "needs_you") ? "needs_you" : "GOAT_UPDATE"
        content.badge = original.badge
        var safeInfo: [String: Any] = ["v": 1, "kind": kind]
        for safeKey in ["eventId", "environmentId", "threadId", "botId"] {
            if let value = original.userInfo[safeKey] as? String,
               !value.isEmpty, value.utf8.count <= 256,
               !value.unicodeScalars.contains(where: { $0.properties.generalCategory == .control }) {
                safeInfo[safeKey] = value
            }
        }
        content.userInfo = safeInfo
        return content
    }

    private static func alert(
        _ payload: SealedPushPayload,
        original: UNNotificationContent,
        privacy: SealedPushPrivacy,
        notificationIdentifier: String,
        receiptLedger: ApprovalAlertReceiptLedger?,
        quietBurst: () -> Bool,
        words: (String) -> String
    ) -> UNNotificationContent {
        let content = UNMutableNotificationContent()
        let redactedFacts = payload.redactedFacts
        PhoneAlertPresentation.make(redactedFacts, privacy: privacy, words: words)
            .apply(to: content, conversation: "\(payload.environmentId):\(payload.threadId)", quietBurst: quietBurst)
        content.badge = payload.badgeCount.map { NSNumber(value: $0) }
        var info: [String: Any] = [
            "v": 1, "kind": payload.kind, "eventId": payload.eventId, "environmentId": payload.environmentId,
            "threadId": payload.threadId, structuralKeyMember: payload.structuralKey,
        ]
        info["botId"] = payload.botId
        info["requestId"] = payload.requestId
        info[SealedPushEnvelope.userInfoKey] = mark(original)
        if content.categoryIdentifier == "GOAT_NEEDS_YOU_APPROVAL" {
            let (expiresAt, overflow) = payload.tsMs.addingReportingOverflow(payload.ttlSec * 1000 + SealedPushLedger.staleSkewMs)
            if let requestID = payload.requestId,
               !notificationIdentifier.isEmpty,
               !overflow,
               let receiptLedger,
               let receiptID = ApprovalAlertReceipt.generateReceiptID(),
               receiptLedger.record(ApprovalAlertReceipt(
                   receiptID: receiptID,
                   source: .sealedPush,
                   notificationIdentifier: notificationIdentifier,
                   eventID: payload.eventId,
                   environmentID: payload.environmentId,
                   threadID: payload.threadId,
                   requestID: requestID,
                   categoryIdentifier: content.categoryIdentifier,
                   shownTitle: content.title,
                   shownSubtitle: content.subtitle,
                   shownBody: content.body,
                   issuedAtMs: payload.tsMs,
                   expiresAtMs: expiresAt
               )) {
                info[ApprovalAlertReceipt.userInfoReceiptIDKey] = receiptID
            } else {
                // Receipt could not be durably recorded -> strip quick-approve actions (fail closed).
                content.categoryIdentifier = "needs_you"
            }
        }
        content.userInfo = info
        return content
    }
}

extension SealedPushPayload {
    var facts: PhoneAlertFacts {
        PhoneAlertFacts(kind: kind, title: title, subtitle: subtitle, body: body, detail: detail, bodyCut: bodyCut ?? false, hasRequest: requestId != nil)
    }

    /// Applies defense-in-depth secret redaction before rendering on the lock screen.
    /// Any redaction in an approval payload forces `bodyCut = true`, disabling quick-approve buttons.
    var redactedFacts: PhoneAlertFacts {
        let rTitle = PushSecretRedactor.redactOptional(title)
        let rSubtitle = PushSecretRedactor.redactOptional(subtitle)
        let rBody = PushSecretRedactor.redactOptional(body)
        let didRedact = rTitle.redacted || rSubtitle.redacted || rBody.redacted
        return PhoneAlertFacts(
            kind: kind,
            title: rTitle.text,
            subtitle: rSubtitle.text,
            body: rBody.text,
            detail: detail,
            bodyCut: (bodyCut ?? false) || didRedact,
            hasRequest: requestId != nil
        )
    }
}

extension PhoneAlertPresentation {
    /// What both routes put on the lock screen. Alerts of one conversation are stacked.
    func apply(to content: UNMutableNotificationContent, conversation: String, quietBurst: () -> Bool) {
        content.title = title
        content.subtitle = subtitle ?? ""
        content.body = body
        content.sound = !isRequest && quietBurst() ? nil : .default
        content.interruptionLevel = isRequest ? .timeSensitive : .active
        content.categoryIdentifier = categoryIdentifier
        content.threadIdentifier = conversation
    }
}

/// A clear that opened.
struct SealedPushClear: Equatable, Sendable {
    let payload: SealedPushPayload
    let envelope: SealedPushEnvelope
    /// The id this app keeps the computer under, which badge counts are filed by.
    let pairedAs: String

    /// Whether it removes a delivered alert: one of its structural key, or of its collapse token when the extension could
    /// not open it. A clear can arrive after an alert that was sent later, and leaves that one alone.
    func removes(_ userInfo: [AnyHashable: Any], deliveredAt: Date) -> Bool {
        let mark = userInfo[SealedPushEnvelope.userInfoKey] as? [String: Any]
        let covered = if let alert = userInfo[SealedPushContent.structuralKeyMember] as? String {
            SealedPushKeys.clear(payload.structuralKey, covers: alert)
        } else {
            mark?["c"] as? String == envelope.collapseToken
        }
        guard covered else { return false }
        if mark?["kid"] as? String == envelope.kid, let sequence = (mark?["seq"] as? NSNumber).flatMap({ UInt64(exactly: $0) }) {
            return sequence < envelope.sequence
        }
        return Int64(deliveredAt.timeIntervalSince1970 * 1000) <= payload.tsMs
    }

    func removeDelivered() async {
        let center = UNUserNotificationCenter.current()
        let gone = await center.deliveredNotifications().filter { removes($0.request.content.userInfo, deliveredAt: $0.date) }.map(\.request.identifier)
        if !gone.isEmpty { center.removeDeliveredNotifications(withIdentifiers: gone) }
    }
}
