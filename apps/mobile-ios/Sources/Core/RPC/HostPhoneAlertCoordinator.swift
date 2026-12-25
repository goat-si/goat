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

    public init(
        environmentID: String,
        eventID: String,
        kind: Kind,
        threadID: String,
        botID: String? = nil,
        requestID: String? = nil,
        preview: String? = nil,
        viaPush: Bool = false
    ) {
        self.environmentID = environmentID
        self.eventID = eventID
        self.kind = kind
        self.threadID = threadID
        self.botID = botID
        self.requestID = requestID
        self.preview = preview
        self.viaPush = viaPush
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
        let preview = (root["preview"] as? String).flatMap(sanitizePreviewLine)
        return HostPhoneAlertEvent(
            environmentID: environmentID,
            eventID: eventID,
            kind: kind,
            threadID: threadID,
            botID: botID,
            requestID: requestID,
            preview: preview,
            viaPush: viaPush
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

    /// Strips markdown headings, quotes, bullets, fenced code blocks, inline links, and control chars,
    /// clamping to 160 characters (RN `alertPreviewLine` in `phoneAlerts.ts`).
    static func sanitizePreviewLine(_ raw: String) -> String? {
        var inCodeFence = false
        var nonFenceLines: [String] = []
        var fencedContentLines: [String] = []
        for rawLine in InlineMarkScanner.strip(raw).split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
            let trimmed = rawLine.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                inCodeFence.toggle()
                continue
            }
            guard !trimmed.isEmpty else { continue }
            if inCodeFence {
                fencedContentLines.append(trimmed)
            } else {
                nonFenceLines.append(trimmed)
            }
        }
        guard var line = (nonFenceLines.first ?? fencedContentLines.first) else { return nil }
        line = line.replacingOccurrences(of: "`", with: "")
        while let range = line.range(of: #"^(?:#{1,6}\s+|>\s+|[-*+]\s+|\d+\.\s+)"#, options: .regularExpression) {
            line.removeSubrange(range)
        }
        line = line.replacingOccurrences(of: #"\[([^\]]+)\]\([^\)]+\)"#, with: "$1", options: .regularExpression)
        line = line.replacingOccurrences(of: #"[*_~]+"#, with: "", options: .regularExpression)
        let scalars = line.unicodeScalars.map { CharacterSet.controlCharacters.contains($0) ? UnicodeScalar(0x20)! : $0 }
        let collapsed = String(String.UnicodeScalarView(scalars))
            .replacingOccurrences(of: #"\s+"#, with: " ", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !collapsed.isEmpty else { return nil }
        return String(collapsed.prefix(160))
    }
}

/// Formatted local notification output produced from a `HostPhoneAlertEvent`, matching RN `phoneAlerts.ts`.
public struct PhoneAlertNotificationPayload: Sendable, Equatable {
    public let identifier: String
    public let collapseID: String
    public let title: String
    public let body: String
    public let kind: String
    public let eventID: String
    public let environmentID: String
    public let threadID: String
    public let botID: String?
    public let requestID: String?

    public var userInfo: [String: Any] {
        var info: [String: Any] = [
            "v": 1,
            "kind": kind,
            "eventId": eventID,
            "environmentId": environmentID,
            "threadId": threadID,
            "local": true,
        ]
        if let botID { info["botId"] = botID }
        if let requestID { info["requestId"] = requestID }
        return info
    }
}

/// Coordinates `phone_alert` deduplication (`claimAlertEvent` LRU 256), foreground/push suppression,
/// privacy-mode copy formatting, and APNs collapse-ID parity (`phoneAlerts.ts`).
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

    static func collapseIdentifier(for alert: HostPhoneAlertEvent) -> String {
        switch alert.kind {
        case .botReply:
            return "goat-bot-reply"
        case .turnCompleted, .turnFailed:
            let candidate = "goat-turn:\(alert.threadID)"
            if candidate.count <= 64 {
                return candidate
            }
            return "local-\(alert.environmentID)-\(alert.eventID)"
        case .needsYou:
            return "local-\(alert.environmentID)-\(alert.eventID)"
        }
    }

    static func buildPayload(
        alert: HostPhoneAlertEvent,
        privacy: NotificationPrivacyMode,
        threadTitle: String?,
        localeIdentifier: String = Locale.current.identifier
    ) -> PhoneAlertNotificationPayload {
        let collapseID = collapseIdentifier(for: alert)
        let title: String
        let body: String
        switch privacy {
        case .safeGeneric:
            title = "GOAT"
            body = localizedGenericCopy(kind: alert.kind, localeIdentifier: localeIdentifier)
        case .senderAndTitle:
            let status = statusLabel(kind: alert.kind, locale: Locale(identifier: localeIdentifier))
            let cleanedTitle = threadTitle?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            title = cleanedTitle.isEmpty ? status : "\(String(cleanedTitle.prefix(36))) · \(status)"
            body = localizedGenericCopy(kind: alert.kind, localeIdentifier: localeIdentifier)
        case .fullPreview:
            let status = statusLabel(kind: alert.kind, locale: Locale(identifier: localeIdentifier))
            let cleanedTitle = threadTitle?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            if cleanedTitle.isEmpty {
                title = status
            } else {
                title = "\(String(cleanedTitle.prefix(36))) · \(status)"
            }
            body = alert.preview ?? ""
        }
        return PhoneAlertNotificationPayload(
            identifier: collapseID,
            collapseID: collapseID,
            title: title,
            body: body,
            kind: alert.kind.rawValue,
            eventID: alert.eventID,
            environmentID: alert.environmentID,
            threadID: alert.threadID,
            botID: alert.botID,
            requestID: alert.requestID
        )
    }

    private static func statusLabel(kind: HostPhoneAlertEvent.Kind, locale: Locale) -> String {
        switch kind {
        case .needsYou: return GoatL10n.sourceText("Needs your input", locale: locale)
        case .botReply: return GoatL10n.sourceText("Bot replied", locale: locale)
        case .turnCompleted: return GoatL10n.sourceText("Finished", locale: locale)
        case .turnFailed: return GoatL10n.sourceText("Needs attention", locale: locale)
        }
    }

    private static func localizedGenericCopy(kind: HostPhoneAlertEvent.Kind, localeIdentifier: String) -> String {
        let lower = localeIdentifier.lowercased()
        let lang: String = {
            if lower.hasPrefix("pt") { return "pt-BR" }
            if lower.hasPrefix("zh") { return "zh" }
            if lower.hasPrefix("ko") { return "ko" }
            if lower.hasPrefix("ja") { return "ja" }
            if lower.hasPrefix("es") { return "es" }
            if lower.hasPrefix("fr") { return "fr" }
            if lower.hasPrefix("de") { return "de" }
            if lower.hasPrefix("ru") { return "ru" }
            return "en"
        }()
        switch (lang, kind) {
        case ("ko", .needsYou): return "확인이 필요한 요청이 있습니다."
        case ("ko", .botReply): return "봇이 새 답장을 보냈습니다."
        case ("ko", .turnCompleted): return "작업이 완료되었습니다."
        case ("ko", .turnFailed): return "작업이 중단되어 확인이 필요합니다."
        case ("ja", .needsYou): return "確認が必要なリクエストがあります。"
        case ("ja", .botReply): return "ボットから新しい返信があります。"
        case ("ja", .turnCompleted): return "タスクが完了しました。"
        case ("ja", .turnFailed): return "タスクで注意が必要です。"
        case ("zh", .needsYou): return "有需要您确认的请求。"
        case ("zh", .botReply): return "机器人发来新回复。"
        case ("zh", .turnCompleted): return "任务已完成。"
        case ("zh", .turnFailed): return "任务需要关注。"
        case ("es", .needsYou): return "Una solicitud necesita tu respuesta."
        case ("es", .botReply): return "Un bot envió una nueva respuesta."
        case ("es", .turnCompleted): return "Una tarea ha finalizado."
        case ("es", .turnFailed): return "Una tarea necesita atención."
        case ("pt-BR", .needsYou): return "Uma solicitação precisa da sua resposta."
        case ("pt-BR", .botReply): return "Um bot enviou uma nova resposta."
        case ("pt-BR", .turnCompleted): return "Uma tarefa foi concluída."
        case ("pt-BR", .turnFailed): return "Uma tarefa precisa de atenção."
        case ("fr", .needsYou): return "Une demande attend votre réponse."
        case ("fr", .botReply): return "Un bot a envoyé une nouvelle réponse."
        case ("fr", .turnCompleted): return "Une tâche est terminée."
        case ("fr", .turnFailed): return "Une tâche nécessite votre attention."
        case ("de", .needsYou): return "Eine Anfrage wartet auf deine Eingabe."
        case ("de", .botReply): return "Ein Bot hat geantwortet."
        case ("de", .turnCompleted): return "Eine Aufgabe wurde abgeschlossen."
        case ("de", .turnFailed): return "Eine Aufgabe erfordert Aufmerksamkeit."
        case ("ru", .needsYou): return "Запрос ожидает вашего ответа."
        case ("ru", .botReply): return "Бот отправил новый ответ."
        case ("ru", .turnCompleted): return "Задача завершена."
        case ("ru", .turnFailed): return "Задача требует внимания."
        case (_, .needsYou): return "A thread needs your input."
        case (_, .botReply): return "A bot sent a new reply."
        case (_, .turnCompleted): return "A task finished."
        case (_, .turnFailed): return "A task needs attention."
        }
    }
}
