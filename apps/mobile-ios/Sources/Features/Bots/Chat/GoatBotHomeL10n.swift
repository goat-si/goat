import Foundation

/// Locale-aware EN/KO copy and clean error formatting for GOAT Bot Home, Routines, Channels,
/// and the Active Work pill, while keeping `Resources/Localizable.xcstrings` <-> `GoatL10nKey` <-> Android
/// `strings.xml` in strict 1:1 parity.
public enum GoatBotHomeL10n {
    public static func isKorean(_ locale: Locale) -> Bool {
        GoatSupportedLocale.resolve(from: locale) == .ko
    }

    // MARK: - Section Headers & Overview

    public static func workTitle(locale: Locale) -> String { isKorean(locale) ? "작업" : "Work" }
    public static func routinesTitle(locale: Locale) -> String { isKorean(locale) ? "루틴" : "Routines" }
    public static func computersTitle(locale: Locale) -> String { isKorean(locale) ? "컴퓨터" : "Computers" }
    public static func channelsTitle(locale: Locale) -> String { isKorean(locale) ? "채널" : "Channels" }
    public static func botSettingsAction(locale: Locale) -> String { isKorean(locale) ? "봇 설정" : "Bot settings" }
    public static func memoryAction(locale: Locale) -> String { GoatL10n.string(.memoryTitle, locale: locale) }
    public static func manageAction(locale: Locale) -> String { isKorean(locale) ? "관리" : "Manage" }
    public static func connectAction(locale: Locale) -> String { GoatL10n.string(.actionConnect, locale: locale) }
    public static func pairComputerAction(locale: Locale) -> String { isKorean(locale) ? "기기 연결" : "Pair" }
    public static func onlineBadge(locale: Locale) -> String { GoatL10n.string(.commonOnline, locale: locale) }
    public static func offlineBadge(locale: Locale) -> String { GoatL10n.string(.commonOffline, locale: locale) }

    public static func needsYouTitle(count: Int, locale: Locale) -> String {
        if isKorean(locale) {
            return count > 0 ? "확인이 필요해요 · \(count)" : "확인이 필요해요"
        }
        return count > 0 ? "Needs you · \(count)" : "Needs you"
    }

    public static func needsYouOffline(computer: String, locale: Locale) -> String {
        let host = computer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? (isKorean(locale) ? "컴퓨터" : "computer")
            : computer
        return isKorean(locale)
            ? "확인이 필요해요 · \(host) 오프라인"
            : "Needs you · unavailable while \(host) is offline"
    }

    public static func workEmpty(botName: String, locale: Locale) -> String {
        isKorean(locale) ? "\(botName)의 최근 작업이 없습니다." : "No recent work for \(botName)."
    }

    public static func computersOnlineSummary(online: Int, total: Int, locale: Locale) -> String {
        if isKorean(locale) {
            return total == 0 ? "연결된 기기가 없습니다" : "연결된 기기 \(total)대 중 \(online)대 온라인"
        }
        return total == 0 ? "No computers paired" : "\(online) of \(total) computers online"
    }

    // MARK: - Routines & Check-In

