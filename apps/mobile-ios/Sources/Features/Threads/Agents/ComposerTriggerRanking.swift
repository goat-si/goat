import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

private let clearTokenCommands: Set<String> = ["model","status","board","usage-limits","plan","default","clear","fork"]
private let mentionPrefixMap: [String: ComposerMentionPrefix] = ["bot":.bot,"bots":.bot,"capability":.capability,"capabilities":.capability,"skill":.skill,"skills":.skill,"app":.app,"apps":.app,"window":.window,"windows":.window,"tab":.tab,"tabs":.tab,"file":.file,"files":.file,"thread":.thread,"threads":.thread]
private let kindPrior: [ComposerTriggerRowKind: Int] = [.bot:7,.capability:7,.skill:6,.app:4,.window:3,.tab:3,.thread:3,.file:2,.model:1]

/// The headers of the ranked menus. The ones the bot chat has too (`GoatBotSuggestTray`) use its words.
enum ComposerTriggerHeader: CaseIterable {
    case recent, available, otherHarnesses, bots, capabilities, skills, apps, windows, tabs, threads, files, models, categories, commands, mentions, pullRequests, suggestions

    /// The section of a ranked row. A category row and a command have none of their own.
    init?(_ kind: ComposerTriggerRowKind) {
        switch kind {
        case .bot: self = .bots
        case .capability: self = .capabilities
        case .skill: self = .skills
        case .app: self = .apps
        case .window: self = .windows
        case .tab: self = .tabs
        case .thread: self = .threads
        case .file: self = .files
        case .model: self = .models
        default: return nil
        }
    }

    func title(_ locale: Locale = GoatL10n.activeLocale) -> String {
        switch self {
        case .bots: BotL10n.sectionBots(locale)
        case .skills: BotL10n.sectionSkills(locale)
        case .threads: BotL10n.sectionThreads(locale)
        case .commands: BotL10n.sectionCommands(locale)
        case .suggestions: BotL10n.suggestions(locale)
        case .pullRequests: GoatL10n.string(.prTitle, locale: locale)
        case .capabilities: GoatL10n.sourceText("Capabilities", ko: "기능", locale: locale)
        case .apps: GoatL10n.sourceText("Apps", ko: "앱", locale: locale)
        case .windows: GoatL10n.sourceText("Windows", locale: locale)
        case .tabs: GoatL10n.sourceText("Open tabs", locale: locale)
        case .recent: GoatL10n.sourceText("Recent", locale: locale)
        case .available: GoatL10n.sourceText("Available in this thread", locale: locale)
        case .otherHarnesses: GoatL10n.sourceText("Other harnesses", locale: locale)
        case .files: GoatL10n.sourceText("Files & folders", ko: "파일 및 폴더", locale: locale)
        case .models: GoatL10n.sourceText("Models", ko: "모델", locale: locale)
        case .categories: GoatL10n.sourceText("Categories", ko: "카테고리", locale: locale)
        case .mentions: GoatL10n.sourceText("Mentions", ko: "멘션", locale: locale)
        }
    }
}

/// The match quality of a row, 0 to 1, or nil when it does not match. The rule is `composer_scoring.rs`.
private func scoreText(_ query: String, primary: String, aliases: [String], secondary: [(String, Double)]) -> Double? {
    composerScoreTriggerFields(
        rawQuery: query, primary: primary, aliases: aliases,
        secondary: secondary.map { FfiWeightedSearchField(text: $0.0, weight: $0.1) })
}

public func scoreTriggerCandidate(query: String, primary: String, aliases: [String] = [], secondary: [(String, Double)] = []) -> Double? {
    scoreText(query, primary: primary, aliases: aliases, secondary: secondary)
}

