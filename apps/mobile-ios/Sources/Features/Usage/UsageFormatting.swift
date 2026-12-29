import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// RN UsageRouteSections.tsx:443-453.
func usageProcessedTokensDetail(tokens: Int, sessions: Int, activeCount: Int, isSnapshot: Bool,
                                periodOnly: Bool, isPast24Hours: Bool) -> String? {
    if periodOnly { return nil }
    if isSnapshot {
        return sessions == 1 ? GoatL10n.sourceText("Across 1 thread") : GoatL10n.sourceText("Across \(UsageFormatting.formatCount(sessions)) threads")
    }
    let average = activeCount == 0 ? 0 : Double(tokens) / Double(activeCount)
    let tokens = UsageFormatting.formatTokens(average)
    return isPast24Hours ? GoatL10n.sourceText("\(tokens) per active hour") : GoatL10n.sourceText("\(tokens) per active day")
}

/// Copy and number shapes from `packages/shared/src/usageFormat.ts` and the limits rows.
public enum UsageFormatting {
    static func resetCreditError(_ message: String, locale: Locale) -> String {
        switch message {
        case "Using a reset credit needs a newer version of GOAT on your desktop.":
            return GoatL10n.sourceText("Using a reset credit needs a newer version of GOAT on your desktop.", locale: locale)
        case "Could not use the reset credit.":
            return GoatL10n.sourceText("Could not use the reset credit.", locale: locale)
        case "Host did not confirm reset credit redemption.":
            return GoatL10n.sourceText("Host did not confirm reset credit redemption.", locale: locale)
        case "Provider account is required to redeem a reset credit.":
            return GoatL10n.sourceText("Provider account is required to redeem a reset credit.", locale: locale)
        case "A reset credit identifier is required for this account.":
            return GoatL10n.sourceText("A reset credit identifier is required for this account.", locale: locale)
        default: return GoatCoreErrorText.shown(message, locale: locale)
        }
    }

    public static func formatTokens(_ value: Int) -> String {
        formatTokens(Double(value))
    }

    /// `usageFormat.ts:71-84`.
    public static func formatTokens(_ value: Double) -> String {
        if abs(value.rounded()).isLess(than: 1_000) {
            return formatCount(value.rounded())
        }
        var scaled = value / 1_000
        var unit = 0
        let suffixes = ["K", "M", "B", "T"]
        while abs(Double(trimNumber(scaled)) ?? 0) >= 1_000 && unit < suffixes.count - 1 {
            scaled /= 1_000
            unit += 1
        }
        return trimNumber(scaled) + suffixes[unit]
    }

    /// `usageFormat.ts:61-63`, en-US dollars.
    public static func formatUsd(_ value: Double) -> String {
        guard value.isFinite else { return "$0.00" }
        let formatter = NumberFormatter()
        formatter.locale = Locale(identifier: "en_US")
        formatter.numberStyle = .currency
        formatter.currencyCode = "USD"
        formatter.minimumFractionDigits = 2
        formatter.maximumFractionDigits = 2
        return formatter.string(from: NSNumber(value: value)) ?? "$0.00"
    }

    /// `usageFormat.ts:91-98`.
    public static func formatPercent(_ share: Double, digits: Int = 1) -> String {
        let percent = share * 100
        let smallest = pow(10, Double(-digits))
        if percent > 0 && percent < smallest {
            return "<" + fixed(smallest, digits: digits) + "%"
        }
        let largest = 100 - smallest
        if percent < 100 && percent > largest {
            return ">" + fixed(largest, digits: digits) + "%"
        }
        return fixed(percent, digits: digits) + "%"
    }

    /// `usageFormat.ts:65-67`.
    public static func formatCount(_ value: Double) -> String {
        let rounded = Int(saturating: value.rounded())
        let formatter = NumberFormatter()
        formatter.locale = Locale(identifier: "en_US")
        formatter.numberStyle = .decimal
        return formatter.string(from: NSNumber(value: rounded)) ?? String(rounded)
    }

    public static func formatCount(_ value: Int) -> String {
        formatCount(Double(value))
    }

    /// `usageFormat.ts:108-124`, localized via `GoatDateFormatters` (`P0-14`).
    public static func formatDayShort(_ day: String, locale: Locale? = nil) -> String {
        GoatDateFormatters.shortMonthDay(isoDay: day, locale: locale, timeZone: .gmt)
    }

    public static func formatDayLong(_ day: String, locale: Locale? = nil) -> String {
        GoatDateFormatters.longWeekdayDate(isoDay: day, locale: locale, timeZone: .gmt)
    }

