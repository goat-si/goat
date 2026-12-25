package si.goat.mobile.core.ffi

import java.util.Locale
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic

/** Stands in for slash_ranking.rs on a JVM without the Rust library. An app never contains it. SlashRankingVectorTest replays the vectors of the Rust tests. */
internal object DirectSlashRankingUniFfi : SlashRankingFfi {
    private const val DESCRIPTION_WEIGHT = 0.45
    private val whitespace = Regex("\\s+")

    override fun rankSlashMenu(query: String, commands: List<RustSlashCommand>, skills: List<RustSlashSkill>): RustSlashMenuRanking {
        val typed = ComposerTriggerMenuLogic.foldSearchText(query.trim().trimStart('/')).replace(whitespace, " ").trim()
        return RustSlashMenuRanking(rankCommands(typed, commands), rankSkills(typed, skills))
    }

    private fun rankCommands(typed: String, commands: List<RustSlashCommand>): List<Int> {
        if (typed.isEmpty()) return commands.indices.toList()
        val weight = if (typed.codePointCount(0, typed.length) >= 2) DESCRIPTION_WEIGHT else null
        return commands.mapIndexedNotNull { at, command -> score(typed, command.name, emptyList(), command.description, weight)?.let { it to at } }
            .sortedWith(compareByDescending<Pair<Double, Int>> { it.first }.thenBy { it.second }).map { it.second }
    }

    private fun rankSkills(typed: String, skills: List<RustSlashSkill>): List<Int> {
        val seen = HashSet<String>()
        val named = skills.indices.filter { at -> skills[at].name.trim().lowercase(Locale.ROOT).let { it.isNotEmpty() && seen.add(it) } }
        val wanted = if (typed == "skill") "" else if (typed.startsWith("skill:")) typed.removePrefix("skill:").trim() else typed
        if (wanted.isEmpty()) return named
        val matched = named.mapNotNull { at -> scoreSkill(wanted, skills[at])?.let { it to at } }
            .sortedWith(compareByDescending<Pair<Double, Int>> { it.first }.thenBy { skills[it.second].name.trim() }).map { it.second }
        return if ("skill".startsWith(typed)) matched + (named - matched.toSet()) else matched
    }

    private fun scoreSkill(wanted: String, skill: RustSlashSkill): Double? {
        val primary = skill.displayName?.trim()?.takeIf { it.isNotEmpty() } ?: skill.name
        val aliases = skill.aliases + listOfNotNull(
            skill.name.takeIf { it != primary }, skill.name.takeIf { it.startsWith("goat:") }?.removePrefix("goat:"),
        )
        return score(wanted, primary, aliases, skill.description, DESCRIPTION_WEIGHT)
    }

    private fun score(typed: String, primary: String, aliases: List<String>, description: String, weight: Double?): Double? =
        DirectSharedRuleUniFfi.composerScore(typed, primary, aliases, if (weight == null || description.isEmpty()) emptyList() else listOf(description to weight))
}
