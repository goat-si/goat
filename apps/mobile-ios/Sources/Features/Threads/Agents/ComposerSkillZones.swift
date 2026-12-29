import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The skill rows of the composer menus, in the two zones of the shared core (skill_ranking.rs).
enum ComposerSkillZones {
    /// A skill to show, with its badge and the id its picks are kept under.
    struct Ranked {
        let candidate: ComposerTriggerCandidate
        let zone: FfiSkillZone
        let score: Double
    }

    static func ranked(
        query: String, candidates: [ComposerTriggerCandidate], place: FfiSkillRankContext, locale: Locale = GoatL10n.activeLocale
    ) -> [Ranked] {
        named(composerRankSkillMenu(query: query, skills: candidates.map(\.skillInput), context: place), candidates, locale: locale)
    }

    static func named(_ rows: [FfiRankedSkill], _ candidates: [ComposerTriggerCandidate], locale: Locale = GoatL10n.activeLocale) -> [Ranked] {
        rows.map { row in
            var candidate = candidates[Int(row.index)]
            // A candidate that says nothing about where it comes from gets no badge.
            if candidate.skill != nil {
                let name = row.badge ?? candidate.trailingBadge ?? sourceName(row.source, locale: locale)
                candidate.trailingBadge = row.alsoInCount > 0 ? "\(name) +\(row.alsoInCount)" : name
                candidate.spokenBadge = row.alsoInCount > 0
                    ? "\(name), " + GoatL10n.sourceText("also in \(row.alsoInCount) more", locale: locale) : nil
                candidate.pickID = row.id
            }
            return Ranked(candidate: candidate, zone: row.zone, score: row.score)
        }
    }

    /// The rows of `$` and `@skill:`.
    static func rows(
        query: String, candidates: [ComposerTriggerCandidate], place: FfiSkillRankContext, locale: Locale = GoatL10n.activeLocale
    ) -> [ComposerTriggerRow] {
        ranked(query: query, candidates: candidates, place: place, locale: locale).map {
            mentionRow($0.candidate, section: ($0.zone == .available ? ComposerTriggerHeader.available : .otherHarnesses).title(locale))
        }
    }

    /// The rows after the commands of `/`.
    static func slashRows(
        _ rows: [FfiRankedSkill], _ candidates: [ComposerTriggerCandidate], locale: Locale = GoatL10n.activeLocale
    ) -> [ComposerTriggerRow] {
        named(rows, candidates, locale: locale).map {
            mentionRow(
                $0.candidate, section: ($0.zone == .available ? ComposerTriggerHeader.skills : .otherHarnesses).title(locale),
                title: "/skill:" + $0.candidate.title, action: .insert("$" + $0.candidate.title)
            )
        }
    }

    private static func sourceName(_ source: FfiSkillSourceKind, locale: Locale) -> String {
        switch source {
        case .builtIn: GoatL10n.sourceText("Built-in", locale: locale)
        case .workspace: GoatL10n.sourceText("Project", locale: locale)
        case .goat: "GOAT"
        case .agents, .harness: GoatL10n.sourceText("Global", locale: locale)
        }
    }
}

extension ComposerTriggerCandidate {
    /// What the ranking knows of the skill. Without the skill behind it, that is its name.
    var skillInput: FfiSkillRankInput {
        skill ?? FfiSkillRankInput(
            name: title, displayName: nil, description: subtitle ?? "", aliases: aliases, path: "", scope: nil, source: nil, harnessId: nil,
            alsoIn: [], alsoInHarnesses: [], pluginName: nil, providerDriver: nil, enabled: nil, userInvocable: nil
        )
    }
}

extension FfiSkillRankContext {
    /// A menu that knows neither the provider nor earlier picks.
    static let none = FfiSkillRankContext(providerDriver: nil, usage: [], nowMs: 0)
}

/// What was picked from the `$`, `@` and `/` menus on this phone. mention_usage.rs says how much a pick counts and what is kept.
final class ComposerMentionPicks: @unchecked Sendable {
    static let shared = ComposerMentionPicks()
    static let defaultsKey = "goat2.composer.mentionPicks.v1"

    private struct Stored: Codable { let id: String; let at: [Int64] }

    /// Commands and categories do not count.
    private static let kinds: Set<Substring> = ["bot", "capability", "skill", "app", "window", "file", "thread", "tab"]
    private static let maxIDLength = 2_048

    private let lock = NSLock()
    private let defaults: UserDefaults
    private var picks: [FfiMentionUsage]

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        let stored = defaults.data(forKey: Self.defaultsKey).flatMap { try? JSONDecoder().decode([Stored].self, from: $0) } ?? []
        picks = stored.map { FfiMentionUsage(id: $0.id, pickedAtMs: $0.at) }
    }

    func place(driver: String?, now: Date = Date()) -> FfiSkillRankContext {
        FfiSkillRankContext(providerDriver: driver, usage: lock.withLock { picks }, nowMs: Self.milliseconds(now))
    }

    func hasPicked(_ kind: String) -> Bool { lock.withLock { picks.contains { $0.id.hasPrefix(kind + ":") } } }

    func record(_ row: ComposerTriggerRow, now: Date = Date()) {
        let id = row.pickID ?? row.id
        guard Self.kinds.contains(id.prefix { $0 != ":" }), id.utf8.count <= Self.maxIDLength else { return }
        lock.withLock {
            picks = composerRecordMentionPick(usage: picks, id: id, nowMs: Self.milliseconds(now))
            defaults.set(try? JSONEncoder().encode(picks.map { Stored(id: $0.id, at: $0.pickedAtMs) }), forKey: Self.defaultsKey)
        }
    }

    private static func milliseconds(_ date: Date) -> Int64 { Int64(saturating: date.timeIntervalSince1970 * 1_000) }
}
