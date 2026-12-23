import Foundation
import Observation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

let goatBotSuggestionLimit = 6

public struct GoatBotTriggerMachine: Sendable, Equatable {
    public let id, label: String
    public init(id: String, label: String) { self.id = id; self.label = label }
}

public struct GoatBotTriggerThread: Sendable, Equatable {
    public let id, title: String
    public let machine, machineID: String?
    public init(id: String, title: String, machine: String?, machineID: String? = nil) {
        self.id = id; self.title = title; self.machine = machine; self.machineID = machineID
    }
}

public struct GoatBotTriggerSkill: Sendable, Equatable {
    public let name: String
    public let displayName: String?
    public let description: String?
    public let shortDescription: String?
    public let userInvocable: Bool

    public init(
        name: String,
        displayName: String? = nil,
        description: String? = nil,
        shortDescription: String? = nil,
        userInvocable: Bool = true
    ) {
        self.name = name
        self.displayName = displayName
        self.description = description
        self.shortDescription = shortDescription
        self.userInvocable = userInvocable
    }
}

public struct GoatBotTriggerBot: Sendable, Equatable {
    public let botID: String
    public let name: String
    public let isMain: Bool
    public let purpose: String?
    public let face: BotFaceDescriptor?
    public let machineID: String?

    public init(
        botID: String,
        name: String,
        isMain: Bool = false,
        purpose: String? = nil,
        face: BotFaceDescriptor? = nil,
        machineID: String? = nil
    ) {
        self.botID = botID
        self.name = name
        self.isMain = isMain
        self.purpose = purpose
        self.face = face
        self.machineID = machineID
    }
}

public struct GoatBotTriggerProviderCommand: Sendable, Equatable {
    public let name: String
    public let description: String?

    public init(name: String, description: String? = nil) {
        self.name = name
        self.description = description
    }
}

/// Who a bot chat message goes to when addressed to another bot via `@` (RN `goatBotComposerTarget.ts`).
public struct GoatBotComposerTarget: Sendable, Equatable, Hashable {
    public let botID: String
    public let name: String

    public init(botID: String, name: String) {
        self.botID = botID
        self.name = name
    }
}

/// Result of parsing a hand-typed leading `@handle` at Send (RN `readTypedBotAddress`).
public enum GoatBotTypedAddress: Sendable, Equatable {
    case none
    case bot(target: GoatBotComposerTarget, text: String)
    case unknown(handle: String)
}

public struct GoatBotTriggerSources: Sendable, Equatable {
    public var machines: [GoatBotTriggerMachine]
    public var threads: [GoatBotTriggerThread]
    public var skills: [GoatBotTriggerSkill]
    public var bots: [GoatBotTriggerBot]
    public var providerCommands: [GoatBotTriggerProviderCommand]

    public init(
        machines: [GoatBotTriggerMachine],
        threads: [GoatBotTriggerThread],
        skills: [GoatBotTriggerSkill] = [],
        bots: [GoatBotTriggerBot] = [],
        providerCommands: [GoatBotTriggerProviderCommand] = []
    ) {
        self.machines = machines
        self.threads = threads
        self.skills = skills
        self.bots = bots
        self.providerCommands = providerCommands
    }
}

public struct GoatBotSuggestion: Sendable, Equatable, Identifiable {
    public enum Kind: Sendable, Equatable { case bot, skill, machine, thread, command }
    public enum Action: Sendable, Equatable { case clear, model }
    public let id, label, description: String
    public let kind: Kind
    public let insert: String?
    public let action: Action?
    public let botID: String?
    public let bot: GoatBotTriggerBot?

    public init(
        id: String,
        label: String,
        description: String,
        kind: Kind,
        insert: String?,
        action: Action?,
        botID: String? = nil,
        bot: GoatBotTriggerBot? = nil
    ) {
        self.id = id
        self.label = label
        self.description = description
        self.kind = kind
        self.insert = insert
        self.action = action
        self.botID = botID
        self.bot = bot
    }
}

