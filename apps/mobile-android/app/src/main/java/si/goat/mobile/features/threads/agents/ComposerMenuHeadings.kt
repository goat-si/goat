package si.goat.mobile.features.threads.agents

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

/** The headings of the "/", "@", "$" and "#" menus. The menus are built and tested with the English names. */
private val HEADINGS = mapOf(
    MentionKind.BOT.sectionLabel to R.string.b27_bots,
    MentionKind.CAPABILITY.sectionLabel to R.string.b27_menu_capabilities,
    MentionKind.SKILL.sectionLabel to R.string.b27_menu_skills,
    MentionKind.APP.sectionLabel to R.string.b27_menu_apps,
    MentionKind.THREAD.sectionLabel to R.string.threads_title,
    MentionKind.FILE.sectionLabel to R.string.b27_menu_files_and_folders,
    MentionKind.MODEL.sectionLabel to R.string.b27_menu_models,
    "Files" to R.string.files_title,
    "Machines" to R.string.fleet_machines,
    "Commands" to R.string.b27_menu_commands,
    "Categories" to R.string.b27_menu_categories,
    "Mentions" to R.string.b27_menu_mentions,
    "Pull requests" to R.string.b23_page_pull_requests,
)

/** [title] in the phone's language. A heading that names one thing, such as "PR #12", stays as it is. */
@Composable
internal fun composerMenuHeading(title: String): String = HEADINGS[title]?.let { stringResource(it) } ?: title
