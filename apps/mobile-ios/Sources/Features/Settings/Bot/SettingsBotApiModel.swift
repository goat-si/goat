import Foundation
import Observation

/// A bot whose external HTTP API the page can read.
struct SettingsBotApiBot: Identifiable, Equatable, Sendable {
    let id: String
    let name: String
}

/// The external HTTP API of one computer's bots, read only: the host lets a phone read a bot's key status and calls and
/// keeps every change on that computer (`phone_policy.rs` `bot_api_policy`; Web `settings/bot/BotApiCard.tsx`).
@Observable @MainActor
final class SettingsBotApiModel {
    private let loadBots: @MainActor () async throws -> [SettingsBotApiBot]
    private let loadStatus: @MainActor (String) async throws -> BotApiStatusRecord
    private let loadAttempts: @MainActor (String) async throws -> [BotApiAttemptRecord]
    private(set) var bots: [SettingsBotApiBot] = []
    private(set) var selectedID: String?
    /// The computer answered and has no bot: there is nothing to show.
    private(set) var hasNoBots = false
    private(set) var status: BotApiStatusRecord?
    private(set) var statusError: String?
    private(set) var loading = false
    private(set) var attempts: [BotApiAttemptRecord]?
    private(set) var attemptsError: String?
    private(set) var attemptsLoading = false
    /// Bumped on every read that replaces the shown bot, so a slow answer for another bot is dropped.
    private var revision = 0

    init(bots: @escaping @MainActor () async throws -> [SettingsBotApiBot],
         status: @escaping @MainActor (String) async throws -> BotApiStatusRecord,
         attempts: @escaping @MainActor (String) async throws -> [BotApiAttemptRecord]) {
        loadBots = bots; loadStatus = status; loadAttempts = attempts
    }

    func refresh() async {
        do {
            let listed = try await loadBots()
            guard !Task.isCancelled else { return }
            bots = listed; hasNoBots = listed.isEmpty
        } catch {
            guard !(error is CancellationError), !Task.isCancelled else { return }
            statusError = SettingsBotErrorFormatter.message(error, fallback: SettingsBotApiCopy.failed(Locale(identifier: "en")))
            return
        }
        guard let id = bots.first(where: { $0.id == selectedID })?.id ?? bots.first?.id else {
            clear(); selectedID = nil
            return
        }
        await show(id)
    }

    func select(_ id: String) async {
        guard id != selectedID, bots.contains(where: { $0.id == id }) else { return }
        await show(id)
    }

    func refreshAttempts() async {
        guard let id = selectedID, status?.enabled == true, !attemptsLoading else { return }
        let started = revision
        attemptsLoading = true; attemptsError = nil
        do {
            let read = try await loadAttempts(id)
            guard started == revision else { return }
            attempts = read
        } catch {
            guard started == revision else { return }
            if !(error is CancellationError) {
                attemptsError = SettingsBotErrorFormatter.message(error, fallback: SettingsBotApiCopy.failed(Locale(identifier: "en")))
            }
        }
        attemptsLoading = false
    }

    private func show(_ id: String) async {
        clear()
        selectedID = id; loading = true
        let started = revision
        do {
            let read = try await loadStatus(id)
            guard started == revision else { return }
            status = read
        } catch {
            guard started == revision else { return }
            if !(error is CancellationError) {
                statusError = SettingsBotErrorFormatter.message(error, fallback: SettingsBotApiCopy.failed(Locale(identifier: "en")))
            }
        }
        loading = false
    }

    private func clear() {
        revision += 1
        status = nil; statusError = nil; loading = false
        attempts = nil; attemptsError = nil; attemptsLoading = false
    }
}

/// The Web card's words (`settings.bot.api.*`).
enum SettingsBotApiCopy {
    private static func pick(_ locale: Locale, _ en: GoatL10nSourceText, _ ko: String) -> String { GoatL10n.sourceText(en, ko: ko, locale: locale) }

