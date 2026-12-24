package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

internal data class GoatBotVisibleWork(val tasks: List<GoatBotWorkTask>, val hiddenCount: Int)

/** Which work rows Home draws (iOS GoatBotHomeWorkFoldState.swift). A fleet runs dozens of tasks at once. */
internal object GoatBotWorkFold {
    /** Running and waiting rows shown before Show more. */
    const val ACTIVE_LIMIT: Int = 6

    /** Waiting rows a long running list never pushes behind Show more. */
    const val RESERVED_WAITING: Int = 3

    /** Rows each Show more adds. */
    const val REVEAL_STEP: Int = 20

    /** [partition] holds every finished row. [revealLimit] is null while the list is collapsed. */
    fun visible(partition: GoatBotWorkPartition, revealLimit: Int?): GoatBotVisibleWork {
        val running = partition.running
        val waiting = partition.waiting
        val finished = partition.visibleFinished
        val activeLimit = maxOf(revealLimit ?: ACTIVE_LIMIT, ACTIVE_LIMIT)
        val waitingCount = minOf(waiting.size, maxOf(activeLimit - running.size, RESERVED_WAITING))
        val runningCount = minOf(running.size, activeLimit - waitingCount)
        val collapsedFinished = GoatBotHomeWorkLogic.COLLAPSED_FINISHED_LIMIT
        val finishedLimit = if (revealLimit == null) collapsedFinished else maxOf(activeLimit - runningCount - waitingCount, collapsedFinished)
        val shown = running.take(runningCount) + waiting.take(waitingCount) + finished.take(finishedLimit)
        return GoatBotVisibleWork(shown, running.size + waiting.size + finished.size - shown.size)
    }
}

/** Show more with the number of hidden rows, and Show less once the list is open. */
@Composable
internal fun GoatBotWorkFoldFooter(hiddenCount: Int, expanded: Boolean, onShowMore: () -> Unit, onShowLess: () -> Unit) {
    if (hiddenCount > 0) FoldButton(stringResource(R.string.b22_bot_show_more, hiddenCount), onShowMore)
    if (expanded) FoldButton(stringResource(R.string.b22_bot_summary_less), onShowLess)
}

@Composable
private fun FoldButton(label: String, onClick: () -> Unit) {
    Box(
        Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Text(label, style = MaterialTheme.typography.labelLarge, color = GoatTheme.colors.foreground)
    }
}

/** The row with its state and kind in the app's language. A label the host wrote itself stays as it is. */
@Composable
internal fun GoatBotWorkTask.localized(): GoatBotWorkTask {
    val label = when (state) {
        null -> return this
        "working", "running" -> R.string.b22_bot_state_working
        "queued" -> R.string.b22_bot_state_queued
        "waiting_user", "waiting", "needs_you", "blocked" -> R.string.b22_bot_state_waiting
        "waiting_reset" -> R.string.b22_bot_state_reset
        "no_progress" -> R.string.b22_bot_state_stalled
        "done", "completed", "finished" -> R.string.b22_bot_state_done
        "failed" -> R.string.b22_bot_state_failed
        "cancelled", "stopped" -> R.string.b22_bot_state_stopped
        else -> if (done) R.string.b22_bot_state_done else R.string.b22_bot_state_working
    }
    return copy(statusLabel = stringResource(label))
}

@Composable
internal fun GoatBotWorkTask.localizedWords() = GoatBotTaskWords(
    unread = stringResource(R.string.bot_home_task_unread),
    pinned = stringResource(R.string.threads_pinned),
    kind = workKind?.localizedLabel(),
)

@Composable
internal fun GoatBotWorkKind.localizedLabel(): String =
    stringResource(if (this == GoatBotWorkKind.CODING) R.string.b22_bot_kind_coding else R.string.b22_bot_kind_chore)

/** The suggestion in the app's language. */
@Composable
internal fun GoatBotSuggestion.localized(botName: String, isMember: Boolean): GoatBotSuggestion = when (id) {
    GoatBotSuggestionId.PAIR_COMPUTER -> copy(
        title = stringResource(R.string.b22_bot_suggest_pair_title),
        body = stringResource(R.string.b22_bot_suggest_pair_body, botName),
        action = stringResource(R.string.b22_bot_suggest_pair_action),
    )
    GoatBotSuggestionId.NEW_ROUTINE -> copy(
        title = stringResource(R.string.b22_bot_suggest_routine_title),
        body = stringResource(R.string.b22_bot_suggest_routine_body, botName),
        action = stringResource(R.string.b22_bot_suggest_routine_action),
    )
    GoatBotSuggestionId.CUSTOMIZE -> copy(
        title = stringResource(R.string.b22_bot_suggest_custom_title, botName),
        body = stringResource(if (isMember) R.string.b22_bot_suggest_custom_member_body else R.string.b22_bot_suggest_custom_body),
        action = stringResource(if (isMember) R.string.b22_bot_suggest_edit_action else R.string.b22_bot_suggest_settings_action),
    )
}
