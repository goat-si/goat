package si.goat.mobile.features.threads.agents

import java.util.Locale
import si.goat.mobile.core.ffi.DirectSkillRankingUniFfi
import si.goat.mobile.core.ffi.RustRankedSkill
import si.goat.mobile.core.ffi.RustSkillContext
import si.goat.mobile.core.ffi.RustSkillInput
import si.goat.mobile.core.ffi.RustSkillSourceKind
import si.goat.mobile.core.ffi.RustSkillZone
import si.goat.mobile.features.settings.GlobalSkillEntry
import si.goat.mobile.features.usage.ParsedProviderSkill

/** What a skill row says about where the skill comes from. Without a [name] the row names the [source]. */
data class SkillRowBadge(val name: String?, val source: RustSkillSourceKind, val alsoInCount: Int)

/** The two zones of the skill menus. The rules are skill_ranking.rs; this only brings the lists together and makes the rows. */
object ComposerSkillZones {
    const val AVAILABLE_SECTION = "Available in this thread"
    const val OTHER_SECTION = "Other harnesses"
    private const val COMMANDS_SECTION = "Commands"

    /** The skills of a computer and of its providers. Those turned off stay in the list: they hide the copies of the providers. */
    fun candidates(global: List<GlobalSkillEntry>, provider: List<ParsedProviderSkill> = emptyList()): List<TriggerCandidate> =
        global.mapNotNull { candidate(it.toSkill(), it.builtIn) } + provider.mapNotNull { candidate(it.toSkill(), builtIn = false) }

    private fun candidate(skill: RustSkillInput, builtIn: Boolean): TriggerCandidate? {
        val name = skill.name.ifEmpty { return null }
        val place = skill.harnessId ?: skill.source ?: skill.providerDriver ?: skill.scope.orEmpty()
        return TriggerCandidate(
            id = "skill:$place/${name.lowercase(Locale.ROOT)}",
            kind = MentionKind.SKILL,
            title = name,
            description = skill.description.ifEmpty { if (builtIn) "Built-in skill" else null },
            insertText = "$$name ",
            sortKey = name.lowercase(Locale.ROOT),
            aliases = skill.aliases,
            skill = skill,
        )
    }

    fun ranked(query: String, skills: List<TriggerCandidate>, place: RustSkillContext): List<RustRankedSkill> =
        DirectSkillRankingUniFfi.rankSkillMenu(query, skills.map(::inputOf), place)

    /** The sections of `$` and `@skill:`. */
    fun sections(query: String, skills: List<TriggerCandidate>, place: RustSkillContext): List<TriggerMenuSection> =
        zones(ranked(query, skills, place), skills, AVAILABLE_SECTION) { it.title }

    /** The `/` menu. The skills of this thread follow the commands under their heading. */
    fun slashSections(commands: List<TriggerMenuRow>, ranked: List<RustRankedSkill>, skills: List<TriggerCandidate>): List<TriggerMenuSection> {
        val (here, other) = zones(ranked, skills, COMMANDS_SECTION) { "/skill:" + nameOf(it) }.partition { it.label == COMMANDS_SECTION }
        val rows = commands + here.flatMap { it.rows }
        return listOfNotNull(TriggerMenuSection(COMMANDS_SECTION, rows).takeIf { rows.isNotEmpty() }) + other
    }

    private fun zones(
        ranked: List<RustRankedSkill>, skills: List<TriggerCandidate>, here: String, title: (TriggerCandidate) -> String,
    ): List<TriggerMenuSection> {
        val (available, other) = ranked.partition { it.zone == RustSkillZone.AVAILABLE }
        return listOf(here to available, OTHER_SECTION to other).mapNotNull { (label, rows) ->
            if (rows.isEmpty()) null else TriggerMenuSection(label, rows.map { row(it, skills[it.index], title) })
        }
    }

    private fun row(ranked: RustRankedSkill, skill: TriggerCandidate, title: (TriggerCandidate) -> String): TriggerMenuRow {
        val insert = skill.insertText.ifBlank { "$" + nameOf(skill) }
        return TriggerMenuRow(
            // A candidate without a skill behind it keeps the id it came with.
            id = if (skill.skill == null) skill.id else ranked.id,
            title = title(skill),
            description = skill.description,
            insertText = if (insert.endsWith(" ")) insert else "$insert ",
            badge = skill.skill?.let { SkillRowBadge(ranked.badge, ranked.source, ranked.alsoInCount) },
        )
    }

    fun inputOf(skill: TriggerCandidate): RustSkillInput =
        skill.skill ?: RustSkillInput(name = nameOf(skill), description = skill.description.orEmpty(), aliases = skill.aliases)

    private fun nameOf(skill: TriggerCandidate): String = skill.title.removePrefix("/skill:").removePrefix("$").trim()

    private fun GlobalSkillEntry.toSkill() = RustSkillInput(
        name = slug?.trim()?.ifEmpty { null } ?: name.trim(),
        displayName = displayName,
        description = description?.trim().orEmpty(),
        aliases = aliases,
        path = path.orEmpty(),
        scope = scope ?: if (builtIn) "builtin" else null,
        source = source,
        harnessId = harnessId,
        alsoIn = alsoIn,
        alsoInHarnesses = alsoInHarnesses,
        pluginName = pluginName,
        enabled = enabled,
        userInvocable = userInvocable,
    )

    private fun ParsedProviderSkill.toSkill() = RustSkillInput(
        name = name.trim(),
        displayName = displayName,
        description = description.trim(),
        aliases = aliases,
        path = path,
        scope = scope,
        source = source,
        harnessId = harnessId,
        alsoIn = alsoIn,
        alsoInHarnesses = alsoInHarnesses,
        pluginName = pluginName,
        providerDriver = providerDriver,
        enabled = enabled,
        userInvocable = userInvocable,
    )
}
