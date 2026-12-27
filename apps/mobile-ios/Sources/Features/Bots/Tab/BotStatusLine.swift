import Foundation

/// What a bot's face and row say (RN botStatusLine, BotsTabScreen.rosterStatus.ts:94-127), made here from the host's
/// values: the machine named from the workspace by id, the owned-ask count, the working time at the current minute and
/// the latest answer as one plain line.
public struct BotStatusLine: Sendable, Equatable {
    public let needsYou: Bool
    public let working: Bool
    public let subtitle: String

    public init(needsYou: Bool, working: Bool, subtitle: String) {
        self.needsYou = needsYou
        self.working = working
        self.subtitle = subtitle
    }

    public static func resolve(
        _ bot: BotRosterItem,
        isMain: Bool,
        now: Date,
        machines: [MachineSummary],
        locale: Locale = GoatL10n.activeLocale,
        includeMachineName: Bool = false
    ) -> BotStatusLine {
        let machineName = machineLabel(bot.machineID, machines: machines, locale: locale)
        return resolve(
            bot, isMain: isMain, now: now, resolvedMachineName: machineName, locale: locale, includeMachineName: includeMachineName
        )
    }

    /// O(1) machine-name lookup overload for multi-machine rosters (avoids O(B × M) scans across 19+ machines).
    public static func resolve(
        _ bot: BotRosterItem,
        isMain: Bool,
        now: Date,
        machineNamesByID: [String: String],
        locale: Locale = GoatL10n.activeLocale,
        includeMachineName: Bool = false
    ) -> BotStatusLine {
        let raw = machineNamesByID[bot.machineID]
        let machineName = raw.flatMap { $0.isEmpty ? nil : $0 } ?? BotL10n.pairedMachine(locale)
        return resolve(
            bot, isMain: isMain, now: now, resolvedMachineName: machineName, locale: locale, includeMachineName: includeMachineName
        )
    }

    private static func resolve(
        _ bot: BotRosterItem,
        isMain: Bool,
        now: Date,
        resolvedMachineName: String,
        locale: Locale,
        includeMachineName: Bool
    ) -> BotStatusLine {
        let waiting = bot.needsYou || bot.activityState == .needsAttention
        let needsYou = waiting || bot.ownedAskCount > 0
        let working = !needsYou && bot.activityState == .working
        let subtitle: String
        if waiting {
            subtitle = "\(GoatL10n.string(.inboxNeedsYou, locale: locale)) · \(resolvedMachineName)"
        } else if bot.ownedAskCount > 0 {
            subtitle = BotL10n.itemsNeedYou(bot.ownedAskCount, locale)
        } else if working {
            subtitle = workingSubtitle(startedAt: bot.workingStartedAt, now: now, computer: resolvedMachineName, locale: locale)
        } else if let excerpt = Self.sanitizedRosterExcerpt(bot.latestAnswerExcerpt) {
            subtitle = excerpt
        } else if isMain {
            subtitle = BotL10n.mainAssistant(locale)
        } else {
            let purpose = bot.roleSummary.trimmingCharacters(in: .whitespacesAndNewlines)
            subtitle = purpose.isEmpty ? BotL10n.memberBot(locale) : purpose
        }
        guard includeMachineName else { return BotStatusLine(needsYou: needsYou, working: working, subtitle: subtitle) }
        let machineSuffix = " · \(resolvedMachineName)"
        let namedSubtitle = subtitle.hasSuffix(machineSuffix) ? subtitle : subtitle + machineSuffix
        return BotStatusLine(needsYou: needsYou, working: working, subtitle: namedSubtitle)
    }

    /// Suppresses internal turn placeholders (`NO_REPLY`, `[SILENT]`, `NOTHING_TO_DO`, fenced or
    /// wrapped variants matching RN `mobileInternalTurnNotice.ts`) so they never render as bot roster copy.
    public static func sanitizedRosterExcerpt(_ raw: String?) -> String? {
        guard let raw else { return nil }
        // A computer with an older GOAT can still send an engine's own lines.
        let trimmed = GoatBotPageProjection.sanitizeBotReplyText(raw)
        guard !trimmed.isEmpty else { return nil }
        if isSuppressedNoReplyExcerpt(trimmed) { return nil }
        let plain = goatBotPlainLine(trimmed)
        guard !plain.isEmpty, !isSuppressedNoReplyExcerpt(plain) else { return nil }
        return plain
    }