    public static func newRoutine(locale: Locale) -> String { isKorean(locale) ? "새 루틴" : "New routine" }
    public static func noRoutinesTitle(locale: Locale) -> String { isKorean(locale) ? "등록된 루틴이 없습니다" : "No routines yet" }
    public static func loadingRoutines(locale: Locale) -> String { isKorean(locale) ? "루틴 불러오는 중…" : "Loading routines…" }
    public static func routinesLoadFailed(locale: Locale) -> String { isKorean(locale) ? "루틴을 불러오지 못했습니다. 다시 시도" : "Couldn't load routines. Try again" }
    public static func showMore(locale: Locale) -> String { isKorean(locale) ? "더 보기" : "Show more" }
    public static func showMore(count: Int, locale: Locale) -> String { "\(showMore(locale: locale)) (\(count))" }
    public static func showLess(locale: Locale) -> String { isKorean(locale) ? "접기" : "Show less" }
    public static func showWork(locale: Locale) -> String { isKorean(locale) ? "작업 보기" : "Show work" }
    public static func hideWork(locale: Locale) -> String { isKorean(locale) ? "작업 숨기기" : "Hide work" }
    public static func snoozedTitle(count: Int, locale: Locale) -> String {
        isKorean(locale) ? "다시 알림 (\(count))" : "Snoozed (\(count))"
    }
    public static func activityTitle(locale: Locale) -> String { isKorean(locale) ? "활동" : "Activity" }
    public static func noOtherWork(locale: Locale) -> String { isKorean(locale) ? "추가 작업이 없습니다." : "No other work." }
    public static func hiddenBotsTitle(count: Int, locale: Locale) -> String {
        isKorean(locale) ? "숨긴 봇 (\(count))" : "Hidden bots (\(count))"
    }
    public static func hideBotAction(locale: Locale) -> String { isKorean(locale) ? "봇 숨기기" : "Hide bot" }
    public static func unhideBotAction(locale: Locale) -> String { isKorean(locale) ? "봇 표시" : "Show bot" }
    public static func hiddenBadge(locale: Locale) -> String { isKorean(locale) ? "숨김" : "hidden" }
    public static func runNow(locale: Locale) -> String { isKorean(locale) ? "지금 실행" : "Run now" }
    public static func edit(locale: Locale) -> String { GoatL10n.string(.actionEdit, locale: locale) }
    public static func delete(locale: Locale) -> String { GoatL10n.string(.actionDelete, locale: locale) }
    public static func cancel(locale: Locale) -> String { GoatL10n.string(.actionCancel, locale: locale) }
    public static func save(locale: Locale) -> String { GoatL10n.string(.actionSave, locale: locale) }
    public static func recentRunsLabel(locale: Locale) -> String { isKorean(locale) ? "최근 실행" : "Recent runs" }
    public static func couldNotReadRuns(locale: Locale) -> String { isKorean(locale) ? "최근 실행 기록을 불러오지 못했습니다" : "Couldn't read runs" }
    public static func checkInTitle(locale: Locale) -> String { isKorean(locale) ? "정기 체크인" : "Check in on me" }
    public static func checkInSubtitle(locale: Locale) -> String {
        isKorean(locale)
            ? "열린 작업을 살펴보고 확인이 필요할 때만 알려드려요"
            : "Checks your open work and messages you only when needed"
    }
    public static func checkInTimeLabel(locale: Locale) -> String { isKorean(locale) ? "시간" : "Time" }

    public static func checkInHelp(botName: String, existing: Bool, locale: Locale) -> String {
        if isKorean(locale) {
            return existing
                ? "\(botName)이(가) 이미 정기 체크인을 실행 중입니다. 저장하면 시간이 변경됩니다."
                : "\(botName)이(가) 열린 작업을 살펴보고 확인이 필요할 때만 짧게 알려드려요."
        }
        return GoatBotRoutineCrudCopy.checkInHelp(botName: botName, existing: existing)
    }

    public static func weekdayLabel(_ day: Int, locale: Locale) -> String {
        let ko = ["일", "월", "화", "수", "목", "금", "토"]
        let en = GoatBotCheckIn.weekdayLabels
        let table = isKorean(locale) ? ko : en
        return table.indices.contains(day) ? table[day] : ""
    }

    public static func routinesEmptyNext(botName: String, canDraft: Bool, locale: Locale) -> String {
        if isKorean(locale) {
            return canDraft
                ? "채팅에서 \(botName)에게 루틴 설정을 요청하거나 새 루틴을 눌러 시작하세요."
                : "채팅에서 \(botName)에게 루틴 설정을 요청해 보세요."
        }
        return GoatBotRoutineCopy.emptyNext(botName: botName, canDraft: canDraft)
    }

    public static func routinesOffline(botName: String, locale: Locale) -> String {
        isKorean(locale)
            ? "\(botName)이(가) 오프라인이라 루틴을 확인할 수 없습니다."
            : GoatBotRoutineCopy.offline(botName: botName)
    }

    public static func routinesFootnote(writeRequired: Bool, locale: Locale) -> String {
        if writeRequired {
            return isKorean(locale)
                ? "이 기기에서 루틴을 변경하려면 설정 쓰기 권한이 필요합니다."
                : GoatBotRoutineCrudCopy.settingsWriteRequired
        }
        return isKorean(locale)
            ? "루틴 편집 및 삭제는 데스크톱에서 할 수 있습니다."
            : GoatBotRoutineCopy.footnote
    }

    // MARK: - Channels Status

    public static func channelsStatus(_ state: GoatBotChannelsState, locale: Locale) -> String {
        guard isKorean(locale) else { return goatBotChannelsStatusText(state) }
        switch state {
        case .checking: return "확인 중…"
        case .noComputer: return "연결된 컴퓨터 없음"
        case .offline: return "컴퓨터 오프라인"
        case .legacySlack: return "데스크톱 앱에서 설정"
        case .unreadable: return "채널 설정을 불러오지 못했습니다"
        case .ready(let connections):
            if connections.isEmpty { return "Slack, Discord 또는 Telegram 연결" }
            let active = connections.filter(\.isConnected).count
            return active == 0 ? "\(connections.count)개 채널 설정됨" : "\(active)개 연결됨"
        }
    }

