import Foundation

public extension Notification.Name {
    /// Posted when live Pen host state (connection, cards, projects, bots, inbox) changes so the shell refreshes.
    static let goatLiveWorkspaceDidChange = Notification.Name("si.goat.native.liveWorkspaceDidChange")
    /// Posted when live `thread_event`, `thread_event_batch`, `thread_reset`, or streaming delta arrives for a thread.
    static let goatLiveThreadDidChange = Notification.Name("si.goat.native.liveThreadDidChange")
    /// Posted when a terminal opens, closes, exits, or changes status so `ThreadsTabView` updates its Terminals chip live.
    static let goatLiveTerminalsDidChange = Notification.Name("si.goat.native.liveTerminalsDidChange")
    /// Posted when a validated `HostFrame::PhoneAlert` arrives over a live Pen WebSocket.
    static let goatLivePhoneAlertDidReceive = Notification.Name("si.goat.native.livePhoneAlertDidReceive")
}

/// Zero-allocation, lock-free pure-Swift RFC 3339 & `YYYY-MM-DD` parser/formatter replacing
/// per-call `ISO8601DateFormatter` / `DateFormatter` allocations on 21-host startup hot paths.
enum RFC3339FastParser {
    static func parseEpochMs(_ raw: String?) -> Int64? {
        guard var string = raw, !string.isEmpty else { return nil }
        return string.withUTF8 { bytes -> Int64? in
            var start = 0
            var end = bytes.count
            while start < end, isASCIIWhitespace(bytes[start]) { start += 1 }
            while end > start, isASCIIWhitespace(bytes[end - 1]) { end -= 1 }
            guard end - start >= 20,
                  let year = parseDigits(bytes, start, 4),
                  bytes[start + 4] == 0x2D,
                  let month = parseDigits(bytes, start + 5, 2),
                  bytes[start + 7] == 0x2D,
                  let day = parseDigits(bytes, start + 8, 2),
                  month >= 1, month <= 12,
                  day >= 1, day <= daysInMonth(year: year, month: month) else {
                return nil
            }
            let sep = bytes[start + 10]
            guard sep == 0x54 || sep == 0x74 || sep == 0x20,
                  let hour = parseDigits(bytes, start + 11, 2),
                  bytes[start + 13] == 0x3A,
                  let minute = parseDigits(bytes, start + 14, 2),
                  bytes[start + 16] == 0x3A,
                  let second = parseDigits(bytes, start + 17, 2),
                  hour <= 23, minute <= 59, second <= 60 else {
                return nil
            }
            var idx = start + 19
            var millis: Int64 = 0
            if idx < end, bytes[idx] == 0x2E {
                idx += 1
                var fracCount = 0
                var scale: Int64 = 100
                while idx < end, bytes[idx] >= 0x30, bytes[idx] <= 0x39 {
                    if scale > 0 {
                        millis += Int64(bytes[idx] - 0x30) * scale
                        scale /= 10
                    }
                    fracCount += 1
                    idx += 1
                }
                guard fracCount > 0 else { return nil }
            }
            guard idx < end else { return nil }
            let tzOffsetSeconds: Int64
            let tzByte = bytes[idx]
            if tzByte == 0x5A || tzByte == 0x7A {
                idx += 1
                tzOffsetSeconds = 0
            } else if tzByte == 0x2B || tzByte == 0x2D {
                let sign: Int64 = (tzByte == 0x2B) ? 1 : -1
                idx += 1
                let remaining = end - idx
                if remaining == 5, bytes[idx + 2] == 0x3A,
                   let tzH = parseDigits(bytes, idx, 2),
                   let tzM = parseDigits(bytes, idx + 3, 2),
                   tzH <= 23, tzM <= 59 {
                    tzOffsetSeconds = sign * (Int64(tzH) * 3600 + Int64(tzM) * 60)
                    idx += 5
                } else if remaining == 4,
                          let tzH = parseDigits(bytes, idx, 2),
                          let tzM = parseDigits(bytes, idx + 2, 2),
                          tzH <= 23, tzM <= 59 {
                    tzOffsetSeconds = sign * (Int64(tzH) * 3600 + Int64(tzM) * 60)
                    idx += 4
                } else {
                    return nil
                }
            } else {
                return nil
            }
            guard idx == end else { return nil }
            let days = daysFromCivil(year: Int64(year), month: Int64(month), day: Int64(day))
            let totalSeconds = days * 86_400 + Int64(hour) * 3600 + Int64(minute) * 60 + Int64(min(second, 59)) - tzOffsetSeconds
            return totalSeconds * 1000 + millis
        }
    }