/// Thread-safe handoff keyed strictly by `clientKey` so `GoatBotFullViewModel.sendWithComposerTriggers()`
/// passes an addressed `GoatBotComposerTarget` into `LiveGoatCoreClient.goatBotSend`.
/// Never evicts on a short timer (protecting slow video uploads) and retains the target across transient
/// send failures until `send_input` succeeds (`remove`) or the user discards/edits the failed row.
final class GoatBotPendingSendTargetBridge: @unchecked Sendable {
    static let shared = GoatBotPendingSendTargetBridge()
    private static let maxEntries = 256

    private let lock = NSLock()
    private var entries: [String: GoatBotComposerTarget] = [:]
    private var order: [String] = []

    func register(_ target: GoatBotComposerTarget, clientKey: String) {
        let key = clientKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty else { return }
        lock.withLock {
            if entries[key] == nil {
                order.append(key)
            }
            entries[key] = target
            while order.count > Self.maxEntries {
                let oldest = order.removeFirst()
                entries.removeValue(forKey: oldest)
            }
        }
    }

    func peek(clientKey: String) -> GoatBotComposerTarget? {
        let key = clientKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty else { return nil }
        return lock.withLock { entries[key] }
    }

    func remove(clientKey: String) {
        let key = clientKey.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty else { return }
        lock.withLock {
            entries.removeValue(forKey: key)
            order.removeAll { $0 == key }
        }
    }
}

/// Main-actor observable mirror so SwiftUI re-evaluates `composerSuggestions` the instant
/// `rescanGlobalSkills` completes asynchronously inside `goatBotLoadChat`.
@MainActor
@Observable
final class GoatBotLiveTriggerSkillsStore {
    static let shared = GoatBotLiveTriggerSkillsStore()
    private(set) var revision: UInt64 = 0
    private var skillsByEnv: [String: [GoatBotTriggerSkill]] = [:]

    func update(_ skills: [GoatBotTriggerSkill], forEnvironmentID envID: String) {
        skillsByEnv[envID] = skills
        revision &+= 1
    }

    func skills(forEnvironmentID envID: String?) -> [GoatBotTriggerSkill] {
        _ = revision
        guard let trimmed = envID?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return [] }
        return skillsByEnv[trimmed] ?? []
    }
}

/// 30-second TTL cache populated by `LiveGoatCoreClient.goatBotLoadChat` so Bot Chat `$` and `/skill:`
/// triggers work immediately on live hosts without requiring route-level skill plumbing.
final class GoatBotLiveTriggerSkillsCache: @unchecked Sendable {
    static let shared = GoatBotLiveTriggerSkillsCache()
    private static let ttl: TimeInterval = 30

    private struct Entry {
        let fetchedAt: Date
        let skills: [GoatBotTriggerSkill]
    }

    private let lock = NSLock()
    private var entries: [String: Entry] = [:]

    func needsRefresh(forEnvironmentID envID: String) -> Bool {
        let trimmed = envID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return false }
        let now = Date()
        return lock.withLock {
            guard let entry = entries[trimmed] else { return true }
            return now.timeIntervalSince(entry.fetchedAt) >= Self.ttl
        }
    }

    func store(_ records: [GlobalSkillRecord], forEnvironmentID envID: String) {
        let trimmed = envID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let mapped = records.map {
            GoatBotTriggerSkill(
                name: $0.name,
                displayName: $0.displayName,
                description: $0.description,
                shortDescription: $0.description,
                userInvocable: $0.enabled
            )
        }
        let now = Date()
        lock.withLock { entries[trimmed] = Entry(fetchedAt: now, skills: mapped) }
        Task { @MainActor in
            GoatBotLiveTriggerSkillsStore.shared.update(mapped, forEnvironmentID: trimmed)
        }
    }

    func skills(forEnvironmentID envID: String?) -> [GoatBotTriggerSkill] {
        guard let trimmed = envID?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else { return [] }
        return lock.withLock { entries[trimmed]?.skills ?? [] }
    }
}

