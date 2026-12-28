#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for `skill_ranking.rs` and `mention_usage.rs` where the Rust core is not linked. The app never compiles this
// part. It has the generated names. `SkillRankingVectorTests` replays the vectors of the Rust tests.

struct FfiMentionUsage: Sendable, Equatable, Hashable { var id: String; var pickedAtMs: [Int64] }
struct FfiSkillRankInput: Sendable, Equatable, Hashable {
    var name: String
    var displayName: String?
    var description: String
    var aliases: [String]
    var path: String
    var scope, source, harnessId: String?
    var alsoIn, alsoInHarnesses: [String]
    var pluginName, providerDriver: String?
    var enabled, userInvocable: Bool?
}
struct FfiSkillRankContext: Sendable, Equatable, Hashable { var providerDriver: String?; var usage: [FfiMentionUsage]; var nowMs: Int64 }
enum FfiSkillZone: Sendable, Equatable, Hashable { case available, other }
enum FfiSkillSourceKind: Int, Sendable, Equatable, Hashable { case workspace, goat, agents, harness, builtIn }
struct FfiRankedSkill: Sendable, Equatable, Hashable {
    var index: UInt32
    var id: String
    var zone: FfiSkillZone
    var source: FfiSkillSourceKind
    var harnessId, badge: String?
    var alsoInCount: UInt32
    var score: Double
}

func composerRankSkillMenu(query: String, skills: [FfiSkillRankInput], context: FfiSkillRankContext) -> [FfiRankedSkill] {
    typealias Rules = SkillRankingStandIn
    let active = Rules.harness(context.providerDriver)
    let typed = query.trimmingCharacters(in: .whitespacesAndNewlines).drop { $0 == "/" }.lowercased()
        .split(whereSeparator: \.isWhitespace).joined(separator: " ")
    let shown = Rules.merge(skills, active: active).filter(\.isShown)
    var rows: [Rules.Row]
    if typed.isEmpty {
        rows = shown.map { Rules.Row(entry: $0, score: 0.5, isByName: true) }
    } else {
        rows = shown.compactMap { Rules.match($0, typed) }.filter { $0.entry.isHere(active) || ($0.isByName && $0.score >= Rules.cleanMatch) }
        if rows.contains(where: { $0.isByName && $0.score >= Rules.cleanMatch && $0.entry.isHere(active) }) {
            rows = rows.filter { $0.isByName && $0.score > 0.5 }
        }
    }
    let frecency = Dictionary(context.usage.map { ($0.id, Rules.frecency($0, now: context.nowMs)) }, uniquingKeysWith: { _, last in last })
    rows.sort { a, b in
        let x = a.entry, y = b.entry
        if x.isHere(active) != y.isHere(active) { return x.isHere(active) }
        if typed.isEmpty {
            if x.tier != y.tier { return x.tier < y.tier }
            if x.origin.harness != y.origin.harness { return Rules.precedes(x.origin.harness ?? "", y.origin.harness ?? "") }
        } else {
            if a.isByName != b.isByName { return a.isByName }
            if a.score != b.score { return a.score > b.score }
            if x.tier != y.tier { return x.tier < y.tier }
        }
        let used = (frecency[x.id] ?? 0, frecency[y.id] ?? 0)
        if used.0 != used.1 { return used.0 > used.1 }
        if x.origin.kind != y.origin.kind { return x.origin.kind.rawValue < y.origin.kind.rawValue }
        let labels = (x.label.lowercased(), y.label.lowercased())
        if labels.0 != labels.1 { return Rules.precedes(labels.0, labels.1) }
        if x.origin.harness != y.origin.harness { return Rules.precedes(x.origin.harness ?? "", y.origin.harness ?? "") }
        return x.index < y.index
    }
    return [true, false].flatMap { here in rows.filter { $0.entry.isHere(active) == here }.prefix(50) }.map { row in
        let entry = row.entry, plugin = entry.skill.pluginName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return FfiRankedSkill(
            index: UInt32(entry.index), id: entry.id, zone: entry.isHere(active) ? .available : .other, source: entry.origin.kind,
            harnessId: entry.origin.harness, badge: plugin.isEmpty ? entry.origin.harness.map { Rules.labels[$0] ?? $0 } : plugin,
            alsoInCount: UInt32(entry.places.count - 1), score: row.score
        )
    }
}

