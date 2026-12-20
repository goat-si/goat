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
        for rawLine in raw.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline) {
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
            let status = statusLabel(kind: alert.kind)
            let cleanedTitle = threadTitle?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            title = cleanedTitle.isEmpty ? status : "\(String(cleanedTitle.prefix(36))) · \(status)"
            body = localizedGenericCopy(kind: alert.kind, localeIdentifier: localeIdentifier)
        case .fullPreview:
            let status = statusLabel(kind: alert.kind)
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

    private static func statusLabel(kind: HostPhoneAlertEvent.Kind) -> String {
        switch kind {
        case .needsYou: return "Needs your input"
        case .botReply: return "Bot replied"
        case .turnCompleted: return "Finished"
        case .turnFailed: return "Needs attention"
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

/// Host-authoritative metadata retained per `InboxDecisionItem.id` from `HostFrame::Inbox` so
/// Path 5 (`resolveDecision` / `answerDecision`) dispatches exact `ClientFrame::ResolveRequest`
/// payloads (`threadId`, `requestId`, `outcome`, `optionId`, `answers`).
struct InboxResolutionMeta: Sendable {
    let itemID: String
    let environmentID: String
    let threadID: String
    let requestID: String
    let source: String
    let requestKind: String
    let firstQuestionID: String?
    let options: [(id: String, label: String)]
    let remoteMachineNodeID: String?
    let remoteMachineName: String?
    let secretRequestKind: InboxSecretRequestKind?

    var remoteMachineWire: [String: Any]? {
        guard let nodeID = remoteMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines),
              !nodeID.isEmpty else {
            return nil
        }
        let name = remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines)
        return [
            "nodeId": nodeID,
            "name": (name?.isEmpty == false ? name! : nodeID),
        ]
    }
}

struct LiveProjectRecord: Sendable {
    let title: String?
    let workspaceRoot: String?
}

struct LiveThreadCardMetadata: Sendable {
    let projectID: String?
    let workspaceRoot: String?
    let currentBranch: String?
    let sideChatOfThreadID: String?
    let latestAnswerExcerpt: String?
    let activeRunStartedAt: Date?
    let engine: LiveThreadEngineConfig?
}

/// Decodes real `goat2-contracts` `HostFrame` subscription frames (`phone_hello`, `projects`,
/// `cards_reset`, `card_changed`, `cards_changed`, `card_removed`, `cards_caught_up`, `inbox`,
/// `thread_reset`, `thread_event`, `thread_event_batch`, `error`) arriving over the live Pen
/// WebSocket and projects them into `LiveGoatCoreClient`.
final class LiveGoatCoreClientFrames: @unchecked Sendable {
    private struct PendingInboxParts {
        let snapshotID: String
        var nextIndex: Int
        var items: [[String: Any]]
    }

    struct CardEntry {
        let summary: ThreadSummary
        let updatedMs: Int64
        let appliedSeq: UInt64
        let activeRunID: String?
        let metadata: LiveThreadCardMetadata
        let isDirect: Bool
        let transportEnvironmentID: String
        let pinOrderKey: String?

        init(
            summary: ThreadSummary,
            updatedMs: Int64,
            appliedSeq: UInt64 = 0,
            activeRunID: String? = nil,
            metadata: LiveThreadCardMetadata,
            isDirect: Bool = true,
            transportEnvironmentID: String = "",
            pinOrderKey: String? = nil
        ) {
            self.summary = summary
            self.updatedMs = updatedMs
            self.appliedSeq = appliedSeq
            self.activeRunID = activeRunID
            self.metadata = metadata
            self.isDirect = isDirect
            self.transportEnvironmentID = transportEnvironmentID
            self.pinOrderKey = pinOrderKey
        }
    }

    private struct TransportLifecycleEntry {
        let record: LiveThreadCardLifecycleRecord
        let isDirect: Bool
        let appliedSeq: UInt64
        let updatedMs: Int64
        let transportEnvironmentID: String
    }

    let lock = NSLock()
    let threadList = LiveThreadListCatalogStore()
    var cardsByEnv: [String: [String: CardEntry]] = [:] {
        didSet { invalidateLiveThreadsCacheLocked() }
    }
    private var lifecyclesByTransportAndScoped: [String: [String: TransportLifecycleEntry]] = [:]
    private var cardsRevision: UInt64 = 0
    private var cachedAllLiveThreads: (revision: UInt64, threads: [ThreadSummary])?
    private var cachedLiveThreadsByEnv: [String: (revision: UInt64, threads: [ThreadSummary])] = [:]
    private var cachedLiveThreadsIndex: (
        revision: UInt64,
        byMachineAndRaw: [String: [String: ThreadSummary]],
        metadataByEnvAndRaw: [String: [String: LiveThreadCardMetadata]]
    )?
    private var projectsByEnv: [String: [String: LiveProjectRecord]] = [:]
    private var inboxByEnv: [String: [InboxDecisionItem]] = [:]
    private var inboxMetaByID: [String: InboxResolutionMeta] = [:]
    private var threadRequestTargetsByID: [String: (environmentID: String, threadID: String)] = [:]
    private var pendingInboxParts: [String: PendingInboxParts] = [:]
    private var hostLabelsByEnv: [String: String] = [:]
    private var phoneIDByEnv: [String: String] = [:]
    private var phoneAlertsSupportedByEnv: [String: Bool] = [:]
    private var cardsCaughtUpEnvs: Set<String> = []
    private var bufferedPhoneAlerts: [(environmentID: String, socketID: String, event: HostPhoneAlertEvent)] = []
    private var _onPhoneAlert: (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostPhoneAlertEvent) -> Void)?
    private static let maxBufferedPhoneAlerts = 64
    private var _perfFallbackJSONParseCount: Int = 0
    private var seenPhoneAlertKeys: Set<String> = []
    private var seenPhoneAlertOrder: [String] = []
    private var seenTempWebAlertKeys: Set<String> = []
    private var seenTempWebAlertOrder: [String] = []
    private static let maxAlertDedupEntries = 256
    let rpcSession = LiveHostRpcSessionCoordinator()
    let catalog = LiveHostCatalogStore()
    let botSettings = LiveGoatCoreClientBotSettingsStore()
    let memory = LiveMemoryStore()
    let providerAccountsStore = LiveProviderAccountsStore()
    let livePreview = LivePreviewRelayBroker()

    var perfFallbackJSONParseCount: Int {
        lock.withLock { _perfFallbackJSONParseCount }
    }

    func resetPerfCounters() {
        lock.withLock { _perfFallbackJSONParseCount = 0 }
    }

    private func invalidateLiveThreadsCacheLocked() {
        cardsRevision &+= 1
        cachedAllLiveThreads = nil
        cachedLiveThreadsByEnv.removeAll(keepingCapacity: true)
        cachedLiveThreadsIndex = nil
    }

    var onPhoneHello: (@Sendable (_ environmentID: String, _ socketID: String) -> Void)?
    var onWorkspaceChanged: (@Sendable () -> Void)?
    /// Coalesced burst workspace change callback for high-frequency `card_changed`/`cards_changed`/`card_removed`
    /// frames; falls back to `onWorkspaceChanged` when unset.
    var onWorkspaceChangedBurst: (@Sendable () -> Void)?
    /// Fired when `fleet`, `fleet_delta`, or `cards_caught_up` changes offline/cached summary freshness.
    var onOfflineSummaryInvalidated: (@Sendable () -> Void)?
    /// Optional predicate gating per-card `.goatLiveThreadDidChange` emission so initial multi-host
    /// card bursts do not post thousands of notifications for unopened threads.
    var shouldNotifyCardThreadChanged: (@Sendable (_ environmentID: String, _ rawThreadID: String) -> Bool)?
    var onThreadChanged: (@Sendable (_ environmentID: String, _ rawThreadID: String) -> Void)?
    var onCardsCaughtUp: (@Sendable (_ environmentID: String) -> Void)?
    var onPushTargetUpdated: (@Sendable (_ environmentID: String, _ target: HostPushTarget) -> Void)?
    var onNotificationDismissed: (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostNotificationDismissEvent) -> Void)?
    var onPhoneAlert: (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostPhoneAlertEvent) -> Void)? {
        get { lock.withLock { _onPhoneAlert } }
        set {
            let drained: [(environmentID: String, socketID: String, event: HostPhoneAlertEvent)] = lock.withLock {
                _onPhoneAlert = newValue
                guard newValue != nil else { return [] }
                let out = bufferedPhoneAlerts
                bufferedPhoneAlerts.removeAll()
                return out
            }
            if let handler = newValue {
                for item in drained {
                    handler(item.environmentID, item.socketID, item.event)
                }
            }
        }
    }
    var onTemporaryWebSessionAlert: (@Sendable (_ environmentID: String, _ alert: HostTemporaryWebSessionAlertEvent) -> Void)?

    func caughtUpCardEnvironments() -> Set<String> {
        lock.withLock { cardsCaughtUpEnvs }
    }

    func supportsPhoneAlerts(for environmentID: String) -> Bool {
        lock.withLock { phoneAlertsSupportedByEnv[environmentID] ?? false }
    }

    static func buildPongReplyIfPing(root: [String: Any]) -> String? {
        guard (root["type"] as? String) == "ping" else { return nil }
        let at = (root["at"] as? String).flatMap { $0.isEmpty ? nil : $0 } ?? currentRFC3339UTC()
        return LiveGoatCoreClientProjections.encodeJSON(["type": "pong", "at": at])
    }

    static func buildPongReplyIfPing(_ rawJSON: String) -> String? {
        guard rawJSON.contains("\"ping\""),
              let obj = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else {
            return nil
        }
        return buildPongReplyIfPing(root: obj)
    }

    func phoneID(for environmentID: String) -> String? {
        lock.withLock { phoneIDByEnv[environmentID] }
    }

    func inboxResolutionMeta(for itemID: String) -> InboxResolutionMeta? {
        lock.withLock { inboxMetaByID[itemID] }
    }

    func recordThreadRequestTarget(requestID: String, environmentID: String, threadID: String) {
        let req = requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        let tid = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !req.isEmpty, !tid.isEmpty else { return }
        lock.withLock {
            threadRequestTargetsByID[req] = (environmentID: environmentID, threadID: tid)
        }
    }

    func threadRequestTarget(for requestID: String) -> (environmentID: String, threadID: String)? {
        lock.withLock { threadRequestTargetsByID[requestID] }
    }

    func threadCardMetadata(environmentID: String, rawThreadID: String) -> LiveThreadCardMetadata? {
        let scoped = HostScopedThreadID.format(environmentID: environmentID, threadID: rawThreadID)
        return lock.withLock { cardsByEnv[environmentID]?[scoped]?.metadata }
    }

    func liveCardMetadataByRawID(environmentID: String) -> [String: LiveThreadCardMetadata] {
        lock.withLock {
            var out: [String: LiveThreadCardMetadata] = [:]
            for (scopedID, entry) in cardsByEnv[environmentID] ?? [:] {
                out[HostScopedThreadID.rawThreadID(from: scopedID)] = entry.metadata
            }
            return out
        }
    }

    private var parsedBotProfilesByEnv: [String: [String: (rawJSON: String, parsed: ParsedBotProfile?)]] = [:]
    private var parsedBotBundlesByKey: [String: (rawJSON: String, parsed: [ParsedBotProfile])] = [:]

    func hasLiveThreads() -> Bool {
        lock.withLock {
            cardsByEnv.values.contains { !$0.isEmpty }
        }
    }

    /// Deterministic card precedence for relayed-vs-direct & multi-hub deduplication:
    /// direct paired host ALWAYS beats relayed copy; among relayed copies prefer higher appliedSeq,
    /// then newer updatedMs, then lexicographically smallest transport environment ID.
    private static func shouldPreferCard(_ lhs: CardEntry, over rhs: CardEntry) -> Bool {
        if lhs.isDirect != rhs.isDirect { return lhs.isDirect }
        if lhs.appliedSeq != rhs.appliedSeq { return lhs.appliedSeq > rhs.appliedSeq }
        if lhs.updatedMs != rhs.updatedMs { return lhs.updatedMs > rhs.updatedMs }
        return lhs.transportEnvironmentID < rhs.transportEnvironmentID
    }

    private static func shouldPreferLifecycle(
        _ lhs: TransportLifecycleEntry,
        over rhs: TransportLifecycleEntry
    ) -> Bool {
        if lhs.isDirect != rhs.isDirect { return lhs.isDirect }
        if lhs.appliedSeq != rhs.appliedSeq { return lhs.appliedSeq > rhs.appliedSeq }
        if lhs.updatedMs != rhs.updatedMs { return lhs.updatedMs > rhs.updatedMs }
        return lhs.transportEnvironmentID < rhs.transportEnvironmentID
    }

    private static func sortCardEntries(_ entries: [CardEntry]) -> [ThreadSummary] {
        entries.sorted { lhs, rhs in
            if lhs.summary.isPinned != rhs.summary.isPinned {
                return lhs.summary.isPinned
            }
            if lhs.summary.isPinned {
                switch (lhs.pinOrderKey, rhs.pinOrderKey) {
                case let (lKey?, rKey?) where lKey != rKey:
                    return lKey < rKey
                case (_?, nil):
                    return true
                case (nil, _?):
                    return false
                default:
                    break
                }
            }
            return lhs.updatedMs > rhs.updatedMs
        }.map(\.summary)
    }

    func pinOrderKey(forScopedID scopedID: String) -> String? {
        lock.withLock {
            var best: CardEntry?
            for envCards in cardsByEnv.values {
                guard let entry = envCards[scopedID] else { continue }
                if let current = best {
                    if Self.shouldPreferCard(entry, over: current) { best = entry }
                } else {
                    best = entry
                }
            }
            return best?.pinOrderKey
        }
    }

    /// Returns pinned threads with their `pinOrderKey`s in display order for an owning machine.
    func pinnedEntriesInOrder(forMachineID machineID: String) -> [(scopedID: String, pinOrderKey: String?)] {
        lock.withLock {
            var deduped: [String: CardEntry] = [:]
            for envCards in cardsByEnv.values {
                for (scopedID, entry) in envCards where entry.summary.isPinned && !entry.summary.isArchived {
                    let owner = entry.summary.machineID.isEmpty ? entry.transportEnvironmentID : entry.summary.machineID
                    guard owner == machineID else { continue }
                    if let existing = deduped[scopedID] {
                        if Self.shouldPreferCard(entry, over: existing) { deduped[scopedID] = entry }
                    } else {
                        deduped[scopedID] = entry
                    }
                }
            }
            let sorted = deduped.sorted { lhs, rhs in
                switch (lhs.value.pinOrderKey, rhs.value.pinOrderKey) {
                case let (lKey?, rKey?) where lKey != rKey:
                    return lKey < rKey
                case (_?, nil):
                    return true
                case (nil, _?):
                    return false
                default:
                    break
                }
                if lhs.value.updatedMs != rhs.value.updatedMs {
                    return lhs.value.updatedMs > rhs.value.updatedMs
                }
                return lhs.key < rhs.key
            }
            return sorted.map { ($0.key, $0.value.pinOrderKey) }
        }
    }

    /// Seeds a provisional relayed lifecycle record (e.g., right after `startFleetThread` or federated FTS search)
    /// without overwriting an existing direct lifecycle record for the same scoped thread ID.
    func seedProvisionalLifecycle(_ record: LiveThreadCardLifecycleRecord, forScopedID scopedID: String) {
        let entry = TransportLifecycleEntry(
            record: record,
            isDirect: record.remoteMachineNodeID == nil,
            appliedSeq: record.appliedSeq,
            updatedMs: record.updatedAtMs,
            transportEnvironmentID: record.transportEnvironmentID
        )
        let winner = lock.withLock { () -> LiveThreadCardLifecycleRecord? in
            if lifecyclesByTransportAndScoped[record.transportEnvironmentID]?[scopedID] == nil {
                lifecyclesByTransportAndScoped[record.transportEnvironmentID, default: [:]][scopedID] = entry
            }
            return winningLifecycleLocked(forScopedID: scopedID)?.record
        }
        if let winner {
            threadList.recordLifecycle(winner, forScopedID: scopedID)
        }
    }

    private func winningLifecycleLocked(forScopedID scopedID: String) -> TransportLifecycleEntry? {
        var best: TransportLifecycleEntry?
        for byScoped in lifecyclesByTransportAndScoped.values {
            guard let candidate = byScoped[scopedID] else { continue }
            if let current = best {
                if Self.shouldPreferLifecycle(candidate, over: current) {
                    best = candidate
                }
            } else {
                best = candidate
            }
        }
        return best
    }

    func liveThreads(environmentID: String? = nil) -> [ThreadSummary] {
        lock.withLock {
            if let environmentID {
                if let cached = cachedLiveThreadsByEnv[environmentID], cached.revision == cardsRevision {
                    return cached.threads
                }
                var deduped: [String: CardEntry] = [:]
                for entry in (cardsByEnv[environmentID] ?? [:]).values {
                    let canonicalKey = entry.summary.id
                    if let existing = deduped[canonicalKey] {
                        if Self.shouldPreferCard(entry, over: existing) { deduped[canonicalKey] = entry }
                    } else {
                        deduped[canonicalKey] = entry
                    }
                }
                let sorted = Self.sortCardEntries(Array(deduped.values))
                cachedLiveThreadsByEnv[environmentID] = (revision: cardsRevision, threads: sorted)
                return sorted
            }
            if let cached = cachedAllLiveThreads, cached.revision == cardsRevision {
                return cached.threads
            }
            var deduped: [String: CardEntry] = [:]
            for envCards in cardsByEnv.values {
                for entry in envCards.values {
                    let canonicalKey = entry.summary.id
                    if let existing = deduped[canonicalKey] {
                        if Self.shouldPreferCard(entry, over: existing) {
                            deduped[canonicalKey] = entry
                        }
                    } else {
                        deduped[canonicalKey] = entry
                    }
                }
            }
            let sorted = Self.sortCardEntries(Array(deduped.values))
            cachedAllLiveThreads = (revision: cardsRevision, threads: sorted)
            return sorted
        }
    }

    /// Single-pass O(N) cached index of live threads and card metadata grouped by environment + raw thread ID,
    /// applying direct-beats-relayed deduplication and eliminating per-machine O(M×N) rescans inside `projectWorkspaceBots`.
    func liveThreadsIndexForBots() -> (
        byMachineAndRaw: [String: [String: ThreadSummary]],
        metadataByEnvAndRaw: [String: [String: LiveThreadCardMetadata]]
    ) {
        lock.withLock {
            if let cached = cachedLiveThreadsIndex, cached.revision == cardsRevision {
                return (cached.byMachineAndRaw, cached.metadataByEnvAndRaw)
            }
            var byMachine: [String: [String: ThreadSummary]] = [:]
            var bestEntryByMachine: [String: [String: CardEntry]] = [:]
            var metaByEnv: [String: [String: LiveThreadCardMetadata]] = [:]
            for (envID, envCards) in cardsByEnv {
                var envMeta: [String: LiveThreadCardMetadata] = [:]
                envMeta.reserveCapacity(envCards.count)
                for (scopedID, entry) in envCards {
                    let raw = HostScopedThreadID.rawThreadID(from: scopedID)
                    envMeta[raw] = entry.metadata
                    let machineKey = entry.summary.machineID.isEmpty ? envID : entry.summary.machineID
                    var machineMap = byMachine[machineKey] ?? [:]
                    var machineEntries = bestEntryByMachine[machineKey] ?? [:]
                    if let prev = machineEntries[raw] {
                        if Self.shouldPreferCard(entry, over: prev) {
                            machineMap[raw] = entry.summary
                            machineEntries[raw] = entry
                            byMachine[machineKey] = machineMap
                            bestEntryByMachine[machineKey] = machineEntries
                        }
                    } else {
                        machineMap[raw] = entry.summary
                        machineEntries[raw] = entry
                        byMachine[machineKey] = machineMap
                        bestEntryByMachine[machineKey] = machineEntries
                    }
                    if machineKey != envID {
                        var transportMap = byMachine[envID] ?? [:]
                        var transportEntries = bestEntryByMachine[envID] ?? [:]
                        if let prev = transportEntries[raw] {
                            if Self.shouldPreferCard(entry, over: prev) {
                                transportMap[raw] = entry.summary
                                transportEntries[raw] = entry
                                byMachine[envID] = transportMap
                                bestEntryByMachine[envID] = transportEntries
                            }
                        } else {
                            transportMap[raw] = entry.summary
                            transportEntries[raw] = entry
                            byMachine[envID] = transportMap
                            bestEntryByMachine[envID] = transportEntries
                        }
                    }
                }
                metaByEnv[envID] = envMeta
            }
            cachedLiveThreadsIndex = (revision: cardsRevision, byMachineAndRaw: byMachine, metadataByEnvAndRaw: metaByEnv)
            return (byMachine, metaByEnv)
        }
    }

    /// Incrementally caches `ParsedBotProfile` per `(envID, botID, rawJSON)` so unchanged bot profiles are
    /// never re-parsed via `JSONSerialization` on subsequent workspace snapshots (0 parses on card updates).
    func parsedBotProfiles(environmentID: String, botsByID: [String: String]) -> [ParsedBotProfile] {
        guard !botsByID.isEmpty else { return [] }
        let existing = lock.withLock { parsedBotProfilesByEnv[environmentID] ?? [:] }
        var nextCache: [String: (rawJSON: String, parsed: ParsedBotProfile?)] = [:]
        nextCache.reserveCapacity(botsByID.count)
        var profiles: [ParsedBotProfile] = []
        profiles.reserveCapacity(botsByID.count)
        for (botID, rawJSON) in botsByID {
            if let hit = existing[botID], hit.rawJSON == rawJSON {
                nextCache[botID] = hit
                if let parsed = hit.parsed { profiles.append(parsed) }
            } else {
                let parsed = LiveGoatCoreClientProjections.parseBotProfile(json: rawJSON)
                nextCache[botID] = (rawJSON: rawJSON, parsed: parsed)
                if let parsed { profiles.append(parsed) }
            }
        }
        lock.withLock {
            parsedBotProfilesByEnv[environmentID] = nextCache
        }
        return LiveGoatCoreClientProjections.sortParsedBotProfiles(profiles)
    }

    /// Incrementally caches parsed `list_bots` JSON bundles keyed by `(bundleKey, rawJSON)`.
    func parsedBotBundle(bundleKey: String, rawJSON: String) -> [ParsedBotProfile] {
        if let hit = lock.withLock({ parsedBotBundlesByKey[bundleKey] }), hit.rawJSON == rawJSON {
            return hit.parsed
        }
        let parsed = LiveGoatCoreClientProjections.parseBotProfiles(json: rawJSON)
        lock.withLock {
            parsedBotBundlesByKey[bundleKey] = (rawJSON: rawJSON, parsed: parsed)
        }
        return parsed
    }

    func clearParsedBotCaches(forEnvironment environmentID: String? = nil) {
        lock.withLock {
            if let environmentID {
                parsedBotProfilesByEnv.removeValue(forKey: environmentID)
                parsedBotBundlesByKey.removeValue(forKey: "env:\(environmentID)")
                parsedBotBundlesByKey.removeValue(forKey: "hub:\(environmentID)")
            } else {
                parsedBotProfilesByEnv.removeAll()
                parsedBotBundlesByKey.removeAll()
            }
        }
    }

    func liveInboxItems(environmentID: String? = nil) -> [InboxDecisionItem] {
        lock.withLock {
            if let environmentID {
                return inboxByEnv[environmentID] ?? []
            }
            return inboxByEnv.values.flatMap { $0 }
        }
    }

    func hasAuthoritativeInbox() -> Bool {
        lock.withLock { !inboxByEnv.isEmpty }
    }

    func hostLabel(for environmentID: String) -> String? {
        lock.withLock { hostLabelsByEnv[environmentID] }
    }

    func clearEnvironment(_ environmentID: String) {
        let survivingLifecycles: [(scopedID: String, record: LiveThreadCardLifecycleRecord)] = lock.withLock {
            let removedKeys = Array((lifecyclesByTransportAndScoped.removeValue(forKey: environmentID) ?? [:]).keys)
            cardsByEnv.removeValue(forKey: environmentID)
            projectsByEnv.removeValue(forKey: environmentID)
            inboxByEnv.removeValue(forKey: environmentID)
            pendingInboxParts.removeValue(forKey: environmentID)
            phoneIDByEnv.removeValue(forKey: environmentID)
            phoneAlertsSupportedByEnv.removeValue(forKey: environmentID)
            cardsCaughtUpEnvs.remove(environmentID)
            parsedBotProfilesByEnv.removeValue(forKey: environmentID)
            parsedBotBundlesByKey.removeValue(forKey: "env:\(environmentID)")
            parsedBotBundlesByKey.removeValue(forKey: "hub:\(environmentID)")
            inboxMetaByID = inboxMetaByID.filter { $0.value.environmentID != environmentID }
            threadRequestTargetsByID = threadRequestTargetsByID.filter { $0.value.environmentID != environmentID }
            let alertPrefix = "\(environmentID)\u{0000}"
            seenPhoneAlertKeys = seenPhoneAlertKeys.filter { !$0.hasPrefix(alertPrefix) }
            seenPhoneAlertOrder.removeAll { $0.hasPrefix(alertPrefix) }
            seenTempWebAlertKeys = seenTempWebAlertKeys.filter { !$0.hasPrefix(alertPrefix) }
            seenTempWebAlertOrder.removeAll { $0.hasPrefix(alertPrefix) }
            return removedKeys.compactMap { scoped in
                winningLifecycleLocked(forScopedID: scoped).map { (scoped, $0.record) }
            }
        }
        threadList.clearEnvironment(environmentID)
        for item in survivingLifecycles {
            threadList.recordLifecycle(item.record, forScopedID: item.scopedID)
        }
        rpcSession.clearEnvironment(environmentID)
        catalog.clearEnvironment(environmentID)
        botSettings.clearEnvironment(environmentID)
        memory.clear(environmentID)
        providerAccountsStore.clear(environmentID)
        livePreview.clearEnvironment(environmentID)
    }

    func handleInboundFrame(
        environmentID: String,
        socketID: String = "",
        rawJSON: String,
        preParsedRoot: [String: Any]? = nil,
        machineNameLookup: (String) -> String
    ) {
        let root: [String: Any]
        if let preParsedRoot {
            root = preParsedRoot
        } else {
            lock.withLock { _perfFallbackJSONParseCount += 1 }
            guard let parsed = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) else { return }
            root = parsed
        }
        guard let frameType = root["type"] as? String else {
            return
        }
        if frameType != "phone_hello" {
            memory.handle(frameType, root: root, environmentID: environmentID, socketID: socketID)
            livePreview.handleFrame(frameType, root: root, environmentID: environmentID)
        }
        var workspaceChangedImmediate = botSettings.handleFrame(frameType, root: root, environmentID: environmentID)
        var workspaceChangedBurst = false
        var changedThreadsToNotify: [(environmentID: String, rawThreadID: String)] = []
        var cardsCaughtUpEnv: String?
        switch frameType {
        case "phone_hello":
            let reportedEnv = (root["environmentId"] as? String) ?? ""
            let label = (root["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            GoatCoreLog.info("Received phone_hello env=\(environmentID) reportedEnv=\(reportedEnv) label=\(label)")
            if !label.isEmpty { lock.withLock { hostLabelsByEnv[environmentID] = label } }
            if let phoneID = (root["phoneId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !phoneID.isEmpty {
                lock.withLock { phoneIDByEnv[environmentID] = phoneID }
            }
            if let nodeID = (root["nodeId"] as? String) ?? (reportedEnv.isEmpty ? nil : reportedEnv),
               MobileWireRoutingBridge.isValidHostEnvironmentID(nodeID) {
                catalog.recordLocalNodeID(nodeID, forTransport: environmentID)
            }
            let helloObj = root["hello"] as? [String: Any]
            let capabilities = (root["capabilities"] as? [String]) ?? (helloObj?["capabilities"] as? [String]) ?? []
            lock.withLock {
                phoneAlertsSupportedByEnv[environmentID] = capabilities.contains("phone_alerts/1")
            }
            catalog.updateBotChatTabsSupport(from: root, environmentID: environmentID)
            if let pushObj = root["push"] as? [String: Any],
               let baseURL = (pushObj["baseUrl"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
               let accountID = (pushObj["accountId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
                let entitlement = (pushObj["entitlement"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                onPushTargetUpdated?(environmentID, HostPushTarget(baseURL: baseURL, accountID: accountID, entitlement: entitlement))
            }
            // Promote socketIDByEnv via onPhoneHello BEFORE notifying livePreview/memory consumers so
            // reconnect handlers never race against an unpromoted pendingSocketIDByEnv.
            onPhoneHello?(environmentID, socketID)
            memory.handle(frameType, root: root, environmentID: environmentID, socketID: socketID)
            livePreview.handleFrame(frameType, root: root, environmentID: environmentID)
            memory.notifyAccessChanged(environmentID)
            workspaceChangedImmediate = true

        case "projects":
            handleProjectsFrame(root, environmentID: environmentID)
            catalog.updateProjects(from: root, environmentID: environmentID)
            workspaceChangedImmediate = true

        case "providers":
            catalog.updateProviders(from: root, environmentID: environmentID)
            if threadList.updateProviders(from: root, environmentID: environmentID) {
                backPatchProviderDrivers(for: environmentID)
            }
            receiveProviderAccounts(root, environmentID: environmentID, socketID: socketID, label: machineNameLookup(environmentID))
            workspaceChangedImmediate = true

        case "fleet":
            catalog.updateFleet(from: root, transportEnvironmentID: environmentID)
            onOfflineSummaryInvalidated?()
            workspaceChangedImmediate = true

        case "fleet_summary":
            catalog.updateFleetSummary(from: root, transportEnvironmentID: environmentID)
            workspaceChangedImmediate = true

        case "fleet_delta":
            catalog.updateFleetDelta(from: root, transportEnvironmentID: environmentID)
            onOfflineSummaryInvalidated?()
            workspaceChangedImmediate = true

        case "bot_upsert":
            if botSettings.handleFrame("bot_changed", root: root, environmentID: environmentID) {
                workspaceChangedImmediate = true
            }

        case "bot_delete":
            if botSettings.handleFrame("bot_removed", root: root, environmentID: environmentID) {
                workspaceChangedImmediate = true
            }

        case "bot_profiles":
            let list = (root["bots"] as? [[String: Any]]) ?? (root["profiles"] as? [[String: Any]]) ?? []
            for botObj in list { botSettings.upsertBotProfileObject(environmentID: environmentID, botObject: botObj) }
            if !list.isEmpty { workspaceChangedImmediate = true }

        case "host_status":
            threadList.updateHostStatus(from: root, environmentID: environmentID)
            catalog.updatePoolOwner(from: root, environmentID: environmentID)
            catalog.updateBotChatTabsSupport(from: root, environmentID: environmentID)
            workspaceChangedImmediate = true

        case "cards_reset":
            let rawRemoteNode = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let canonicalRemote = rawRemoteNode.isEmpty
                ? ""
                : (catalog.transportEnvironmentID(forLocalNodeID: rawRemoteNode) ?? rawRemoteNode)
            let (removedKeys, surviving): ([String], [(scopedID: String, record: LiveThreadCardLifecycleRecord)]) = lock.withLock {
                var removed: [String] = []
                if canonicalRemote.isEmpty {
                    removed = Array((cardsByEnv.removeValue(forKey: environmentID) ?? [:]).keys)
                    lifecyclesByTransportAndScoped.removeValue(forKey: environmentID)
                } else {
                    if let current = cardsByEnv[environmentID] {
                        removed = current.compactMap { ($0.value.summary.machineID == canonicalRemote || $0.value.summary.machineID == rawRemoteNode) ? $0.key : nil }
                        cardsByEnv[environmentID] = current.filter {
                            $0.value.summary.machineID != canonicalRemote && $0.value.summary.machineID != rawRemoteNode
                        }
                    }
                    if var transportLife = lifecyclesByTransportAndScoped[environmentID] {
                        for key in removed { transportLife.removeValue(forKey: key) }
                        lifecyclesByTransportAndScoped[environmentID] = transportLife
                    }
                }
                let survivors = removed.compactMap { scoped in
                    winningLifecycleLocked(forScopedID: scoped).map { (scoped, $0.record) }
                }
                return (removed, survivors)
            }
            let survivorKeys = Set(surviving.map(\.scopedID))
            for key in removedKeys where !survivorKeys.contains(key) {
                threadList.removeLifecycle(forScopedID: key)
            }
            for item in surviving {
                threadList.recordLifecycle(item.record, forScopedID: item.scopedID)
            }
            workspaceChangedBurst = true

        case "card_changed":
            if let card = root["card"] as? [String: Any] {
                changedThreadsToNotify = upsertCards([card], environmentID: environmentID, machineNameLookup: machineNameLookup)
                workspaceChangedBurst = true
            }

        case "cards_changed":
            if let cards = root["cards"] as? [[String: Any]], !cards.isEmpty {
                changedThreadsToNotify = upsertCards(cards, environmentID: environmentID, machineNameLookup: machineNameLookup)
                workspaceChangedBurst = true
            }

        case "card_removed":
            if let threadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !threadID.isEmpty {
                let rawTargetEnv = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
                    .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                let canonicalEnv = rawTargetEnv.flatMap { catalog.transportEnvironmentID(forLocalNodeID: $0) }
                    ?? rawTargetEnv
                    ?? environmentID
                let scoped = HostScopedThreadID.format(environmentID: canonicalEnv, threadID: threadID)
                let survivingWinner: LiveThreadCardLifecycleRecord? = lock.withLock {
                    _ = cardsByEnv[environmentID]?.removeValue(forKey: scoped)
                    _ = lifecyclesByTransportAndScoped[environmentID]?.removeValue(forKey: scoped)
                    if let rawTargetEnv, rawTargetEnv != canonicalEnv {
                        let legacyScoped = HostScopedThreadID.format(environmentID: rawTargetEnv, threadID: threadID)
                        _ = cardsByEnv[environmentID]?.removeValue(forKey: legacyScoped)
                        _ = lifecyclesByTransportAndScoped[environmentID]?.removeValue(forKey: legacyScoped)
                    }
                    return winningLifecycleLocked(forScopedID: scoped)?.record
                }
                if let survivingWinner {
                    threadList.recordLifecycle(survivingWinner, forScopedID: scoped)
                } else {
                    threadList.removeLifecycle(forScopedID: scoped)
                    catalog.setComposerConfigBaseline(nil, forScopedThread: scoped)
                }
                workspaceChangedBurst = true
            }

        case "cards_caught_up":
            let count = lock.withLock { () -> Int in
                cardsCaughtUpEnvs.insert(environmentID)
                return cardsByEnv[environmentID]?.count ?? 0
            }
            GoatCoreLog.info("Cards caught up env=\(environmentID) count=\(count)")
            onOfflineSummaryInvalidated?()
            workspaceChangedImmediate = true
            cardsCaughtUpEnv = environmentID

        case "inbox":
            handleInboxFrame(root, environmentID: environmentID, machineNameLookup: machineNameLookup)
            workspaceChangedImmediate = true

        case "thread_event", "thread_event_batch", "thread_reset", "thread_caught_up", "item_started":
            if let (targetEnv, rawThreadID) = Self.extractThreadFrameTarget(from: root, environmentID: environmentID) {
                if frameType == "thread_event", let line = root["line"] as? [String: Any] {
                    registerInlineRequestTargets(in: [line], environmentID: targetEnv, rawThreadID: rawThreadID)
                } else if frameType == "thread_event_batch", let lines = root["lines"] as? [[String: Any]] {
                    registerInlineRequestTargets(in: lines, environmentID: targetEnv, rawThreadID: rawThreadID)
                }
                onThreadChanged?(targetEnv, rawThreadID)
            }

        case "notification_dismissed":
            if let threadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !threadID.isEmpty,
               let seq = LiveGoatCoreClientProjections.uint64Value(root["sequence"]),
               let rawReason = (root["reason"] as? String)?.lowercased(),
               let reason = HostNotificationDismissEvent.Reason(rawValue: rawReason) {
                let requestID = (root["requestId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                let openAsks = UInt32(clamping: LiveGoatCoreClientProjections.uint64Value(root["threadOpenAsks"]) ?? 0)
                let badgeCount = LiveGoatCoreClientProjections.uint64Value(root["badgeCount"]).map { UInt32(clamping: $0) }
                let event = HostNotificationDismissEvent(
                    environmentID: environmentID,
                    sequence: seq,
                    threadID: threadID,
                    requestID: requestID,
                    reason: reason,
                    threadOpenAsks: openAsks,
                    badgeCount: badgeCount
                )
                onNotificationDismissed?(environmentID, socketID, event)
            }

        case "phone_alert":
            handlePhoneAlertFrame(root, environmentID: environmentID, socketID: socketID)

        case "temporary_web_session_alert":
            handleTemporaryWebSessionAlertFrame(root, environmentID: environmentID)

        case "error":
            let code = (root["code"] as? String) ?? "unknown"
            let msg = (root["message"] as? String) ?? ""
            let reqID = (root["reqId"] as? String) ?? ""
            let subID = (root["subId"] as? String) ?? ""
            GoatCoreLog.warning("Host error frame env=\(environmentID) code=\(code) reqId=\(reqID) subId=\(subID) msg=\(msg)")

        default:
            break
        }
        if workspaceChangedImmediate {
            onWorkspaceChanged?()
        } else if workspaceChangedBurst {
            if let burst = onWorkspaceChangedBurst {
                burst()
            } else {
                onWorkspaceChanged?()
            }
        }
        if let cardsCaughtUpEnv {
            onCardsCaughtUp?(cardsCaughtUpEnv)
        }
        for changed in changedThreadsToNotify {
            if shouldNotifyCardThreadChanged?(changed.environmentID, changed.rawThreadID) ?? true {
                onThreadChanged?(changed.environmentID, changed.rawThreadID)
            }
        }
    }

    private static func extractThreadFrameTarget(
        from root: [String: Any],
        environmentID: String
    ) -> (environmentID: String, rawThreadID: String)? {
        guard let rawThreadID = (root["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !rawThreadID.isEmpty else {
            return nil
        }
        let remoteNode = ((root["machine"] as? [String: Any])?["nodeId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let targetEnv = remoteNode.flatMap { MobileWireRoutingBridge.isValidHostEnvironmentID($0) ? $0 : nil } ?? environmentID
        return (targetEnv, rawThreadID)
    }

    private func handlePhoneAlertFrame(_ root: [String: Any], environmentID: String, socketID: String) {
        guard let event = HostPhoneAlertEvent.parse(from: root, environmentID: environmentID) else {
            return
        }
        let dedupKey = "\(environmentID)\u{0000}\(event.eventID)"
        let (accepted, handler): (Bool, (@Sendable (_ environmentID: String, _ socketID: String, _ event: HostPhoneAlertEvent) -> Void)?) = lock.withLock {
            guard seenPhoneAlertKeys.insert(dedupKey).inserted else { return (false, nil) }
            seenPhoneAlertOrder.append(dedupKey)
            if seenPhoneAlertOrder.count > Self.maxAlertDedupEntries {
                let evicted = seenPhoneAlertOrder.removeFirst()
                seenPhoneAlertKeys.remove(evicted)
            }
            if let existing = _onPhoneAlert {
                return (true, existing)
            }
            bufferedPhoneAlerts.append((environmentID, socketID, event))
            if bufferedPhoneAlerts.count > Self.maxBufferedPhoneAlerts {
                bufferedPhoneAlerts.removeFirst(bufferedPhoneAlerts.count - Self.maxBufferedPhoneAlerts)
            }
            return (true, nil)
        }
        guard accepted else { return }
        handler?(environmentID, socketID, event)
        NotificationCenter.default.post(
            name: .goatLivePhoneAlert,
            object: nil,
            userInfo: ["event": event]
        )
    }

    private func handleTemporaryWebSessionAlertFrame(_ root: [String: Any], environmentID: String) {
        let payload = (root["alert"] as? [String: Any]) ?? root
        guard let sessionID = (payload["sessionId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
              let origin = (payload["origin"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
              let createdAt = (payload["createdAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty,
              let expiresAt = (payload["expiresAt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty else {
            return
        }
        let dedupKey = "\(environmentID)\u{0000}\(sessionID)"
        let accepted: Bool = lock.withLock {
            guard seenTempWebAlertKeys.insert(dedupKey).inserted else { return false }
            seenTempWebAlertOrder.append(dedupKey)
            if seenTempWebAlertOrder.count > Self.maxAlertDedupEntries {
                let evicted = seenTempWebAlertOrder.removeFirst()
                seenTempWebAlertKeys.remove(evicted)
            }
            return true
        }
        guard accepted else { return }
        let browserLabel = (payload["browserLabel"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let ipRegion = (payload["ipRegion"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let alert = HostTemporaryWebSessionAlertEvent(
            environmentID: environmentID,
            sessionID: sessionID,
            origin: origin,
            browserLabel: browserLabel,
            ipRegion: ipRegion,
            createdAt: createdAt,
            expiresAt: expiresAt
        )
        onTemporaryWebSessionAlert?(environmentID, alert)
        NotificationCenter.default.post(
            name: .goatLiveTemporaryWebSessionAlert,
            object: nil,
            userInfo: ["alert": alert]
        )
    }

    private func registerInlineRequestTargets(in lines: [[String: Any]], environmentID: String, rawThreadID: String) {
        for line in lines {
            if let reqID = (line["requestId"] as? String)?.nilIfEmpty {
                recordThreadRequestTarget(requestID: reqID, environmentID: environmentID, threadID: rawThreadID)
            }
            if let nested = line["item"] as? [String: Any],
               let reqID = (nested["requestId"] as? String)?.nilIfEmpty {
                recordThreadRequestTarget(requestID: reqID, environmentID: environmentID, threadID: rawThreadID)
            }
        }
    }

    private func handleProjectsFrame(_ root: [String: Any], environmentID: String) {
        guard let projects = root["projects"] as? [[String: Any]] else { return }
        var map: [String: LiveProjectRecord] = [:]
        for project in projects {
            guard let id = (project["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty else { continue }
            let rawTitle = (project["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? (project["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            let cleanTitle = rawTitle.flatMap { Self.looksLikeUUID($0) ? nil : $0 }
            let rootPath = (project["workspaceRoot"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
                ?? (project["root"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            map[id] = LiveProjectRecord(title: cleanTitle, workspaceRoot: rootPath)
        }
        lock.withLock {
            projectsByEnv[environmentID] = map
            guard var envCards = cardsByEnv[environmentID] else { return }
            var changed = false
            for (key, entry) in envCards {
                guard let pid = entry.metadata.projectID, let proj = map[pid] else { continue }
                let s = entry.summary
                let joinedTitle = proj.title ?? s.projectTitle
                let joinedRoot = proj.workspaceRoot ?? s.projectWorkspaceRoot
                guard joinedTitle != s.projectTitle || joinedRoot != s.projectWorkspaceRoot else { continue }
                let updated = s.copying(
                    projectName: joinedTitle ?? "",
                    projectTitle: joinedTitle,
                    projectWorkspaceRoot: joinedRoot
                )
                let nextMeta = LiveThreadCardMetadata(
                    projectID: entry.metadata.projectID,
                    workspaceRoot: entry.metadata.workspaceRoot ?? joinedRoot,
                    currentBranch: entry.metadata.currentBranch,
                    sideChatOfThreadID: entry.metadata.sideChatOfThreadID,
                    latestAnswerExcerpt: entry.metadata.latestAnswerExcerpt,
                    activeRunStartedAt: entry.metadata.activeRunStartedAt,
                    engine: entry.metadata.engine
                )
                envCards[key] = CardEntry(
                    summary: updated,
                    updatedMs: entry.updatedMs,
                    appliedSeq: entry.appliedSeq,
                    activeRunID: entry.activeRunID,
                    metadata: nextMeta,
                    isDirect: entry.isDirect,
                    transportEnvironmentID: entry.transportEnvironmentID,
                    pinOrderKey: entry.pinOrderKey
                )
                changed = true
            }
            if changed {
                cardsByEnv[environmentID] = envCards
            }
        }
    }

    @discardableResult
    private func upsertCards(
        _ cards: [[String: Any]],
        environmentID: String,
        machineNameLookup: (String) -> String
    ) -> [(environmentID: String, rawThreadID: String)] {
        let (cachedLabel, projects) = lock.withLock {
            (hostLabelsByEnv[environmentID], projectsByEnv[environmentID] ?? [:])
        }
        let defaultName = cachedLabel ?? machineNameLookup(environmentID)
        var parsed: [(key: String, entry: CardEntry, lifecycle: LiveThreadCardLifecycleRecord)] = []
        parsed.reserveCapacity(cards.count)
        for obj in cards {
            if let item = parseThreadCard(
                obj, environmentID: environmentID, defaultEnvName: defaultName, projects: projects
            ) {
                parsed.append(item)
            }
        }
        guard !parsed.isEmpty else { return [] }
        let (changedThreads, winningLifecycles) = lock.withLock {
            () -> ([(environmentID: String, rawThreadID: String)], [(scopedID: String, record: LiveThreadCardLifecycleRecord)]) in
            var envCards = cardsByEnv[environmentID] ?? [:]
            var transportLifecycles = lifecyclesByTransportAndScoped[environmentID] ?? [:]
            var changed: [(environmentID: String, rawThreadID: String)] = []
            var winners: [(scopedID: String, record: LiveThreadCardLifecycleRecord)] = []
            for item in parsed {
                let previous = envCards[item.key]
                envCards[item.key] = item.entry
                transportLifecycles[item.key] = TransportLifecycleEntry(
                    record: item.lifecycle,
                    isDirect: item.entry.isDirect,
                    appliedSeq: item.entry.appliedSeq,
                    updatedMs: item.entry.updatedMs,
                    transportEnvironmentID: environmentID
                )
                let progressed = previous == nil
                    || item.entry.appliedSeq != previous?.appliedSeq
                    || item.entry.summary.runState != previous?.summary.runState
                    || item.entry.summary.status != previous?.summary.status
                    || item.entry.activeRunID != previous?.activeRunID
                    || item.entry.updatedMs > (previous?.updatedMs ?? 0)
                if progressed {
                    let rawID = HostScopedThreadID.rawThreadID(from: item.key)
                    let targetEnv = item.entry.summary.machineID.isEmpty ? environmentID : item.entry.summary.machineID
                    changed.append((environmentID: targetEnv, rawThreadID: rawID))
                }
            }
            cardsByEnv[environmentID] = envCards
            lifecyclesByTransportAndScoped[environmentID] = transportLifecycles
            for item in parsed {
                if let winner = winningLifecycleLocked(forScopedID: item.key) {
                    winners.append((item.key, winner.record))
                }
            }
            return (changed, winners)
        }
        for winner in winningLifecycles {
            threadList.recordLifecycle(winner.record, forScopedID: winner.scopedID)
        }
        return changedThreads
    }

    private func handleInboxFrame(
        _ root: [String: Any],
        environmentID: String,
        machineNameLookup: (String) -> String
    ) {
        let itemsArr = (root["items"] as? [[String: Any]]) ?? []
        let completedItems: [[String: Any]]? = lock.withLock {
            guard let part = root["part"] as? [String: Any] else {
                pendingInboxParts.removeValue(forKey: environmentID)
                return itemsArr
            }
            let snapshotID = (part["snapshotId"] as? String) ?? ""
            let index = (part["index"] as? Int) ?? -1
            let last = (part["last"] as? Bool) ?? false
            var accumulator: PendingInboxParts
            if index == 0 {
                accumulator = PendingInboxParts(snapshotID: snapshotID, nextIndex: 1, items: itemsArr)
            } else if var existing = pendingInboxParts[environmentID],
                      existing.snapshotID == snapshotID,
                      existing.nextIndex == index {
                existing.items.append(contentsOf: itemsArr)
                existing.nextIndex = index + 1
                accumulator = existing
            } else {
                pendingInboxParts.removeValue(forKey: environmentID)
                return nil
            }
            if last {
                pendingInboxParts.removeValue(forKey: environmentID)
                return accumulator.items
            }
            pendingInboxParts[environmentID] = accumulator
            return nil
        }

        guard let completedItems else { return }
        let envName = lock.withLock { hostLabelsByEnv[environmentID] } ?? machineNameLookup(environmentID)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000.0)
        var projected: [InboxDecisionItem] = []
        var metas: [InboxResolutionMeta] = []
        for obj in completedItems {
            let status = ((obj["status"] as? String) ?? "open").lowercased()
            guard status == "open" else { continue }
            if let (item, meta) = parseDecisionItem(obj, environmentID: environmentID, envName: envName, nowMs: nowMs) {
                projected.append(item)
                metas.append(meta)
            }
        }
        lock.withLock {
            inboxByEnv[environmentID] = projected
            inboxMetaByID = inboxMetaByID.filter { $0.value.environmentID != environmentID }
            for meta in metas {
                inboxMetaByID[meta.itemID] = meta
                if !meta.requestID.isEmpty {
                    inboxMetaByID[meta.requestID] = meta
                }
            }
        }
        GoatCoreLog.info("Inbox updated env=\(environmentID) openItems=\(projected.count)")
    }

    private func parseThreadCard(
        _ obj: [String: Any],
        environmentID: String,
        defaultEnvName: String,
        projects: [String: LiveProjectRecord]
    ) -> (key: String, entry: CardEntry, lifecycle: LiveThreadCardLifecycleRecord)? {
        guard let rawID = (obj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !rawID.isEmpty else {
            return nil
        }
        let remoteMachine = obj["machine"] as? [String: Any]
        let rawRemoteNodeID = (remoteMachine?["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let canonicalPairedEnv = rawRemoteNodeID.flatMap { catalog.transportEnvironmentID(forLocalNodeID: $0) }
        let envID = canonicalPairedEnv ?? rawRemoteNodeID ?? environmentID
        let isDirect = (envID == environmentID)
        let envName = (remoteMachine?["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty ?? defaultEnvName
        let title = (obj["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty ?? "Untitled thread"

        let projectID = (obj["projectId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let joinedProject = projectID.flatMap { projects[$0] }
        let workspaceObj = obj["workspace"] as? [String: Any]
        let checkoutObj = obj["checkout"] as? [String: Any]
        let engineObj = obj["engine"] as? [String: Any]
        let cardWorkspaceRoot = (checkoutObj?["mainRoot"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (workspaceObj?["root"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (obj["effectiveCwd"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (engineObj?["cwd"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let effectiveCwd = (workspaceObj?["worktreePath"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (obj["effectiveCwd"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? cardWorkspaceRoot
        let currentBranch = (workspaceObj?["branch"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let projectTitle = joinedProject?.title
        let projectWorkspaceRoot = joinedProject?.workspaceRoot ?? cardWorkspaceRoot

        let status = Self.resolveThreadListStatus(from: obj)
        let openAsks = (obj["openAsks"] as? Int) ?? 0
        let updatedRaw = (obj["lastActivityAt"] as? String)?.nilIfEmpty ?? (obj["updatedAt"] as? String)
        let parsedUpdatedMs = Self.parseRFC3339Ms(updatedRaw)
        let updatedAt = parsedUpdatedMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        // RN `shellProjection.ts:414-418` + `threadSort.ts:34-43` (`threadLastPromptAt`):
        // `max(createdAt ?? updatedAt, latestUserAuthoredMessageAt ?? latestUserMessageAt ?? lastActivityAt)`.
        let createdAtMs = Self.parseRFC3339Ms(obj["createdAt"] as? String)
            ?? Self.parseRFC3339Ms(obj["updatedAt"] as? String)
            ?? parsedUpdatedMs
        let promptedMs: Int64? = {
            if obj.keys.contains("latestUserAuthoredMessageAt") {
                return Self.parseRFC3339Ms(obj["latestUserAuthoredMessageAt"] as? String)
            }
            if obj.keys.contains("latestUserMessageAt") {
                return Self.parseRFC3339Ms(obj["latestUserMessageAt"] as? String)
            }
            return Self.parseRFC3339Ms(obj["lastActivityAt"] as? String)
        }()
        let lastPromptAtMs = max(createdAtMs ?? 0, promptedMs ?? 0)
        let lastPromptAt: Date? = lastPromptAtMs > 0
            ? Date(timeIntervalSince1970: Double(lastPromptAtMs) / 1000.0)
            : updatedAt
        let unreadFlag = (obj["unread"] as? Bool) ?? false
        let unreadCount = max(openAsks, unreadFlag ? 1 : 0)

        let kindStr = ((obj["kind"] as? String) ?? "").lowercased()
        // Matches `shellProjection.ts:393` & `card.rs:793`: only `kind == "bot"` marks a bot session.
        let botSession: Bool? = (kindStr == "bot") ? true : nil
        let botWorkKind = (obj["botWorkKind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let parentObj = obj["parent"] as? [String: Any]
        let forkedFromObj = obj["forkedFrom"] as? [String: Any]
        let launchedByObj = obj["launchedBy"] as? [String: Any]
        let launchedBy = (launchedByObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (launchedByObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let lineageParent = (parentObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (forkedFromObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (launchedByObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let lineageRelationship: String? = if let explicit = (parentObj?["relationship"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            ?? (parentObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
            explicit
        } else if parentObj != nil {
            "subagent"
        } else if forkedFromObj != nil {
            "fork"
        } else {
            (launchedByObj?["kind"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        }
        let sideChatOf = (obj["sideChatOf"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let resolvedProvider = threadList.resolveProviderDriver(
            environmentID: envID,
            transportEnvironmentID: environmentID,
            engineObj: engineObj,
            engineRefObj: obj["engineRef"] as? [String: Any]
        )

        let scopedID = HostScopedThreadID.format(environmentID: envID, threadID: rawID)
        let parsedLifecycle = LiveThreadListCatalogStore.parseLifecycleRecord(
            from: obj,
            transportEnvironmentID: environmentID,
            rawThreadID: rawID,
            status: status,
            branch: currentBranch,
            providerInstanceID: resolvedProvider.rawInstanceID,
            updatedAtMs: parsedUpdatedMs ?? 0
        )
        let lifecycleRecord: LiveThreadCardLifecycleRecord = if isDirect && parsedLifecycle.remoteMachineNodeID != nil {
            LiveThreadCardLifecycleRecord(
                transportEnvironmentID: environmentID,
                rawThreadID: parsedLifecycle.rawThreadID,
                appliedSeq: parsedLifecycle.appliedSeq,
                settled: parsedLifecycle.settled,
                snoozedUntil: parsedLifecycle.snoozedUntil,
                snoozedAtMs: parsedLifecycle.snoozedAtMs,
                wokeAt: parsedLifecycle.wokeAt,
                wokeAtMs: parsedLifecycle.wokeAtMs,
                unread: parsedLifecycle.unread,
                openAsks: parsedLifecycle.openAsks,
                isWorking: parsedLifecycle.isWorking,
                isWaiting: parsedLifecycle.isWaiting,
                needsInput: parsedLifecycle.needsInput,
                hasOpenApprovalOrOtherRequest: parsedLifecycle.hasOpenApprovalOrOtherRequest,
                hasChildAttention: parsedLifecycle.hasChildAttention,
                isQueuedOnHost: parsedLifecycle.isQueuedOnHost,
                needsYouAtMs: parsedLifecycle.needsYouAtMs,
                latestFailedAtMs: parsedLifecycle.latestFailedAtMs,
                latestUserMessageAtMs: parsedLifecycle.latestUserMessageAtMs,
                latestRunCompletedAtMs: parsedLifecycle.latestRunCompletedAtMs,
                updatedAtMs: parsedLifecycle.updatedAtMs,
                branch: parsedLifecycle.branch,
                remoteMachineNodeID: nil,
                remoteMachineName: nil,
                autoSettleDisabled: parsedLifecycle.autoSettleDisabled,
                providerInstanceID: parsedLifecycle.providerInstanceID
            )
        } else {
            parsedLifecycle
        }

        let foldMeta = LiveThreadCardFoldMetadata.parse(from: obj, catalog: catalog)
        let latestAnswerExcerpt = (obj["latestAnswerExcerpt"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let pinOrderKey = (obj["pinOrderKey"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let summary = ThreadSummary(
            id: scopedID,
            title: title,
            projectName: projectTitle ?? "",
            machineName: envName,
            previewText: latestAnswerExcerpt ?? "",
            runState: status.runState,
            unreadCount: unreadCount,
            isPinned: ((obj["pinnedAt"] as? String)?.nilIfEmpty != nil) || (pinOrderKey != nil),
            isArchived: ((obj["archivedAt"] as? String)?.nilIfEmpty != nil),
            isOwnedAgent: (kindStr != "worker"),
            machineID: envID,
            status: status,
            projectID: projectID ?? "",
            projectTitle: projectTitle,
            projectWorkspaceRoot: projectWorkspaceRoot,
            updatedAt: updatedAt,
            lastPromptAt: lastPromptAt,
            providerID: resolvedProvider.providerID,
            botSession: botSession,
            botWorkKind: botWorkKind,
            launchedBy: launchedBy,
            lineageParentThreadID: lineageParent,
            lineageRelationship: lineageRelationship,
            sideChatOfThreadID: sideChatOf,
            parentThreadID: foldMeta.parentThreadID,
            launchOrigin: foldMeta.launchOrigin,
            organizedParent: foldMeta.organizedParent,
            childCounts: foldMeta.childCounts
        )
        let activeRunStartedAt = Self.parseRFC3339Ms(obj["activeRunStartedAt"] as? String)
            .map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
        let meta = LiveThreadCardMetadata(
            projectID: projectID,
            workspaceRoot: effectiveCwd,
            currentBranch: currentBranch,
            sideChatOfThreadID: sideChatOf,
            latestAnswerExcerpt: latestAnswerExcerpt,
            activeRunStartedAt: activeRunStartedAt,
            engine: LiveThreadEngineConfig.parse(from: obj)
        )
        let appliedSeq = LiveGoatCoreClientProjections.uint64Value(obj["appliedSeq"]) ?? 0
        let activeRunID = (obj["activeRunId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        return (
            scopedID,
            CardEntry(
                summary: summary,
                updatedMs: parsedUpdatedMs ?? 0,
                appliedSeq: appliedSeq,
                activeRunID: activeRunID,
                metadata: meta,
                isDirect: isDirect,
                transportEnvironmentID: environmentID,
                pinOrderKey: pinOrderKey
            ),
            lifecycleRecord
        )
    }

    /// Rejects raw UUID project IDs (RN `projectFolderLabel` in `contracts-rs/src/folderPlacement.ts:55-77`).
    static func looksLikeUUID(_ value: String) -> Bool {
        UUID(uuidString: value) != nil
    }

    static func parseRFC3339Ms(_ raw: String?) -> Int64? {
        RFC3339FastParser.parseEpochMs(raw)
    }

    static func formatRFC3339UTC(_ date: Date) -> String {
        RFC3339FastParser.formatUTC(date)
    }

    private static func currentRFC3339UTC() -> String {
        RFC3339FastParser.formatUTC(Date())
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}