/// Canonical `@` mention handle for a bot (RN `formatGoatBotAtHandle`, `goatBotAtTag.ts:30-46`).
public func formatGoatBotAtHandle(name: String, fallbackID: String = "bot") -> String {
    func clean(_ raw: String) -> String {
        let nfc = raw.precomposedStringWithCanonicalMapping.trimmingCharacters(in: .whitespacesAndNewlines)
        let dropped = String(nfc.drop(while: { $0 == "@" }))
        let dashed = dropped.split(whereSeparator: \.isWhitespace).joined(separator: "-")
        let allowed = String(dashed.unicodeScalars.filter { scalar in
            CharacterSet.letters.contains(scalar) || CharacterSet.decimalDigits.contains(scalar)
                || scalar == "_" || scalar == "-"
        })
        let collapsed = allowed.replacingOccurrences(of: "-+", with: "-", options: .regularExpression)
        return collapsed.trimmingCharacters(in: CharacterSet(charactersIn: "-"))
    }
    let primary = clean(name)
    if !primary.isEmpty { return primary }
    let fallback = clean(fallbackID)
    return fallback.isEmpty ? "bot" : fallback
}

/// Orders active bots with other bots ahead of the current chat's bot (RN `selectBotTriggerTargets`).
public func selectBotTriggerTargets(
    bots: [GoatBotTriggerBot],
    currentBotID: String?
) -> [GoatBotTriggerBot] {
    var seen: Set<String> = []
    var unique: [GoatBotTriggerBot] = []
    for bot in bots where seen.insert(bot.botID).inserted {
        unique.append(bot)
    }
    guard unique.count > 1, let currentBotID else { return unique }
    let currentRaw = HostScopedThreadID.rawThreadID(from: currentBotID)
    let others = unique.filter { $0.botID != currentBotID && HostScopedThreadID.rawThreadID(from: $0.botID) != currentRaw }
    let current = unique.filter { $0.botID == currentBotID || HostScopedThreadID.rawThreadID(from: $0.botID) == currentRaw }
    return others + current
}

private func botMentionKey(_ value: String) -> String {
    let nfc = value.precomposedStringWithCanonicalMapping.trimmingCharacters(in: .whitespacesAndNewlines)
    return String(nfc.drop(while: { $0 == "@" })).lowercased()
}

private func botAnswersTo(_ bot: GoatBotTriggerBot, key: String) -> Bool {
    let rawID = HostScopedThreadID.rawThreadID(from: bot.botID)
    return botMentionKey(formatGoatBotAtHandle(name: bot.name, fallbackID: rawID)) == key
        || botMentionKey(bot.name) == key
        || botMentionKey(bot.botID) == key
        || botMentionKey(rawID) == key
}

private let leadingBotHandleRegex: NSRegularExpression? = try? NSRegularExpression(
    pattern: #"^@([\p{L}\p{N}_-]+)(?=[\s,:]|$)"#
)

/// Parses a hand-typed leading `@handle` at Send (RN `readTypedBotAddress`, `goatBotComposerTarget.ts:36-57`).
public func readTypedBotAddress(
    text: String,
    bots: [GoatBotTriggerBot],
    currentBotID: String,
    machines: [GoatBotTriggerMachine] = []
) -> GoatBotTypedAddress {
    let trimmed = String(text.drop(while: \.isWhitespace))
    guard let regex = leadingBotHandleRegex else { return .none }
    let ns = trimmed as NSString
    guard let match = regex.firstMatch(in: trimmed, range: NSRange(location: 0, length: ns.length)),
          match.numberOfRanges > 1 else {
        return .none
    }
    let handle = ns.substring(with: match.range(at: 1))
    let key = botMentionKey(handle)
    let currentRaw = HostScopedThreadID.rawThreadID(from: currentBotID)
    if let bot = bots.first(where: { botAnswersTo($0, key: key) }) {
        if bot.botID == currentBotID || HostScopedThreadID.rawThreadID(from: bot.botID) == currentRaw {
            return .none
        }
        let afterMatch = ns.substring(from: match.range.location + match.range.length)
        let rest = String(afterMatch.drop(while: { $0.isWhitespace || $0 == "," || $0 == ":" }))
        let name = bot.name.trimmingCharacters(in: .whitespacesAndNewlines)
        return .bot(target: GoatBotComposerTarget(botID: bot.botID, name: name.isEmpty ? bot.botID : name), text: rest)
    }
    if machines.contains(where: {
        botMentionKey($0.label.trimmingCharacters(in: .whitespacesAndNewlines).split(whereSeparator: \.isWhitespace).joined(separator: "-")) == key
    }) {
        return .none
    }
    return .unknown(handle: "@\(handle)")
}

