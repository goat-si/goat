#if canImport(GoatClientCore)
import GoatClientCore
#else
import Foundation

// Stands in for `slash_ranking.rs` where the Rust core is not linked. The app never compiles this part. It has the generated
// names. `SlashRankingVectorTests` replays the vectors of the Rust tests.

struct FfiProviderSlashCommandInput: Sendable, Equatable, Hashable { var name, description: String }
struct FfiSlashMenuRanking: Sendable, Equatable, Hashable { var commands: [UInt32]; var skills: [FfiRankedSkill] }

func composerRankSlashMenu(
    query: String, commands: [FfiProviderSlashCommandInput], skills: [FfiSkillRankInput], context: FfiSkillRankContext
) -> FfiSlashMenuRanking {
    let typed = query.trimmingCharacters(in: .whitespacesAndNewlines).drop { $0 == "/" }.lowercased()
        .split(whereSeparator: \.isWhitespace).joined(separator: " ")
    let commandRows = commands.enumerated().compactMap { at, command -> (Double, Int)? in
        guard !typed.isEmpty else { return (0, at) }
        let searched = typed.unicodeScalars.count >= 2 && !command.description.isEmpty
        return scoreTriggerCandidate(query: typed, primary: command.name, secondary: searched ? [(command.description, 0.45)] : []).map { ($0, at) }
    }.sorted { $0.0 == $1.0 ? $0.1 < $1.1 : $0.0 > $1.0 }.map { UInt32($0.1) }

    let wanted = typed == "skill" ? "" : typed.hasPrefix("skill:")
        ? String(typed.dropFirst(6)).trimmingCharacters(in: .whitespacesAndNewlines) : typed
    var rows = composerRankSkillMenu(query: wanted, skills: skills, context: context)
    if typed.isEmpty {
        rows.removeAll { $0.zone == .other }
    } else if !wanted.isEmpty, "skill".hasPrefix(typed) {
        let matched = Set(rows.map(\.index))
        let others = composerRankSkillMenu(query: "", skills: skills, context: context).filter { $0.zone == .available && !matched.contains($0.index) }
        rows.insert(contentsOf: others, at: rows.firstIndex { $0.zone == .other } ?? rows.endIndex)
    }
    return FfiSlashMenuRanking(commands: commandRows, skills: rows)
}
#endif
