package si.goat.mobile.core.ffi

import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic

/** Stands in for slash_ranking.rs on a JVM without the Rust library. An app never contains it. SlashRankingVectorTest replays the vectors of the Rust tests. */
internal object DirectSlashRankingUniFfi : SlashRankingFfi {
    private const val DESCRIPTION_WEIGHT = 0.45
    private val whitespace = Regex("\\s+")

    override fun rankSlashMenu(
        query: String, commands: List<RustSlashCommand>, skills: List<RustSkillInput>, context: RustSkillContext,
    ): RustSlashMenuRanking {
        val typed = ComposerTriggerMenuLogic.foldSearchText(query.trim().trimStart('/')).replace(whitespace, " ").trim()
        return RustSlashMenuRanking(rankCommands(typed, commands), rankSkills(typed, skills, context))
    }

    private fun rankCommands(typed: String, commands: List<RustSlashCommand>): List<Int> {
        if (typed.isEmpty()) return commands.indices.toList()
        val searchesDescriptions = typed.codePointCount(0, typed.length) >= 2
        return commands.mapIndexedNotNull { at, command ->
            val secondary = if (searchesDescriptions && command.description.isNotEmpty()) listOf(command.description to DESCRIPTION_WEIGHT) else emptyList()
            DirectSharedRuleUniFfi.composerScore(typed, command.name, emptyList(), secondary)?.let { it to at }
        }.sortedWith(compareByDescending<Pair<Double, Int>> { it.first }.thenBy { it.second }).map { it.second }
    }

    private fun rankSkills(typed: String, skills: List<RustSkillInput>, context: RustSkillContext): List<RustRankedSkill> {
        val wanted = if (typed == "skill") "" else if (typed.startsWith("skill:")) typed.removePrefix("skill:").trim() else typed
        val (here, elsewhere) = DirectSkillRankingUniFfi.rankSkillMenu(wanted, skills, context).partition { it.zone == RustSkillZone.AVAILABLE }
        if (typed.isEmpty()) return here
        if (wanted.isEmpty() || !"skill".startsWith(typed)) return here + elsewhere
        val matched = (here + elsewhere).mapTo(HashSet()) { it.index }
        val others = DirectSkillRankingUniFfi.rankSkillMenu("", skills, context).filter { it.zone == RustSkillZone.AVAILABLE && it.index !in matched }
        return here + others + elsewhere
    }
}
