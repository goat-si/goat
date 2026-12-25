package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiProviderSlashCommandInput
import expo.modules.goatpenrs.core.FfiSlashSkillInput
import expo.modules.goatpenrs.core.composerRankSlashMenu

/** slash_ranking.rs through the generated bindings. */
internal object DirectSlashRankingUniFfi : SlashRankingFfi {
    override fun rankSlashMenu(query: String, commands: List<RustSlashCommand>, skills: List<RustSlashSkill>): RustSlashMenuRanking =
        composerRankSlashMenu(
            query,
            commands.map { FfiProviderSlashCommandInput(it.name, it.description) },
            skills.map { FfiSlashSkillInput(it.name, it.displayName, it.description, it.aliases) },
        ).let { order -> RustSlashMenuRanking(order.commands.map { it.toInt() }, order.skills.map { it.toInt() }) }
}