    /// The day and the time. While the app and the phone use one language, the phone's region and 24-hour setting apply.
    static func dateTime(_ date: Date, locale: Locale) -> String {
        let phone = Locale.autoupdatingCurrent
        let isSameLanguage = phone.language.languageCode == locale.language.languageCode
        return date.formatted(Date.FormatStyle(date: .abbreviated, time: .shortened, locale: isSameLanguage ? phone : locale))
    }

    /// `usageDuration.ts:5-12`.
    public static func formatDuration(_ ms: Double, locale: Locale? = nil) -> String {
        let remaining = max(0, ms)
        let day: Double = 86_400_000
        let hour: Double = 3_600_000
        let minute: Double = 60_000
        let days = Int(saturating: (remaining / day).rounded(.down))
        let hours = Int(saturating: (remaining.truncatingRemainder(dividingBy: day) / hour).rounded(.down))
        let minutes = Int(saturating: (remaining.truncatingRemainder(dividingBy: hour) / minute).rounded(.down))
        if days > 0 { return GoatL10n.sourceText("\(days)d \(hours)h", locale: locale) }
        if hours > 0 { return GoatL10n.sourceText("\(hours)h \(minutes)m", locale: locale) }
        return GoatL10n.sourceText("\(minutes)m", locale: locale)
    }

    /// `usageLimits.ts:629-631`.
    public static func percentLeft(usedPercent: Double) -> Int {
        let clamped = min(100, max(0, usedPercent))
        return Int(saturating: (100 - clamped).rounded())
    }

    /// `UsageQuotaRow.tsx:39`.
    public static func percentLeftLabel(_ percent: Int) -> String {
        GoatL10n.sourceText("\("\(percent)%") left")
    }

    /// `UsageQuotaRow.tsx:32-35`, delegating countdown formatting to Rust `usageCalculateResetCountdown` when available.
    public static func quotaResetSuffix(delayMs: Double) -> String? {
        guard delayMs.isFinite else { return nil }
        #if canImport(GoatClientCore)
        let delta = Int64(max(0, delayMs.rounded()))
        // The shared core writes English units.
        if GoatSupportedLocale.resolve(from: GoatL10n.activeLocale) == .en, let cd = UsageRustBridge.resetCountdown(resetsAtEpochMs: delta, nowEpochMs: 0) {
            return cd.quotaResetSuffix
        }
        #endif
        if delayMs <= 0 { return "↻ " + formatDuration(0) }
        if delayMs < 60_000 { return "↻ " + GoatL10n.sourceText("<1m") }
        return "↻ \(formatDuration(delayMs))"
    }

    /// Compact relative timestamp formatted via Rust `wire_format_relative_time_json` (`MIG-20`).
    public static func compactRelativeTime(iso: String, nowMs: Int64) -> String? {
        #if canImport(GoatClientCore)
        let raw = GoatClientCore.wireFormatRelativeTimeJson(iso: iso, nowMs: nowMs)
        guard let data = raw.data(using: .utf8),
              let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              (root["ok"] as? Bool) == true,
              let inner = root["data"] as? [String: Any] else { return nil }
        return inner["compactLabel"] as? String
        #else
        guard let date = RFC3339FastParser.parseDate(iso) else { return nil }
        let deltaSec = Int64(saturating: max(0, Double(nowMs) / 1000 - date.timeIntervalSince1970))
        if deltaSec < 60 { return "now" }
        if deltaSec < 3600 { return "\(deltaSec / 60)m" }
        if deltaSec < 86_400 { return "\(deltaSec / 3600)h" }
        return "\(deltaSec / 86_400)d"
        #endif
    }

    /// `UsageLimitsSection.tsx:221-234`.
    public static func resetCreditOutcome(_ outcome: UsageResetCreditOutcome, locale: Locale? = nil) -> String {
        switch outcome {
        case .reset:
            return GoatL10n.sourceText("Reset applied. Your windows have cleared.", ko: "초기화 크레딧을 사용했습니다. 한도가 초기화되었습니다.", locale: locale)
        case .nothingToReset:
            return GoatL10n.sourceText("Nothing to reset right now.", ko: "지금 초기화할 한도가 없습니다.", locale: locale)
        case .noCredit:
            return GoatL10n.sourceText("No reset credit left.", ko: "남은 초기화 크레딧이 없습니다.", locale: locale)
        case .alreadyRedeemed:
            return GoatL10n.sourceText("That credit was already redeemed.", ko: "이미 사용한 초기화 크레딧입니다.", locale: locale)
        }
    }

    public static func resetCreditFeedback(_ result: UsageResetCreditResult, locale: Locale? = nil) -> String {
        let base = resetCreditOutcome(result.outcome, locale: locale)
        guard let warning = result.warning?.trimmingCharacters(in: .whitespacesAndNewlines), !warning.isEmpty else {
            return base
        }
        return "\(base) \(warning)"
    }