func composerRankRecentMentions(usage: [FfiMentionUsage], nowMs: Int64) -> [String] {
    usage.compactMap { entry -> (Double, Int64, String)? in
        guard let last = entry.pickedAtMs.max(), nowMs - last <= SkillRankingStandIn.maxAgeMs else { return nil }
        return (SkillRankingStandIn.frecency(entry, now: nowMs), last, entry.id)
    }.sorted { a, b in a.0 != b.0 ? a.0 > b.0 : a.1 != b.1 ? a.1 > b.1 : SkillRankingStandIn.precedes(a.2, b.2) }.map(\.2)
}

func composerRecordMentionPick(usage: [FfiMentionUsage], id: String, nowMs: Int64) -> [FfiMentionUsage] {
    func isFresh(_ at: Int64) -> Bool { nowMs - at <= SkillRankingStandIn.maxAgeMs }
    var kept = usage.filter { $0.id != id && $0.pickedAtMs.contains(where: isFresh) }
    if !id.isEmpty {
        let picks = usage.filter { $0.id == id }.flatMap { $0.pickedAtMs.filter(isFresh) } + [nowMs]
        kept.append(FfiMentionUsage(id: id, pickedAtMs: picks.suffix(24)))
    }
    return kept.suffix(400)
}

private enum SkillRankingStandIn {
    static let cleanMatch = 0.69
    static let maxAgeMs: Int64 = 180 * 86_400_000
    static let labels = [
        "antigravity": "Antigravity", "claude": "Claude", "codex": "Codex", "cursor": "Cursor", "grok": "Grok",
        "opencode": "OpenCode", "pi": "Pi", "muse": "Muse Code",
    ]

    struct Origin { var kind: FfiSkillSourceKind; var harness: String? }
    struct Row { let entry: Entry; let score: Double; let isByName: Bool }

    struct Entry {
        let index: Int
        let skill: FfiSkillRankInput
        let name: String
        var origin: Origin
        var places: [String]

        var label: String {
            let shown = skill.displayName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            return shown.isEmpty ? name : shown
        }
        var isShown: Bool { skill.enabled != false && skill.userInvocable != false }
        var id: String {
            "skill:" + place(origin).replacingOccurrences(of: "%", with: "%25").replacingOccurrences(of: "/", with: "%2F") + "/" + name.lowercased()
        }
        var file: String {
            var path = skill.path.trimmingCharacters(in: .whitespacesAndNewlines).replacingOccurrences(of: "\\", with: "/").lowercased()
            while path.hasSuffix("/skill.md") { path.removeLast(9) }
            while path.hasSuffix("/") { path.removeLast() }
            return path
        }
        var tier: Int { origin.kind == .harness ? 1 : origin.kind == .builtIn ? 2 : 0 }
        func isHere(_ active: String?) -> Bool { origin.kind != .harness || origin.harness == active }
    }

    /// The order of Rust strings.
    static func precedes(_ a: String, _ b: String) -> Bool { a.unicodeScalars.lexicographicallyPrecedes(b.unicodeScalars) }

    static func harness(_ raw: String?) -> String? {
        let id = raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        return switch id {
        case "": nil
        case "claudeagent", "claude-code", "claude_code": "claude"
        case "gemini": "antigravity"
        default: id.unicodeScalars.count <= 64 ? id : nil
        }
    }

    static func origin(_ raw: String?) -> Origin? {
        let word = raw?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return switch word {
        case "workspace", "repo", "repository", "project", "local": Origin(kind: .workspace)
        case "goat": Origin(kind: .goat)
        case "builtin", "built_in", "built-in": Origin(kind: .builtIn)
        case "agents": Origin(kind: .agents)
        case "antigravity", "codex", "claude": Origin(kind: .harness, harness: word)
        default: nil
        }
    }