public func parseMentionQuery(_ rawQuery: String) -> ParsedComposerMentionQuery {
    let trimmed = trimStart(rawQuery)
    if let token = regexFirst(#"^([A-Za-z]+):(.*)$"#, trimmed, group: 1)?.lowercased(with: posix), let prefix = mentionPrefixMap[token] {
        let rest = regexFirst(#"^([A-Za-z]+):(.*)$"#, trimmed, group: 2) ?? ""
        return ParsedComposerMentionQuery(prefix: prefix, query: trimStart(rest), rawQuery: rawQuery)
    }
    return ParsedComposerMentionQuery(prefix: nil, query: trimmed, rawQuery: rawQuery)
}

func mentionRow(_ candidate: ComposerTriggerCandidate, section: String?, title: String? = nil, action: ComposerTriggerAction? = nil) -> ComposerTriggerRow {
    var row = ComposerTriggerRow(
        id: candidate.id,
        section: section,
        title: title ?? candidate.title,
        subtitle: candidate.subtitle,
        symbol: candidate.symbol,
        action: action ?? candidate.action,
        isInactive: candidate.isInactive,
        isInert: candidate.isInert,
        trailingBadge: candidate.trailingBadge
    )
    row.bot = candidate.bot
    row.pickID = candidate.pickID
    row.spokenBadge = candidate.spokenBadge
    return row
}
private func secondaryWeight(_ kind: ComposerTriggerRowKind) -> Double {
    switch kind { case .capability, .skill: 0.6; case .model: 0.55; default: 0.5 }
}

/// Made on each use, so the words follow the language of the app.
public var composerBareMentionCategories: [ComposerTriggerCandidate] { [
    ComposerTriggerCandidate(id: "category:skill", kind: .category, title: GoatL10n.sourceText("Skills"), subtitle: GoatL10n.sourceText("Browse available skills"), symbol: "cube", aliases: [], action: .insertPrefix("@skill:")),
    ComposerTriggerCandidate(id: "category:app", kind: .category, title: GoatL10n.sourceText("Apps"), subtitle: GoatL10n.sourceText("Mention a running application"), symbol: "desktopcomputer", aliases: [], action: .insertPrefix("@app:")),
    ComposerTriggerCandidate(id: "category:file", kind: .category, title: GoatL10n.sourceText("Files"), subtitle: GoatL10n.sourceText("Search files and folders in this workspace"), symbol: "folder", aliases: [], action: .insertPrefix("@file:")),
    ComposerTriggerCandidate(id: "category:thread", kind: .category, title: GoatL10n.sourceText("Threads"), subtitle: GoatL10n.sourceText("Reference another conversation thread"), symbol: "text.bubble", aliases: [], action: .insertPrefix("@thread:")),
] }

/// Offered where a thread has tabs open.
private var tabCategory: ComposerTriggerCandidate {
    ComposerTriggerCandidate(
        id: "category:tab", kind: .category, title: GoatL10n.sourceText("Tabs"), subtitle: GoatL10n.sourceText("Reference an open browser tab"),
        symbol: "globe", aliases: [], action: .insertPrefix("@tab:")
    )
}

/// Only what can be offered now is recent: a closed window or a skill that was turned off is not.
private func recentCandidates(_ candidates: [ComposerTriggerCandidate], place: FfiSkillRankContext) -> [ComposerTriggerCandidate] {
    guard !place.usage.isEmpty else { return [] }
    let skills = ComposerSkillZones.ranked(query: "", candidates: candidates.filter { $0.kind == .skill }, place: place).map(\.candidate)
    let offered = Dictionary(
        (candidates.filter { $0.kind != .skill && !$0.isInactive } + skills).map { ($0.pickID ?? $0.id, $0) }, uniquingKeysWith: { first, _ in first }
    )
    return Array(composerRankRecentMentions(usage: place.usage, nowMs: place.nowMs).compactMap { offered[$0] }.prefix(5))
}

public func rankComposerTriggerRows(trigger: ComposerTrigger, candidates: [ComposerTriggerCandidate]) -> [ComposerTriggerRow] {
    rankComposerTriggerRows(trigger: trigger, candidates: candidates, place: .none)
}

/// `place` is the provider of the thread and what was picked before.
func rankComposerTriggerRows(
    trigger: ComposerTrigger, candidates: [ComposerTriggerCandidate], place: FfiSkillRankContext
) -> [ComposerTriggerRow] {
    switch trigger.kind {
    case .pullRequest:
        let section = ComposerTriggerHeader.pullRequests.title()
        return candidates.filter { $0.kind == .pullRequest }.map { mentionRow($0, section: section) }
    case .skill:
        return ComposerSkillZones.rows(query: trigger.query, candidates: candidates.filter { $0.kind == .skill }, place: place)
    case .slashCommand:
        let commands = candidates.filter { $0.kind == .slashCommand }, skills = candidates.filter { $0.kind == .skill }
        let names = commands.map { $0.title.replacingOccurrences(of: #"^/+"#, with: "", options: .regularExpression) }
        let order = composerRankSlashMenu(
            query: trigger.query,
            commands: zip(names, commands).map { FfiProviderSlashCommandInput(name: $0, description: $1.subtitle ?? "") },
            skills: skills.map(\.skillInput),
            context: place
        )
        return order.commands.map { at in
            let name = names[Int(at)]
            let action: ComposerTriggerAction = clearTokenCommands.contains(name) ? .clearToken(command: name) : .insert("/" + name)
            return mentionRow(commands[Int(at)], section: nil, title: "/" + name, action: action)
        } + ComposerSkillZones.slashRows(order.skills, skills)
    case .path:
        let parsed = parseMentionQuery(trigger.query)
        func row(_ candidate: ComposerTriggerCandidate) -> ComposerTriggerRow {
            let section = ComposerTriggerHeader(candidate.kind)?.title()
            guard candidate.kind == .bot, case .insert(let link) = candidate.action else {
                return mentionRow(candidate, section: section)
            }
            let particle = KoreanAddressParticle.typed(in: parsed.query, after: [candidate.title, formatGoatBotAtHandle(name: candidate.title)])
            return mentionRow(candidate, section: section, action: .insert(link + particle))
        }
        if parsed.prefix == nil, parsed.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            let recent = recentCandidates(candidates, place: place), recentIDs = Set(recent.map(\.id))
            let capabilities = candidates.filter { $0.kind == .capability }.map(row)
            let bots = candidates.filter { $0.kind == .bot && !recentIDs.contains($0.id) }.prefix(5).map(row)
            let categories = composerBareMentionCategories + (candidates.contains { $0.kind == .tab } ? [tabCategory] : [])
            return recent.map { mentionRow($0, section: ComposerTriggerHeader.recent.title()) } + bots + capabilities
                + categories.map { mentionRow($0, section: ComposerTriggerHeader.categories.title()) }
        }
        let skills = candidates.filter { $0.kind == .skill }
        if parsed.prefix == .skill { return ComposerSkillZones.rows(query: parsed.query, candidates: skills, place: place) }
        let allowModels = parsed.prefix == nil && parsed.query.trimmingCharacters(in: .whitespacesAndNewlines).utf16.count >= 2
        let hasText = !parsed.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let pool = candidates.filter { candidate in
            switch candidate.kind {
            case .skill: false
            case .model: allowModels
            // The windows of an app are found with it, as on the web.
            case .window where parsed.prefix == .app: hasText
            default: kindPrior[candidate.kind] != nil && (parsed.prefix == nil || candidate.kind.rawValue == parsed.prefix?.rawValue)
            }
        }
        let found = parsed.prefix == nil ? ComposerSkillZones.ranked(query: parsed.query, candidates: skills, place: place).prefix(3) : []
        let scored = (pool.compactMap { candidate -> (ComposerTriggerCandidate, Double)? in
            let secondary = candidate.subtitle.map { [($0, secondaryWeight(candidate.kind))] } ?? []
            // A model mention splits words on `:`, `/` and `-` (RN `composerModelMentions.ts`).
            let query = candidate.kind == .model ? regexReplace(#"[:/\-]+"#, parsed.query, " ") : parsed.query
            // A bot is also found by its handle, and by its name with the particle the query ends with.
            let aliases = candidate.kind == .bot
                ? botMentionAliases(query: query, name: candidate.title, botId: candidate.bot?.botID ?? "") : candidate.aliases
            guard let match = scoreText(query, primary: candidate.title, aliases: aliases, secondary: secondary) else { return nil }
            return (candidate, 100 * match + Double(kindPrior[candidate.kind] ?? 0))
        } + found.map { ($0.candidate, 100 * $0.score + Double(kindPrior[.skill] ?? 0)) })
            .sorted { $0.1 == $1.1 ? $0.0.title < $1.0.title : $0.1 > $1.1 }
        if parsed.prefix != nil {
            let own = scored.filter { $0.0.kind.rawValue == parsed.prefix?.rawValue }, others = scored.filter { $0.0.kind.rawValue != parsed.prefix?.rawValue }
            return (own + others).prefix(20).map { row($0.0) }
        }
        var counts: [ComposerTriggerRowKind: Int] = [:], kept: [ComposerTriggerCandidate] = []
        for item in scored {
            if kept.count >= 8 { break }
            let count = counts[item.0.kind] ?? 0
            if count >= 3 { continue }
            counts[item.0.kind] = count + 1
            kept.append(item.0)
        }
        var order: [ComposerTriggerRowKind] = [], buckets: [ComposerTriggerRowKind: [ComposerTriggerCandidate]] = [:]
        for candidate in kept {
            if buckets[candidate.kind] == nil { order.append(candidate.kind); buckets[candidate.kind] = [] }
            buckets[candidate.kind, default: []].append(candidate)
        }
        // A bot and a thread of the same name: the bot is the one to talk to, so its section comes first.
        if let thread = order.firstIndex(of: .thread), let bot = order.firstIndex(of: .bot), bot > thread {
            order.insert(order.remove(at: bot), at: thread)
        }
        return order.flatMap { kind in (buckets[kind] ?? []).map(row) }
    }
}

public func composerTriggerEmptyMessage(kind: ComposerTriggerKind?, isLoading: Bool, query: String) -> String {
    if isLoading { return kind == .path ? GoatL10n.sourceText("Searching files…") : GoatL10n.sourceText("Loading…") }
    let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
    switch kind {
    case .pullRequest: return trimmed.isEmpty ? GoatL10n.sourceText("No matching pull requests.") : GoatL10n.sourceText("No pull requests matching \"#\(trimmed)\".")
    case .path: return trimmed.isEmpty ? GoatL10n.sourceText("No matching mentions.") : GoatL10n.sourceText("No matching mentions for \"@\(trimmed)\".")
    case .skill: return trimmed.isEmpty ? GoatL10n.sourceText("No skills found.") : GoatL10n.sourceText("No skills matching \"$\(trimmed)\".")
    case .slashCommand: return trimmed.isEmpty ? GoatL10n.sourceText("No matching commands.") : GoatL10n.sourceText("No command or skill matching \"/\(trimmed)\".")
    case nil: return GoatL10n.sourceText("No results.")
    }
}


/// RN PLAN_MODE_ENABLED (packages/goat2-client/src/planMode.ts:7): plan mode is off in shipping RN.
public let composerPlanModeEnabled = false

public func composerSlashCommandCandidates(
    query: String,
    atMessageStart: Bool,
    hasThread: Bool,
    hasCompactableConversation: Bool = false,
    offersUsageLimits: Bool = false,
    offersSideChat: Bool = false,
    offersFork: Bool = false,
    reservesFork: Bool = false,
    offersClear: Bool = false,
    offersBoard: Bool = false,
    allowInteractionMode: Bool = false,
    providerShowsInteractionModeToggle: Bool = false,
    planModeEnabled: Bool = composerPlanModeEnabled,
    providerDriver: String? = nil,
    providerCommands: [(name: String, description: String?)] = []
) -> [ComposerTriggerCandidate] {
    var entries: [(name: String, description: String, provider: Bool)] = []
    func add(_ name: String, _ description: String, provider: Bool = false) {
        entries.append((name, description, provider))
    }
    add("model", GoatL10n.sourceText("Switch model"))
    add("status", GoatL10n.sourceText("Show session status"))
    if offersBoard { add("board", GoatL10n.sourceText("Open the board")) }
    // RN use-composer-command-menu.ts:156-157 with providerOffersPlan (legacy-plan-mode.ts:20-21).
    if allowInteractionMode, planModeEnabled, providerShowsInteractionModeToggle {
        add("plan", GoatL10n.sourceText("Switch to plan mode"))
        add("default", GoatL10n.sourceText("Switch to default mode"))
    }
    if atMessageStart {
        if offersSideChat {
            add("side", GoatL10n.sourceText("Ask a side question"))
            add("btw", GoatL10n.sourceText("Same as /side"))
        }
        if offersFork { add("fork", GoatL10n.sourceText("Fork this thread")) }
        if offersClear { add("clear", GoatL10n.sourceText("Clear context and start a fresh session")) }
        for command in providerCommands {
            let name = command.name
            if name == "compact", !hasCompactableConversation { continue }
            if name == "fork", reservesFork { continue }
            if name == "clear", offersClear { continue }
            if name == "board", offersBoard { continue }
            if name == "usage-limits", offersUsageLimits, !hasThread { continue }
            if !hasThread, providerDriver == "codex", name == "feedback" { continue }
            add(name, command.description ?? "", provider: true)
        }
    }
    let ordered = composerRankSlashMenu(
        query: query, commands: entries.map { FfiProviderSlashCommandInput(name: $0.name, description: $0.description) }, skills: [], context: .none
    ).commands.map { entries[Int($0)] }
    return ordered.map { entry in
        let action: ComposerTriggerAction = clearTokenCommands.contains(entry.name)
            ? .clearToken(command: entry.name)
            : .insert("/" + entry.name)
        return ComposerTriggerCandidate(
            id: (entry.provider ? "pcmd:" : "cmd:") + entry.name,
            kind: .slashCommand,
            title: "/" + entry.name,
            subtitle: entry.description.isEmpty ? nil : entry.description,
            symbol: "terminal",
            aliases: [],
            action: action
        )
    }
}
