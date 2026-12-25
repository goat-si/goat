package si.goat.mobile.core.ffi

/** A command of the `/` menu, as the ranking sees it. */
data class RustSlashCommand(val name: String, val description: String)

/** A skill of the `/` menu, as the ranking sees it. */
data class RustSlashSkill(val name: String, val displayName: String?, val description: String, val aliases: List<String>)

/** The rows to show, as places in the input. Skills come after the commands. */
data class RustSlashMenuRanking(val commands: List<Int>, val skills: List<Int>)

/** Kotlin side of slash_ranking.rs. DirectSlashRankingUniFfi in src/uniffiDirect calls the Rust library, the one in src/uniffiStub stands in for it. */
interface SlashRankingFfi {
    fun rankSlashMenu(query: String, commands: List<RustSlashCommand>, skills: List<RustSlashSkill>): RustSlashMenuRanking
}