public func pickBotComposerTarget(
    botID: String,
    bots: [GoatBotTriggerBot],
    currentBotID: String
) -> GoatBotComposerTarget? {
    let rawPicked = HostScopedThreadID.rawThreadID(from: botID)
    let rawCurrent = HostScopedThreadID.rawThreadID(from: currentBotID)
    if botID == currentBotID || rawPicked == rawCurrent { return nil }
    guard let bot = bots.first(where: { $0.botID == botID || HostScopedThreadID.rawThreadID(from: $0.botID) == rawPicked }) else {
        return nil
    }
    let name = bot.name.trimmingCharacters(in: .whitespacesAndNewlines)
    return GoatBotComposerTarget(botID: bot.botID, name: name.isEmpty ? bot.botID : name)
}

/// Delegates trigger extraction to Rust `composer_extract_trigger` (`composer_outbox_ffi/state.rs:34`).
func goatBotExtractTrigger(text: String, cursorUTF16: Int) -> ComposerTrigger? {
    #if canImport(GoatClientCore)
    guard let m = GoatClientCore.composerExtractTrigger(text: text, cursorUtf16: UInt32(clamping: max(0, cursorUTF16))) else { return nil }
    let kind: ComposerTriggerKind = switch m.kind { case .mention: .path; case .slashCommand: .slashCommand; case .skill: .skill }
    return ComposerTrigger(kind: kind, query: m.kind == .mention ? m.rawQuery : m.query, rangeStart: Int(m.rangeStartUtf16), rangeEnd: Int(m.rangeEndUtf16))
    #else
    guard let trigger = detectComposerTrigger(text: text, cursorUTF16: cursorUTF16), trigger.kind != .pullRequest else { return nil }
    return trigger
    #endif
}

/// Delegates trigger token replacement to Rust `composer_replace_trigger_token` (`composer_outbox_ffi/state.rs:42`).
func goatBotReplaceTriggerToken(
    text: String, start: Int, end: Int, insertion: String, appendSpace: Bool = true, swallowTrailingSpace: Bool? = nil
) -> (text: String, cursorUTF16: Int) {
    #if canImport(GoatClientCore)
    let r = GoatClientCore.composerReplaceTriggerToken(
        text: text, rangeStartUtf16: UInt32(clamping: max(0, start)), rangeEndUtf16: UInt32(clamping: max(0, end)),
        insertion: insertion, appendSpace: appendSpace, swallowTrailingSpace: swallowTrailingSpace ?? appendSpace
    )
    return (r.text, Int(r.cursorUtf16))
    #else
    return replaceTriggerRange(text: text, start: start, end: end, insertion: insertion, appendSpace: appendSpace, swallowTrailingSpace: swallowTrailingSpace)
    #endif
}

func goatBotThreadLink(id: String, title: String) -> String {
    let href = "goat-thread://v1/" + id
    let cleaned = title.components(separatedBy: CharacterSet(charactersIn: "[]\\\r\n")).joined(separator: " ")
        .split(whereSeparator: \.isWhitespace).joined(separator: " ")
    return "[\(cleaned.isEmpty ? id : cleaned)](\((href.contains("(") || href.contains(")")) ? "<\(href)>" : href))"
}

private let goatBotCodingOnlyCommands: Set<String> = [
    "plan", "default", "fork", "side", "btw", "status", "compact", "usage-limits",
]

private func skillSuggestion(_ s: GoatBotTriggerSkill) -> GoatBotSuggestion {
    let desc = (s.shortDescription?.trimmedNonEmpty ?? s.description?.trimmedNonEmpty ?? "")
    return GoatBotSuggestion(
        id: "skill:\(s.name)",
        label: "$\(s.name)",
        description: desc,
        kind: .skill,
        insert: "$\(s.name)",
        action: nil
    )
}