    /// `UsageQuotaRow.tsx:10-12`.
    public static func maskedAccount(_ email: String) -> String {
        guard let match = email.wholeMatch(of: /([^@\s])[^@\s]*@([^@\s]+)/) else {
            return "••••••@••••••"
        }
        return "\(match.1)•••@\(match.2)"
    }

    /// `UsageLimitsPooled.tsx:114`.
    public static func freesIn(releaseAt: Date?) -> String {
        guard let releaseAt else { return GoatL10n.sourceText("Release time unknown") }
        return freesIn(durationMs: releaseAt.timeIntervalSinceNow * 1000)
    }

    public static func freesIn(durationMs: Double) -> String {
        GoatL10n.sourceText("Frees in \(formatDuration(durationMs))")
    }

    private static func fixed(_ value: Double, digits: Int) -> String {
        String(format: "%." + String(digits) + "f", value)
    }

    /// RN `UsageLedgerScope.tsx:173` / Android `UsageTokensPane.kt:521`: notice for fleet machines
    /// omitted by the host's `omittedMachines` cap (`crates/goat2-contracts/src/usage.rs:871`).
    public static func omittedMachinesNotice(count: Int, locale: Locale? = nil) -> String {
        let formatted = formatCount(max(0, count))
        return GoatL10n.sourceText("Machines not asked: \(formatted)", locale: locale)
    }

    /// Compact summary title collapsing peers that have no subscription limit readings
    /// instead of stacking N noisy empty "No reading" cards on large fleets.
    public static func emptyLimitPeersSummary(peers: [UsagePeer], locale: Locale? = nil) -> String {
        let count = peers.count
        let formatted = formatCount(count)
        return count == 1
            ? GoatL10n.sourceText("1 machine without limit readings", locale: locale)
            : GoatL10n.sourceText("\(formatted) machines without limit readings", locale: locale)
    }

    /// Localized "No reading" label for empty online peer limit rows.
    public static func noReadingLabel(locale: Locale? = nil) -> String {
        GoatL10n.sourceText("No reading", locale: locale)
    }

    /// Compact online/offline breakdown for collapsed empty limit peers.
    public static func emptyLimitPeersDetail(peers: [UsagePeer], locale: Locale? = nil) -> String {
        let online = peers.filter(\.online).count
        let offline = peers.count - online
        if online > 0 && offline > 0 {
            return GoatL10n.sourceText("\(formatCount(online)) online · \(formatCount(offline)) offline", locale: locale)
        }
        if online > 0 {
            return noReadingLabel(locale: locale)
        }
        return GoatL10n.sourceText("Offline", ko: "오프라인", locale: locale)
    }

    /// `usageFormat.ts:86-89`.
    static func trimNumber(_ value: Double) -> String {
        let magnitude = abs(value)
        let digits = magnitude >= 100 ? 0 : magnitude >= 10 ? 1 : 2
        let formatted = String(format: "%." + String(digits) + "f", value)
        guard let dot = formatted.firstIndex(of: ".") else { return formatted }
        let fraction = formatted[formatted.index(after: dot)...]
        if fraction.allSatisfy({ $0 == "0" }) {
            return String(formatted[..<dot])
        }
        return formatted
    }
}

public enum UsageResetCreditOutcome: String, Sendable, Equatable {
    case reset
    case nothingToReset
    case noCredit
    case alreadyRedeemed
}

/// `packages/shared/src/resetCreditChoices.ts:45-62` for a single banked credit.
public struct UsageResetCreditChoice: Sendable, Equatable {
    public var summary: String
    public var actionLabel: String
    public var confirmTitle: String
    public var confirmDescription: String
    public var availableCount: Int

    public static func banked(count: Int, expiresIn: String?, locale: Locale? = nil) -> UsageResetCreditChoice {
        func text(_ english: GoatL10nSourceText) -> String { GoatL10n.sourceText(english, locale: locale) }
        let summary: String
        if count == 0 {
            summary = text("No reset credits banked")
        } else if let expiresIn {
            summary = count == 1
                ? text("1 reset credit banked · next expires in \(expiresIn)")
                : text("\(count) reset credits banked · next expires in \(expiresIn)")
        } else {
            summary = count == 1 ? text("1 reset credit banked") : text("\(count) reset credits banked")
        }
        return UsageResetCreditChoice(
            summary: summary,
            actionLabel: text("Use reset"),
            confirmTitle: text("Use a reset credit?"),
            confirmDescription: text("This redeems one credit on your account and clears the current rate-limit windows. It cannot be undone."),
            availableCount: count
        )
    }
}
extension UsageFormatting {
    /// RN `UsageLimitsPooled.tsx:208-214`.
    static func unreadableLimits(_ reason: String, locale: Locale) -> String {
        GoatL10n.sourceText("GOAT can't read these limits. \(reason)", locale: locale)
    }
}
