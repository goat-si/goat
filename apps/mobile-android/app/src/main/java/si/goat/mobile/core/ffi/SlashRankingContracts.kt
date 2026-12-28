package si.goat.mobile.core.ffi

/** A command of the `/` menu, as the ranking sees it. */
data class RustSlashCommand(val name: String, val description: String)

/** The rows to show. Commands are places in the input. Skills come after them, zone by zone. */
data class RustSlashMenuRanking(val commands: List<Int>, val skills: List<RustRankedSkill>)

/** Kotlin side of slash_ranking.rs. DirectSlashRankingUniFfi in src/uniffiDirect calls the Rust library, the one in src/uniffiStub stands in for it. */
interface SlashRankingFfi {
    fun rankSlashMenu(query: String, commands: List<RustSlashCommand>, skills: List<RustSkillInput>, context: RustSkillContext): RustSlashMenuRanking
}
