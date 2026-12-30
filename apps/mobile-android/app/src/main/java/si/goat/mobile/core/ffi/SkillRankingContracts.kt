package si.goat.mobile.core.ffi

/** One skill as a computer or a provider lists it. Skills of the computer's own inventory come before those of providers. */
data class RustSkillInput(
    val name: String,
    val displayName: String? = null,
    val description: String = "",
    val aliases: List<String> = emptyList(),
    val path: String = "",
    val scope: String? = null,
    val source: String? = null,
    val harnessId: String? = null,
    val alsoIn: List<String> = emptyList(),
    val alsoInHarnesses: List<String> = emptyList(),
    val pluginName: String? = null,
    /** The driver of the provider that lists the skill. Null for the computer's own inventory. */
    val providerDriver: String? = null,
    /** Null is a computer that does not say, which means true. */
    val enabled: Boolean? = null,
    val userInvocable: Boolean? = null,
)

/** The picks of one menu row. The id starts with its kind, as in `skill:` or `bot:`. */
data class RustMentionUsage(val id: String, val pickedAtMs: List<Long>)

/** Where the menu is, and what was picked in it before. */
data class RustSkillContext(val providerDriver: String? = null, val usage: List<RustMentionUsage> = emptyList(), val nowMs: Long = 0L)

enum class RustSkillZone { AVAILABLE, OTHER }

enum class RustSkillSourceKind { WORKSPACE, GOAT, AGENTS, HARNESS, BUILT_IN }

/** A row to show, with its place in the input. */
data class RustRankedSkill(
    val index: Int,
    val id: String,
    val zone: RustSkillZone,
    val source: RustSkillSourceKind,
    val harnessId: String?,
    /** The plugin, else the harness. Without one the app names the source. */
    val badge: String?,
    val alsoInCount: Int,
    val score: Double,
)

/** Kotlin side of skill_ranking.rs and mention_usage.rs. src/uniffiDirect calls the Rust library, src/uniffiStub stands in for it. */
interface SkillRankingFfi {
    fun rankSkillMenu(query: String, skills: List<RustSkillInput>, context: RustSkillContext): List<RustRankedSkill>
    fun rankRecentMentions(usage: List<RustMentionUsage>, nowMs: Long): List<String>
    fun recordMentionPick(usage: List<RustMentionUsage>, id: String, nowMs: Long): List<RustMentionUsage>
}

/** A command of the `/` menu, as the ranking sees it. */
data class RustSlashCommand(val name: String, val description: String)

/** The rows to show. Commands are places in the input. Skills come after them, zone by zone. */
data class RustSlashMenuRanking(val commands: List<Int>, val skills: List<RustRankedSkill>)

/** Kotlin side of slash_ranking.rs. DirectSlashRankingUniFfi in src/uniffiDirect calls the Rust library, the one in src/uniffiStub stands in for it. */
interface SlashRankingFfi {
    fun rankSlashMenu(query: String, commands: List<RustSlashCommand>, skills: List<RustSkillInput>, context: RustSkillContext): RustSlashMenuRanking
}