    static func title(_ l: Locale) -> String { pick(l, "External HTTP API", "외부 HTTP API") }
    static func description(_ l: Locale) -> String {
        pick(l, "Let an external program message this bot over HTTP. Off by default.",
             "외부 프로그램이 HTTP로 이 봇에 메시지를 보낼 수 있게 합니다. 기본적으로 꺼져 있습니다.")
    }
    static func readOnlyNote(_ l: Locale) -> String {
        pick(l, "Only the owner in the local GOAT app can change API keys or owner access.",
             "API 키와 소유자 권한은 해당 컴퓨터의 GOAT 앱에서 소유자만 변경할 수 있습니다.")
    }
    static func bot(_ l: Locale) -> String { pick(l, "Bot", "봇") }
    static func state(_ l: Locale) -> String { pick(l, "Status", "상태") }
    static func enabled(_ l: Locale) -> String { pick(l, "Enabled", "켜짐") }
    static func off(_ l: Locale) -> String { pick(l, "Off", "꺼짐") }
    static func offSummary(_ l: Locale) -> String {
        pick(l, "External programs cannot message this bot.", "외부 프로그램이 이 봇에 메시지를 보낼 수 없습니다.")
    }
    static func key(_ l: Locale) -> String { pick(l, "Key", "키") }
    static func generation(_ count: UInt64, _ l: Locale) -> String { pick(l, "Key generation \(count)", "키 세대 \(count)") }
    static func issued(_ time: String, _ l: Locale) -> String { pick(l, "Issued \(time)", "발급 \(time)") }
    static func ownerTitle(_ l: Locale) -> String { pick(l, "Act as owner", "소유자로 실행") }
    static func on(_ l: Locale) -> String { pick(l, "On", "켜짐") }
    static func ownerDetail(_ on: Bool, _ l: Locale) -> String {
        on ? pick(l, "API turns use this bot's tools as you. Approvals still need you in GOAT.",
                  "API 턴이 사용자로서 이 봇의 도구를 사용합니다. 승인은 계속 GOAT에서 직접 해야 합니다.")
            : pick(l, "API turns have no tools or memory, and actions need approval.",
                   "API 턴에는 도구와 메모리가 없으며 작업에는 승인이 필요합니다.")
    }
    static func calls(_ l: Locale) -> String { pick(l, "Recent calls", "최근 호출") }
    static func callsEmpty(_ l: Locale) -> String { pick(l, "No external API calls recorded yet.", "아직 기록된 외부 API 호출이 없습니다.") }
    static func loading(_ l: Locale) -> String { pick(l, "Loading…", "불러오는 중…") }
    static func refresh(_ l: Locale) -> String { pick(l, "Refresh", "새로고침") }
    static func asOwner(_ l: Locale) -> String { pick(l, "As owner", "소유자로") }
    static func merged(_ count: Int, _ l: Locale) -> String { pick(l, "\(count) calls merged", "호출 \(count)개 병합됨") }
    static func failed(_ l: Locale = GoatL10n.activeLocale) -> String {
        pick(l, "Couldn't load API settings. Try again.", "API 설정을 불러오지 못했습니다. 다시 시도하세요.")
    }

    static func code(_ code: String, _ l: Locale) -> String {
        switch code {
        case "ok": return "OK"
        case "working": return pick(l, "Working", "작업 중")
        case "needs_approval": return pick(l, "Needs approval", "승인 필요")
        case "unauthorized": return pick(l, "Unauthorized", "인증되지 않음")
        case "rate_limited": return pick(l, "Rate limited", "요청 제한")
        case "no_longer_owner": return pick(l, "Owner access ended", "소유자 권한 종료")
        case "key_revoked": return pick(l, "Key revoked", "키가 폐기됨")
        default: return code
        }
    }

    static func time(_ raw: String, _ l: Locale) -> String {
        guard let date = RFC3339FastParser.parseDate(raw) else { return raw }
        return date.formatted(Date.FormatStyle(date: .abbreviated, time: .shortened).locale(l))
    }
}