private func rankBotSkills(_ skills: [GoatBotTriggerSkill], query: String, namesOnly: Bool = false) -> [GoatBotSuggestion] {
    var seen: Set<String> = []
    let usable = skills.filter { skill in
        guard skill.userInvocable else { return false }
        let key = skill.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return !key.isEmpty && seen.insert(key).inserted
    }
    let q = query.trimmingCharacters(in: .whitespacesAndNewlines)
    if q.isEmpty {
        return usable.map(skillSuggestion)
    }
    return usable.enumerated().compactMap { index, skill -> (GoatBotSuggestion, Double, Int)? in
        let aliases = [skill.displayName].compactMap { $0?.trimmedNonEmpty }
        let secondary: [(String, Double)] = namesOnly
            ? []
            : [skill.shortDescription, skill.description].compactMap { $0?.trimmedNonEmpty }.map { ($0, 0.6) }
        guard let score = scoreTriggerCandidate(query: q, primary: skill.name, aliases: aliases, secondary: secondary) else {
            return nil
        }
        return (skillSuggestion(skill), score, index)
    }.sorted { lhs, rhs in
        lhs.1 == rhs.1 ? lhs.2 < rhs.2 : lhs.1 > rhs.1
    }.map(\.0)
}

private func botSuggestion(_ b: GoatBotTriggerBot) -> GoatBotSuggestion {
    let handle = formatGoatBotAtHandle(name: b.name, fallbackID: HostScopedThreadID.rawThreadID(from: b.botID))
    let desc = b.purpose?.trimmedNonEmpty ?? b.name.trimmedNonEmpty ?? BotL10n.chatSuggestionBot(GoatL10n.activeLocale)
    return GoatBotSuggestion(
        id: "bot:\(b.botID)",
        label: "@\(handle)",
        description: desc,
        kind: .bot,
        insert: "@\(handle)",
        action: nil,
        botID: b.botID,
        bot: b
    )
}

private func machineSuggestion(_ m: GoatBotTriggerMachine) -> GoatBotSuggestion {
    GoatBotSuggestion(
        id: "machine:\(m.id)",
        label: m.label,
        description: BotL10n.chatSuggestionMachine(GoatL10n.activeLocale),
        kind: .machine,
        insert: "@" + m.label.split(whereSeparator: \.isWhitespace).joined(separator: "-"),
        action: nil
    )
}

private func threadSuggestion(_ t: GoatBotTriggerThread) -> GoatBotSuggestion {
    let label = t.title.trimmedNonEmpty ?? t.id
    // The thread's own ID: the app's "computer::thread" form means nothing to the bot or to Web.
    let link = goatBotThreadLink(id: ComposerRemoteThreadIDParser.parse(t.id).rawThreadID, title: label)
    return GoatBotSuggestion(
        id: "thread:\(t.id)",
        label: label,
        description: t.machine.map { BotL10n.chatSuggestionThreadOn($0, GoatL10n.activeLocale) } ?? BotL10n.chatSuggestionThread(GoatL10n.activeLocale),
        kind: .thread,
        insert: t.machine.map { "\(link) (on \($0))" } ?? link,
        action: nil
    )
}

