#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for `slash_ranking.rs` where the Rust core is not linked. The app never compiles this part. It has the generated
// names. `SlashRankingVectorTests` replays the vectors of the Rust tests.

struct FfiProviderSlashCommandInput: Sendable, Equatable, Hashable { var name, description: String }
struct FfiSlashSkillInput: Sendable, Equatable, Hashable {
    var name: String
    var displayName: String?
    var description: String
    var aliases: [String]
}
struct FfiSlashMenuRanking: Sendable, Equatable, Hashable { var commands, skills: [UInt32] }

func composerRankSlashMenu(
    query: String, commands: [FfiProviderSlashCommandInput], skills: [FfiSlashSkillInput]
) -> FfiSlashMenuRanking {
    let typed = query.trimmingCharacters(in: .whitespacesAndNewlines).drop { $0 == "/" }.lowercased()
        .split(whereSeparator: \.isWhitespace).joined(separator: " ")
    func fields(_ description: String) -> [(String, Double)] { description.isEmpty ? [] : [(description, 0.45)] }

    let commandRows = commands.enumerated().compactMap { at, command -> (Double, Int)? in
        guard !typed.isEmpty else { return (0, at) }
        let secondary = typed.unicodeScalars.count >= 2 ? fields(command.description) : []
        return scoreTriggerCandidate(query: typed, primary: command.name, secondary: secondary).map { ($0, at) }
    }.sorted { $0.0 == $1.0 ? $0.1 < $1.1 : $0.0 > $1.0 }.map { UInt32($0.1) }

    var seen = Set<String>()
    let named = skills.enumerated().filter { _, skill in
        let key = skill.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return !key.isEmpty && seen.insert(key).inserted
    }
    let wanted = typed == "skill" ? "" : typed.hasPrefix("skill:")
        ? String(typed.dropFirst(6)).trimmingCharacters(in: .whitespacesAndNewlines) : typed
    guard !wanted.isEmpty else { return FfiSlashMenuRanking(commands: commandRows, skills: named.map { UInt32($0.offset) }) }
    var order = named.compactMap { at, skill -> (Double, String, Int)? in
        let shown = skill.displayName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let primary = shown.isEmpty ? skill.name : shown
        var aliases = skill.aliases + (primary == skill.name ? [] : [skill.name])
        if skill.name.hasPrefix("goat:") { aliases.append(String(skill.name.dropFirst(5))) }
        return scoreTriggerCandidate(query: wanted, primary: primary, aliases: aliases, secondary: fields(skill.description))
            .map { ($0, skill.name.trimmingCharacters(in: .whitespacesAndNewlines), at) }
    }.sorted { $0.0 == $1.0 ? $0.1.unicodeScalars.lexicographicallyPrecedes($1.1.unicodeScalars) : $0.0 > $1.0 }.map { UInt32($0.2) }
    if "skill".hasPrefix(typed) { order += named.map { UInt32($0.offset) }.filter { !order.contains($0) } }
    return FfiSlashMenuRanking(commands: commandRows, skills: order)
}
#endif