    static func place(_ origin: Origin) -> String {
        switch origin.kind {
        case .workspace: "@workspace"
        case .goat: "@goat"
        case .builtIn: "@builtin"
        case .agents, .harness: origin.harness ?? "@agents"
        }
    }

    static func read(_ index: Int, _ skill: FfiSkillRankInput, active: String?) -> Entry? {
        let name = skill.name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return nil }
        let said = origin(skill.source) ?? origin(skill.scope)
        var own = said ?? Origin(kind: .agents)
        if skill.providerDriver != nil, name.lowercased().hasPrefix("goat:"), own.kind != .goat { return nil }
        if own.kind == .agents || own.kind == .harness {
            let named = harness(skill.harnessId) ?? own.harness ?? (said == nil ? harness(skill.providerDriver) : nil)
            own = Origin(kind: named == nil ? .agents : .harness, harness: named)
        }
        let others = skill.alsoIn.compactMap(origin) + skill.alsoInHarnesses.compactMap(harness).map { Origin(kind: .harness, harness: $0) }
        var places = [place(own)]
        for other in others.map(place) where !places.contains(other) { places.append(other) }
        if own.kind == .harness, own.harness != active {
            let reachable = others.filter { $0.kind != .harness || ($0.harness != nil && $0.harness == active) }
            func rank(_ origin: Origin) -> (Int, Int) { (origin.kind == .harness ? 0 : 1, origin.kind.rawValue) }
            if let first = reachable.min(by: { rank($0) < rank($1) }) { own = first }
        }
        return Entry(index: index, skill: skill, name: name, origin: own, places: places)
    }

    static func merge(_ skills: [FfiSkillRankInput], active: String?) -> [Entry] {
        var merged: [Entry] = [], byID: [String: Int] = [:], byFile: [String: Int] = [:]
        for (index, skill) in skills.enumerated() {
            guard let entry = read(index, skill, active: active) else { continue }
            let file = entry.file, fileKey = file + "\n" + entry.name.lowercased()
            let sameFile = file.isEmpty ? nil : byFile[fileKey].flatMap { merged[$0].isShown || merged[$0].skill.providerDriver == nil ? $0 : nil }
            guard let at = byID[entry.id] ?? sameFile else {
                byID[entry.id] = merged.count
                if !file.isEmpty, byFile[fileKey] == nil { byFile[fileKey] = merged.count }
                merged.append(entry)
                continue
            }
            for place in entry.places where !merged[at].places.contains(place) { merged[at].places.append(place) }
            if entry.isHere(active), !merged[at].isHere(active) {
                merged[at].origin = entry.origin
                if byID[merged[at].id] == nil { byID[merged[at].id] = at }
            }
        }
        return merged
    }

    static func match(_ entry: Entry, _ query: String) -> Row? {
        var aliases = entry.skill.aliases
        if entry.label != entry.name { aliases.append(entry.name) }
        if entry.name.hasPrefix("goat:") { aliases.append(String(entry.name.dropFirst(5))) }
        if let plugin = entry.skill.pluginName { aliases.append(plugin) }
        if let score = scoreTriggerCandidate(query: query, primary: entry.label, aliases: aliases) { return Row(entry: entry, score: score, isByName: true) }
        guard !entry.skill.description.isEmpty else { return nil }
        return scoreTriggerCandidate(query: query, primary: entry.label, aliases: aliases, secondary: [(entry.skill.description, 0.45)])
            .map { Row(entry: entry, score: $0, isByName: false) }
    }

    static func frecency(_ usage: FfiMentionUsage, now: Int64) -> Double {
        let halfLife: Double = switch usage.id.prefix(while: { $0 != ":" }) {
        case "window", "tab": 1
        case "thread": 3
        case "app": 7
        case "file", "model": 14
        default: 30
        }
        let sum = usage.pickedAtMs.reduce(0.0) { $0 + exp2(-(Double(max(now - $1, 0)) / 86_400_000) / halfLife) }
        return min(log2(1 + sum) / log2(9), 1)
    }
}
#endif