    static func parseDate(_ raw: String?) -> Date? {
        parseEpochMs(raw).map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
    }

    static func parseYMDToEpochDays(_ raw: String) -> Int64? {
        var string = raw
        return string.withUTF8 { bytes -> Int64? in
            var start = 0
            var end = bytes.count
            while start < end, isASCIIWhitespace(bytes[start]) { start += 1 }
            while end > start, isASCIIWhitespace(bytes[end - 1]) { end -= 1 }
            guard end - start == 10,
                  let year = parseDigits(bytes, start, 4),
                  bytes[start + 4] == 0x2D,
                  let month = parseDigits(bytes, start + 5, 2),
                  bytes[start + 7] == 0x2D,
                  let day = parseDigits(bytes, start + 8, 2),
                  month >= 1, month <= 12,
                  day >= 1, day <= daysInMonth(year: year, month: month) else {
                return nil
            }
            return daysFromCivil(year: Int64(year), month: Int64(month), day: Int64(day))
        }
    }

    static func formatUTC(_ date: Date) -> String {
        let epochSec = Int64(floor(date.timeIntervalSince1970))
        var days = epochSec / 86_400
        var rem = epochSec % 86_400
        if rem < 0 { rem += 86_400; days -= 1 }
        let (year, month, day) = civilFromDays(days)
        return String(format: "%04lld-%02d-%02dT%02d:%02d:%02dZ", year, month, day, Int(rem / 3600), Int((rem % 3600) / 60), Int(rem % 60))
    }

    private static func isASCIIWhitespace(_ b: UInt8) -> Bool {
        b == 0x20 || b == 0x09 || b == 0x0A || b == 0x0D
    }

    private static func parseDigits(_ bytes: UnsafeBufferPointer<UInt8>, _ offset: Int, _ count: Int) -> Int? {
        var value = 0
        for i in 0..<count {
            let b = bytes[offset + i]
            guard b >= 0x30 && b <= 0x39 else { return nil }
            value = value * 10 + Int(b - 0x30)
        }
        return value
    }

    private static func daysInMonth(year: Int, month: Int) -> Int {
        switch month {
        case 1, 3, 5, 7, 8, 10, 12: return 31
        case 4, 6, 9, 11: return 30
        case 2:
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
            return leap ? 29 : 28
        default: return 0
        }
    }

    /// Howard Hinnant's civil-to-days algorithm (exact proleptic Gregorian).
    private static func daysFromCivil(year: Int64, month: Int64, day: Int64) -> Int64 {
        let yr = month <= 2 ? year - 1 : year
        let era = (yr >= 0 ? yr : yr - 399) / 400
        let yoe = yr - era * 400
        let doy = (153 * (month + (month > 2 ? -3 : 9)) + 2) / 5 + day - 1
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy
        return era * 146_097 + doe - 719_468
    }

    /// Howard Hinnant's days-to-civil inverse algorithm.
    private static func civilFromDays(_ zInput: Int64) -> (year: Int64, month: Int, day: Int) {
        let z = zInput + 719_468
        let era = (z >= 0 ? z : z - 146_096) / 146_097
        let doe = z - era * 146_097
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365
        let y = yoe + era * 400
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
        let mp = (5 * doy + 2) / 153
        let d = doy - (153 * mp + 2) / 5 + 1
        let m = mp + (mp < 10 ? 3 : -9)
        return (y + (m <= 2 ? 1 : 0), Int(m), Int(d))
    }
}

