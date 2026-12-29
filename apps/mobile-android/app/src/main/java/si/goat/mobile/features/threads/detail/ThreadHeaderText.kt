package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

/** The top bar and its menu in the language of the app. The model names its entries in English and by id ([threadHeaderActions]). */
@Composable
internal fun ThreadHeaderAction.localized(liveTerminals: Int): ThreadHeaderAction = when (id) {
    "return-to-chat" -> stringResource(R.string.b34_return_to_chat)
    "side-chat-finish" -> stringResource(R.string.secondary_ux_side_chat_finish_a11y)
    "files" -> stringResource(if (selected) R.string.b34_close_files else R.string.b34_open_files)
    "terminal" -> if (liveTerminals > 0) stringResource(R.string.b34_open_terminal_running, liveTerminals) else stringResource(R.string.palette_open_terminal)
    "git" -> stringResource(R.string.b34_open_git)
    "merge-back" -> stringResource(R.string.b34_merge_back)
    else -> null
}?.let { copy(accessibilityLabel = it) } ?: this

@Composable
internal fun ThreadActionsMenuItem.localized(scripts: List<ThreadProjectScript>, resume: ThreadResumeTarget?): ThreadActionsMenuItem = when (id) {
    "board" -> stringResource(R.string.w11f_board_title)
    "copy-thread" -> stringResource(R.string.w11f_mount_copy_thread)
    "find-in-thread" -> stringResource(R.string.w11f_find_in_thread)
    "search-history" -> stringResource(R.string.w11f_find_search_history)
    OPEN_BROWSER_ITEM_ID -> stringResource(R.string.b25_open_browser)
    "side-chat-open" -> stringResource(R.string.w11f_mount_open_side_chat)
    "side-chat-new" -> stringResource(R.string.side_chats_new)
    "side-chat-back" -> stringResource(R.string.b34_back_to_main)
    "side-chat-archive" -> stringResource(R.string.b34_archive_side_chat)
    "side-chat-delete" -> stringResource(R.string.secondary_ux_side_chat_delete_menu)
    "input-history" -> stringResource(R.string.w11f_mount_computer_use_history)
    "bot-follow" -> stringResource(R.string.b34_ask_follow)
    "bot-stop-following" -> stringResource(R.string.bot_home_stop_following)
    "restore-workspace" -> stringResource(R.string.b34_restore_workspace)
    "goal-pause" -> stringResource(R.string.b34_goal_pause)
    "goal-resume" -> stringResource(R.string.b34_goal_resume)
    "goal-clear" -> stringResource(R.string.b26_goal_clear)
    "resume-queue" -> stringResource(if (resume == null || resume == ThreadResumeTarget.QUEUE) R.string.b34_resume_queue else R.string.b34_resume_run)
    else -> scripts.firstOrNull { "project-script:${it.id}" == id }?.let { stringResource(R.string.b34_run_script, it.label) }
}?.let { copy(title = it) } ?: this

/** The names the app gives a thread itself: a side chat, and a new thread without a title. */
@Composable
internal fun localizedHeaderTitle(title: String, chrome: ThreadChromeSnapshot): String = when {
    chrome.sideChat is ThreadSideChatRole.SideChat -> stringResource(R.string.b34_side_chat)
    chrome.isDraft && title == threadHeaderTitle("", chrome) -> stringResource(R.string.action_new_thread)
    else -> title
}