    public static func legacySlackStatus(_ status: GoatBotLegacySlackStatus, locale: Locale) -> String {
        guard isKorean(locale) else { return status.label }
        switch status {
        case .checking: return "확인 중…"
        case .noComputer: return "연결된 컴퓨터 없음"
        case .offline: return "컴퓨터 오프라인"
        case .unsupported: return "이 컴퓨터에서 지원되지 않음"
        case .desktopOnly: return "데스크톱 앱에서 설정"
        case .unreadable: return "Slack 설정을 불러오지 못했습니다"
        case .notSetUp: return "미설정"
        case .connected: return "연결됨"
        case .connecting: return "연결 중"
        case .reconnecting: return "다시 연결 중"
        case .failing: return "오류"
        case .off: return "꺼짐"
        }
    }

    // MARK: - Active Work Pill

    public static func activeWorkPillLabel(items: [GoatBotActiveWorkItem], locale: Locale) -> String {
        let ko = isKorean(locale)
        guard let first = items.first else { return "" }
        let trimmed = first.title.trimmingCharacters(in: .whitespacesAndNewlines)
        if items.count > 1 {
            let title = trimmed.isEmpty ? (ko ? "작업" : "Task") : trimmed
            return ko
                ? "\(items.count)개 작업 중 · \(title) +\(items.count - 1)"
                : "\(items.count) tasks running · \(title) +\(items.count - 1)"
        }
        if trimmed.isEmpty {
            return ko ? "봇 작업 중" : "Working in background"
        }
        return ko ? "작업 중 · \(trimmed)" : "1 task running · \(trimmed)"
    }

    public static func activeWorkAccessibilityLabel(items: [GoatBotActiveWorkItem], locale: Locale) -> String {
        let ko = isKorean(locale)
        if items.count > 1 {
            return ko ? "실행 중인 작업 \(items.count)개 보기" : "\(items.count) tasks running. Show them"
        }
        let title = items.first?.title.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if title.isEmpty {
            return ko ? "실행 중인 봇 작업 열기" : "Open running task"
        }
        return ko ? "실행 중인 작업 열기: \(title)" : "Open running task \(title)"
    }
}

/// Formats internal host routine errors into honest, concise, user-facing EN/KO copy.
public enum GoatBotRoutineErrorFormatter {
    public static func isUnconfirmedError(_ raw: String?) -> Bool {
        guard let raw else { return false }
        let lower = raw.lowercased()
        return lower.contains("could not confirm") || lower.contains("stays due") || lower.contains("unconfirmed")
    }

    public static func localizedSummary(_ raw: String?, locale: Locale) -> String {
        guard let raw else { return "" }
        let firstLine = raw.split(separator: "\n").first.map { $0.trimmingCharacters(in: .whitespacesAndNewlines) } ?? ""
        guard !firstLine.isEmpty else { return "" }
        let ko = GoatBotHomeL10n.isKorean(locale)
        let lower = firstLine.lowercased()

        let hasAttachmentIssue = lower.contains("nonportable or excessive attachment")
            || lower.contains("excessive attachment")
            || lower.contains("nonportable attachment")
        let hasUnconfirmed = isUnconfirmedError(firstLine)

        if hasUnconfirmed && hasAttachmentIssue {
            return ko
                ? "허브에서 실행을 확인하지 못했습니다 · 첨부 파일 용량 초과 또는 미지원"
                : "Hub couldn't confirm run · Attachment too large or unsupported"
        }
        if hasAttachmentIssue {
            return ko
                ? "첨부 파일 용량 초과 또는 지원되지 않는 형식입니다"
                : "Attachment too large or unsupported"
        }
        if hasUnconfirmed {
            // Preserve any specific reason after `stays due:` while stripping internal prefix.
            if let colonRange = firstLine.range(of: "stays due:", options: .caseInsensitive) {
                let reason = String(firstLine[colonRange.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
                if !reason.isEmpty {
                    return ko ? "허브에서 실행을 확인하지 못했습니다 · \(reason)" : "Hub couldn't confirm run · \(reason)"
                }
            }
            return ko ? "허브에서 실행을 확인하지 못해 다시 실행 예정입니다" : "Hub couldn't confirm this run; it will retry"
        }
        return firstLine
    }
}