/// Validated `HostFrame::PhoneAlert` payload matching `crates/goat2-contracts/src/subscribe/host_frame_status.rs:909-923`
/// and RN `apps/mobile/src/features/agent-awareness/phoneAlerts.ts`.
public struct HostPhoneAlertEvent: Sendable, Equatable {
    public enum Kind: String, Sendable, Equatable {
        case needsYou = "needs_you"
        case botReply = "bot_reply"
        case turnCompleted = "turn_completed"
        case turnFailed = "turn_failed"
    }

    public let environmentID: String
    public let eventID: String
    public let kind: Kind
    public let threadID: String
    public let botID: String?
    public let requestID: String?
    public let preview: String?
    public let viaPush: Bool
    /// The computer's own words around the preview; an older computer sends none of these.
    public let title: String?
    public let subtitle: String?
    public let detail: String?
    public let bodyCut: Bool

    public init(
        environmentID: String,
        eventID: String,
        kind: Kind,
        threadID: String,
        botID: String? = nil,
        requestID: String? = nil,
        preview: String? = nil,
        viaPush: Bool = false,
        title: String? = nil,
        subtitle: String? = nil,
        detail: String? = nil,
        bodyCut: Bool = false
    ) {
        self.environmentID = environmentID
        self.eventID = eventID
        self.kind = kind
        self.threadID = threadID
        self.botID = botID
        self.requestID = requestID
        self.preview = preview
        self.viaPush = viaPush
        self.title = title
        self.subtitle = subtitle
        self.detail = detail
        self.bodyCut = bodyCut
    }

    static func parse(from root: [String: Any], environmentID: String) -> HostPhoneAlertEvent? {
        guard let rawKind = root["kind"] as? String,
              let kind = Kind(rawValue: rawKind),
              let eventID = validatedID(root["eventId"]),
              let threadID = validatedID(root["threadId"]),
              let viaPush = root["viaPush"] as? Bool else {
            return nil
        }
        let botID = validatedID(root["botId"])
        let requestID = validatedID(root["requestId"])
        return HostPhoneAlertEvent(
            environmentID: environmentID,
            eventID: eventID,
            kind: kind,
            threadID: threadID,
            botID: botID,
            requestID: requestID,
            preview: root["preview"] as? String,
            viaPush: viaPush,
            title: root["title"] as? String,
            subtitle: root["subtitle"] as? String,
            detail: root["detail"] as? String,
            bodyCut: (root["bodyCut"] as? Bool) ?? false
        )
    }

    private static func validatedID(_ raw: Any?) -> String? {
        guard let str = raw as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count <= 256 else { return nil }
        guard !trimmed.unicodeScalars.contains(where: { CharacterSet.whitespacesAndNewlines.contains($0) }) else {
            return nil
        }
        return trimmed
    }
}

/// Formatted local notification output produced from a `HostPhoneAlertEvent`, matching RN `phoneAlerts.ts`.
public struct PhoneAlertNotificationPayload: Sendable, Equatable {
    /// The id a push of the same alert has, so whichever comes later takes its place.
    public let identifier: String
    let presentation: PhoneAlertPresentation
    public let kind: String
    public let eventID: String
    public let environmentID: String
    public let threadID: String
    public let botID: String?
    public let requestID: String?
    let structuralKey: String
    /// Alerts of one conversation are stacked under it.
    let conversation: String

    public var title: String { presentation.title }
    public var subtitle: String? { presentation.subtitle }
    public var body: String { presentation.body }

