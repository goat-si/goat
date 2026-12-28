package si.goat.mobile.features.threads.agents

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.core.ffi.RustSkillSourceKind

/** The headings of the "/", "@", "$" and "#" menus. The menus are built and tested with the English names. */
private val HEADINGS = mapOf(
    MentionKind.BOT.sectionLabel to R.string.b27_bots,
    MentionKind.CAPABILITY.sectionLabel to R.string.b27_menu_capabilities,
    MentionKind.SKILL.sectionLabel to R.string.b27_menu_skills,
    MentionKind.APP.sectionLabel to R.string.b27_menu_apps,
    MentionKind.WINDOW.sectionLabel to R.string.skill_zones_windows,
    MentionKind.TAB.sectionLabel to R.string.skill_zones_open_tabs,
    MentionKind.THREAD.sectionLabel to R.string.threads_title,
    MentionKind.FILE.sectionLabel to R.string.b27_menu_files_and_folders,
    MentionKind.MODEL.sectionLabel to R.string.b27_menu_models,
    "Files" to R.string.files_title,
    "Machines" to R.string.fleet_machines,
    "Commands" to R.string.b27_menu_commands,
    "Categories" to R.string.b27_menu_categories,
    "Mentions" to R.string.b27_menu_mentions,
    "Pull requests" to R.string.b23_page_pull_requests,
    ComposerSkillZones.AVAILABLE_SECTION to R.string.skill_zones_available,
    ComposerSkillZones.OTHER_SECTION to R.string.skill_zones_other,
    "Recent" to R.string.skill_zones_recent,
    "Tabs" to R.string.skill_zones_tabs,
    "Reference an open browser tab" to R.string.skill_zones_tabs_hint,
)

/** [title] in the phone's language. A heading that names one thing, such as "PR #12", stays as it is. */
@Composable
internal fun composerMenuHeading(title: String): String = HEADINGS[title]?.let { stringResource(it) } ?: title

/** What the end of a skill row says: the plugin, the harness or the source, and in how many other places the skill is. */
@Composable
internal fun skillBadgeText(badge: SkillRowBadge): String {
    val name = badge.name ?: when (badge.source) {
        RustSkillSourceKind.BUILT_IN -> stringResource(R.string.skill_zones_built_in)
        RustSkillSourceKind.WORKSPACE -> stringResource(R.string.skill_zones_project)
        RustSkillSourceKind.GOAT -> "GOAT"
        RustSkillSourceKind.AGENTS, RustSkillSourceKind.HARNESS -> stringResource(R.string.skill_zones_global)
    }
    return if (badge.alsoInCount > 0) "$name +${badge.alsoInCount}" else name
}

/** [skillBadgeText] for a screen reader, which cannot make sense of "+2". */
@Composable
internal fun skillBadgeSpoken(badge: SkillRowBadge): String {
    val name = skillBadgeText(badge.copy(alsoInCount = 0))
    return if (badge.alsoInCount > 0) "$name, " + stringResource(R.string.skill_zones_also_in, badge.alsoInCount) else name
}