func goatBotSuggestions(
    trigger: ComposerTrigger,
    sources: GoatBotTriggerSources,
    canClear: Bool,
    canOpenModel: Bool = false
) -> [GoatBotSuggestion] {
    switch trigger.kind {
    case .skill:
        return Array(rankBotSkills(sources.skills, query: trigger.query).prefix(goatBotSuggestionLimit))
    case .path:
        let rawQuery = trigger.query
        let bots = sources.bots
        if let firstSpace = rawQuery.firstIndex(of: " "), firstSpace > rawQuery.startIndex, !bots.isEmpty {
            let leading = botMentionKey(String(rawQuery[..<firstSpace]))
            if bots.contains(where: { botAnswersTo($0, key: leading) }) {
                return []
            }
        }
        let q = rawQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        if q.isEmpty {
            let list = bots.prefix(3).map(botSuggestion)
                + sources.machines.prefix(2).map(machineSuggestion)
                + sources.threads.map(threadSuggestion)
            return Array(list.prefix(goatBotSuggestionLimit))
        }
        let bHits = bots.enumerated().compactMap { i, b -> (GoatBotSuggestion, Double, Int, Int)? in
            let handle = formatGoatBotAtHandle(name: b.name, fallbackID: HostScopedThreadID.rawThreadID(from: b.botID))
            let aliases = handle != b.name ? [handle] : []
            let secondary: [(String, Double)] = b.purpose?.trimmedNonEmpty.map { [($0, 0.5)] } ?? []
            return scoreTriggerCandidate(query: q, primary: b.name, aliases: aliases, secondary: secondary)
                .map { (botSuggestion(b), $0, 0, i) }
        }
        let mHits = sources.machines.enumerated().compactMap { i, m in
            scoreTriggerCandidate(query: q, primary: m.label).map { (machineSuggestion(m), $0, 1, i) }
        }
        let tHits = sources.threads.enumerated().compactMap { i, t in
            scoreTriggerCandidate(query: q, primary: t.title, secondary: [(t.id, 0.5)]).map { (threadSuggestion(t), $0, 2, i) }
        }
        return Array((bHits + mHits + tHits).sorted { ($0.1, -$0.2, -$0.3) > ($1.1, -$1.2, -$1.3) }.prefix(goatBotSuggestionLimit).map(\.0))
    case .slashCommand:
        let q = String(trigger.query.drop(while: { $0 == "/" })).trimmingCharacters(in: .whitespacesAndNewlines)
        var commands: [(name: String, item: GoatBotSuggestion)] = []
        if canClear, trigger.rangeStart == 0 {
            commands.append((
                "clear",
                GoatBotSuggestion(
                    id: "command:clear",
                    label: "/clear",
                    description: BotL10n.chatCommandClear(GoatL10n.activeLocale),
                    kind: .command,
                    insert: nil,
                    action: .clear
                )
            ))
        }
        if canOpenModel {
            commands.append((
                "model",
                GoatBotSuggestion(
                    id: "command:model",
                    label: "/model",
                    description: BotL10n.chatCommandModel(GoatL10n.activeLocale),
                    kind: .command,
                    insert: nil,
                    action: .model
                )
            ))
        }
        if trigger.rangeStart == 0 {
            let skillNames = Set(sources.skills.map { $0.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() })
            for cmd in sources.providerCommands {
                let name = cmd.name.trimmingCharacters(in: .whitespacesAndNewlines)
                let key = name.lowercased()
                guard !key.isEmpty,
                      !goatBotCodingOnlyCommands.contains(key),
                      !skillNames.contains(key),
                      !commands.contains(where: { $0.name == key })
                else { continue }
                commands.append((
                    key,
                    GoatBotSuggestion(
                        id: "command:\(name)",
                        label: "/\(name)",
                        description: cmd.description?.trimmedNonEmpty ?? "",
                        kind: .command,
                        insert: "/\(name)",
                        action: nil
                    )
                ))
            }
        }
        let matchedCommands: [GoatBotSuggestion] = commands.enumerated().compactMap { index, entry -> (GoatBotSuggestion, Double, Int)? in
            guard let score = scoreTriggerCandidate(query: q, primary: entry.name) else { return nil }
            return (entry.item, score, index)
        }.sorted { lhs, rhs in
            lhs.1 == rhs.1 ? lhs.2 < rhs.2 : lhs.1 > rhs.1
        }.map(\.0)
        let loweredQ = q.lowercased()
        let matchedSkills: [GoatBotSuggestion]
        if loweredQ == "skill" {
            matchedSkills = rankBotSkills(sources.skills, query: "", namesOnly: true)
        } else if loweredQ.hasPrefix("skill:") {
            let subQuery = String(q.dropFirst(6))
            matchedSkills = rankBotSkills(sources.skills, query: subQuery, namesOnly: true)
        } else if !q.isEmpty {
            matchedSkills = rankBotSkills(sources.skills, query: q, namesOnly: true)
        } else {
            matchedSkills = []
        }
        let combined = matchedCommands + matchedSkills
        return Array(combined.prefix(goatBotSuggestionLimit))
    case .pullRequest:
        return []
    }
}