    public var userInfo: [String: Any] {
        var info: [String: Any] = [
            "v": 1,
            "kind": kind,
            "eventId": eventID,
            "environmentId": environmentID,
            "threadId": threadID,
            SealedPushContent.structuralKeyMember: structuralKey,
            "local": true,
        ]
        if let botID { info["botId"] = botID }
        if let requestID { info["requestId"] = requestID }
        return info
    }
}

/// Coordinates `phone_alert` deduplication (`claimAlertEvent` LRU 256), foreground/push suppression,
/// and privacy-mode copy (`phoneAlerts.ts`).
final class PhoneAlertCoordinator: @unchecked Sendable {
    private static let maxClaimedEvents = 256
    private let lock = NSLock()
    private var claimedSet: Set<String> = []
    private var claimedOrder: [String] = []

    /// Claims `eventID` once (bounded LRU 256). Returns `true` if first seen, `false` if duplicate.
    func claimAlertEvent(_ eventID: String) -> Bool {
        let key = eventID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty else { return false }
        return lock.withLock {
            if claimedSet.contains(key) {
                return false
            }
            claimedSet.insert(key)
            claimedOrder.append(key)
            while claimedOrder.count > Self.maxClaimedEvents {
                let evicted = claimedOrder.removeFirst()
                claimedSet.remove(evicted)
            }
            return true
        }
    }

    /// RN `phoneShowsAlert` + `goatBotLocalAlerts.ts:136`: suppress banners while app is active in foreground,
    /// and suppress background local alert when the host already sent APNs push to this registered phone.
    static func shouldShowAlert(
        _ alert: HostPhoneAlertEvent,
        appActive: Bool,
        pushRegistered: Bool
    ) -> Bool {
        if appActive { return false }
        if alert.viaPush && pushRegistered { return false }
        return true
    }

    /// key: the computer's push key, when it has given this phone one.
    static func buildPayload(
        alert: HostPhoneAlertEvent,
        privacy: NotificationPrivacyMode,
        threadTitle: String?,
        key: SealedPushKey? = nil,
        locale: Locale = GoatL10n.activeLocale
    ) -> PhoneAlertNotificationPayload {
        let environment = key?.environmentID ?? alert.environmentID
        let structuralKey = SealedPushKeys.of(
            environment: environment, kind: alert.kind.rawValue, thread: alert.threadID, bot: alert.botID, request: alert.requestID
        )
        let rTitle = PushSecretRedactor.redactOptional(alert.title)
        let rSubtitle = PushSecretRedactor.redactOptional(alert.subtitle)
        let rPreview = PushSecretRedactor.redactOptional(alert.preview)
        let rLocalTitle = PushSecretRedactor.redactOptional(threadTitle)
        let didRedact = rTitle.redacted || rSubtitle.redacted || rPreview.redacted || rLocalTitle.redacted
        let facts = PhoneAlertFacts(
            kind: alert.kind.rawValue,
            title: rTitle.text,
            subtitle: rSubtitle.text,
            body: rPreview.text,
            detail: alert.detail,
            bodyCut: alert.bodyCut || didRedact,
            hasRequest: alert.requestID != nil,
            localTitle: rLocalTitle.text
        )
        return PhoneAlertNotificationPayload(
            identifier: key?.collapseToken(structuralKey) ?? "goat-alert/\(structuralKey)",
            presentation: PhoneAlertPresentation.make(facts, privacy: privacy.sealed) { GoatL10n.string(forKey: $0, defaultValue: $0, locale: locale) },
            kind: alert.kind.rawValue,
            eventID: alert.eventID,
            environmentID: alert.environmentID,
            threadID: alert.threadID,
            botID: alert.botID,
            requestID: alert.requestID,
            structuralKey: structuralKey,
            conversation: "\(environment):\(alert.threadID)"
        )
    }
}

extension NotificationPrivacyMode {
    var sealed: SealedPushPrivacy {
        switch self {
        case .safeGeneric: .generic
        case .senderAndTitle: .title
        case .fullPreview: .full
        }
    }
}
