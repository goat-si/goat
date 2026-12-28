package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiMentionUsage
import expo.modules.goatpenrs.core.FfiRankedSkill
import expo.modules.goatpenrs.core.FfiSkillRankContext
import expo.modules.goatpenrs.core.FfiSkillRankInput
import expo.modules.goatpenrs.core.FfiSkillSourceKind
import expo.modules.goatpenrs.core.FfiSkillZone
import expo.modules.goatpenrs.core.composerRankRecentMentions
import expo.modules.goatpenrs.core.composerRankSkillMenu
import expo.modules.goatpenrs.core.composerRecordMentionPick

/** skill_ranking.rs and mention_usage.rs through the generated bindings. */
internal object DirectSkillRankingUniFfi : SkillRankingFfi {
    override fun rankSkillMenu(query: String, skills: List<RustSkillInput>, context: RustSkillContext): List<RustRankedSkill> =
        composerRankSkillMenu(query, skills.map(RustSkillInput::toFfi), context.toFfi()).map { it.toRust() }

    override fun rankRecentMentions(usage: List<RustMentionUsage>, nowMs: Long): List<String> =
        composerRankRecentMentions(usage.map(RustMentionUsage::toFfi), nowMs)

    override fun recordMentionPick(usage: List<RustMentionUsage>, id: String, nowMs: Long): List<RustMentionUsage> =
        composerRecordMentionPick(usage.map(RustMentionUsage::toFfi), id, nowMs).map { RustMentionUsage(it.id, it.pickedAtMs) }
}

private fun RustMentionUsage.toFfi() = FfiMentionUsage(id, pickedAtMs)

internal fun RustSkillContext.toFfi() = FfiSkillRankContext(providerDriver, usage.map(RustMentionUsage::toFfi), nowMs)

internal fun RustSkillInput.toFfi() = FfiSkillRankInput(
    name = name,
    displayName = displayName,
    description = description,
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

internal fun FfiRankedSkill.toRust() = RustRankedSkill(
    index = index.toInt(),
    id = id,
    zone = when (zone) {
        FfiSkillZone.AVAILABLE -> RustSkillZone.AVAILABLE
        FfiSkillZone.OTHER -> RustSkillZone.OTHER
    },
    source = when (source) {
        FfiSkillSourceKind.WORKSPACE -> RustSkillSourceKind.WORKSPACE
        FfiSkillSourceKind.GOAT -> RustSkillSourceKind.GOAT
        FfiSkillSourceKind.AGENTS -> RustSkillSourceKind.AGENTS
        FfiSkillSourceKind.HARNESS -> RustSkillSourceKind.HARNESS
        FfiSkillSourceKind.BUILT_IN -> RustSkillSourceKind.BUILT_IN
    },
    harnessId = harnessId,
    badge = badge,
    alsoInCount = alsoInCount.toInt(),
    score = score,
)