    private static func isSuppressedNoReplyExcerpt(_ text: String) -> Bool {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return true }
        if MobileWireFeedBridge.isNoReplySuppressed(trimmed, bot: true) { return true }
        let untrimmedUpper = trimmed.uppercased()
        if untrimmedUpper == "[SILENT]" || untrimmedUpper.hasPrefix("[SILENT]") {
            return true
        }
        let stripped = trimmed
            .trimmingCharacters(in: CharacterSet(charactersIn: "`\"'()*[]<>_.-—–!…。 \t\r\n"))
        guard !stripped.isEmpty else { return true }
        if stripped.uppercased() != "NO_REPORT", MobileWireFeedBridge.isNoReplySuppressed(stripped, bot: true) { return true }
        let upper = stripped.uppercased()
        return upper == "NO_REPLY" || upper == "NOTHING_TO_DO" || upper == "SILENT"
    }

    /// RN machineLabelFor (BotsTabScreen.tsx:468-474): the machine's name, else "Paired machine".
    static func machineLabel(_ machineID: String, machines: [MachineSummary], locale: Locale = GoatL10n.activeLocale) -> String {
        guard let name = machines.first(where: { $0.id == machineID })?.name, !name.isEmpty else { return BotL10n.pairedMachine(locale) }
        return name
    }

    /// RN formatWorkingSubtitle (BotsTabScreen.rosterStatus.ts:67-82): whole minutes since the run started.
    static func workingSubtitle(startedAt: Date?, now: Date, computer: String, locale: Locale = GoatL10n.activeLocale) -> String {
        let elapsed = startedAt.map { Int((now.timeIntervalSince($0) / 60).rounded(.down)) } ?? 0
        if elapsed < 1 { return "\(BotL10n.working(locale)) · \(computer)" }
        return "\(BotL10n.workingFor(minutes: elapsed, locale)) · \(computer)"
    }
}

/// Bounded thread-safe cache for `goatBotPlainLine(_:)` so roster scrolling never re-runs 6 regexes per bot row.
public enum BotStatusLinePlainLineCache {
    private static let lock = NSLock()
    private static let capacity = 256
    nonisolated(unsafe) private static var storage: [String: (value: String, stamp: UInt64)] = [:]
    nonisolated(unsafe) private static var clock: UInt64 = 0

    static func lookup(_ key: String) -> String? {
        lock.withLock {
            guard let entry = storage[key] else { return nil }
            clock &+= 1
            storage[key] = (value: entry.value, stamp: clock)
            return entry.value
        }
    }

    static func store(_ key: String, value: String) {
        lock.withLock {
            clock &+= 1
            storage[key] = (value: value, stamp: clock)
            if storage.count > capacity, let evicted = storage.min(by: { $0.value.stamp < $1.value.stamp })?.key {
                storage.removeValue(forKey: evicted)
            }
        }
    }

    public static func clear() {
        lock.withLock {
            storage.removeAll()
            clock = 0
        }
    }

    internal static var count: Int {
        lock.withLock { storage.count }
    }
}

/// RN goatBotPlainLine (features/goat-bot/goatBotPlainLine.ts:5-14): one plain line, the markdown marks gone.
public func goatBotPlainLine(_ markdown: String) -> String {
    guard !markdown.isEmpty else { return "" }
    if let cached = BotStatusLinePlainLineCache.lookup(markdown) {
        return cached
    }
    var text = InlineMarkScanner.strip(markdown)
    for step in goatBotPlainLineSteps {
        text = step.regex.stringByReplacingMatches(
            in: text, range: NSRange(text.startIndex..., in: text), withTemplate: step.template
        )
    }
    let result = text.trimmingCharacters(in: .whitespaces)
    BotStatusLinePlainLineCache.store(markdown, value: result)
    return result
}

/// RN's replacements, in order, plus Markdown table separator / horizontal rule cleanup
/// (Build 19 21-host soak QA seq 920: never leak "| --- | --- |" or "--- ---" into bot roster subtitles).
/// The patterns are constants, so compiling them cannot fail at run time.
private let goatBotPlainLineSteps: [(regex: NSRegularExpression, template: String)] = [
    (#"```[^\n]*\n?"#, " ", []),
    (#"^\s*\|?\s*:?-{3,}:?\s*(?:\|\s*:?-{3,}:?\s*)+\|?\s*$"#, " ", [.anchorsMatchLines]),
    (#"^\s*(?:[-*_]\s*){3,}$"#, " ", [.anchorsMatchLines]),
    (#"\|(?:\s*:?-{3,}:?\s*\|)+"#, " ", []),
    (#"!?\[([^\]]*)\]\([^)]*\)"#, "$1", []),
    (#"^\s{0,3}(#{1,6}\s+|>\s?|[-*+]\s+|\d+[.)]\s+)"#, "", [.anchorsMatchLines]),
    (#"\*\*|__|~~|[*`]"#, "", []),
    (#"\|"#, " ", []),
    (#"(?<!\S):?-{3,}:?(?:\s+:?-{3,}:?)+(?!\S)"#, " ", []),
    (#"(?<!\S):-{3,}:?(?!\S)|(?<!\S):?-{3,}:(?!\S)"#, " ", []),
    (#"\s+"#, " ", []),
].map { (pattern: String, template: String, options: NSRegularExpression.Options) in
    // swiftlint:disable:next force_try
    (try! NSRegularExpression(pattern: pattern, options: options), template)
}
