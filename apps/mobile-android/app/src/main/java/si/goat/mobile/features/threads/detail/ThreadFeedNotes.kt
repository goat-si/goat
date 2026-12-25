package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.threads.OutboxMessageItem

/** Where the thread's earlier pages stand. */
enum class ThreadOlderHistory { IDLE, LOADING, FAILED }

/** The top of the feed while an earlier page loads, or after it could not. */
@Composable
internal fun ThreadOlderHistoryRow(state: ThreadOlderHistory, onRetry: () -> Unit) {
    if (state == ThreadOlderHistory.IDLE) return
    Row(
        modifier = Modifier.fillMaxWidth().padding(vertical = 12.dp).testTag("thread_older_history"),
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (state == ThreadOlderHistory.LOADING) {
            CircularProgressIndicator(Modifier.size(14.dp), color = GoatTheme.colors.foregroundMuted, strokeWidth = 1.5.dp)
            NoticeText(stringResource(R.string.b22t_loading_earlier))
        } else {
            NoticeText(stringResource(R.string.b22t_loading_earlier_failed))
            GoatPillButton(text = stringResource(R.string.b22t_retry), onClick = onRetry)
        }
    }
}

/** Stands where messages are missing until they arrive. A thread offers to try again above its feed, a bot chat here. */
@Composable
internal fun ThreadHistoryGapRow(isStuck: Boolean = false, onRetry: (() -> Unit)? = null) {
    Row(
        modifier = Modifier.fillMaxWidth().padding(vertical = 12.dp).testTag("history_gap"),
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (isStuck) {
            NoticeText(stringResource(R.string.b22t_loading_earlier_failed))
            if (onRetry != null) GoatPillButton(text = stringResource(R.string.b22t_retry), onClick = onRetry)
        } else {
            CircularProgressIndicator(Modifier.size(14.dp), color = GoatTheme.colors.foregroundMuted, strokeWidth = 1.5.dp)
            NoticeText(stringResource(R.string.b33h_loading_between))
        }
    }
}

/** What a waiting message needs to say under its bubble: a refused steer, or a send nobody confirmed. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ThreadPendingMessageNotes(
    item: OutboxMessageItem,
    pending: ThreadPendingMessageActions?,
    coordinator: ThreadControlCoordinator?,
    onResend: (String) -> Unit,
    onDiscard: (String) -> Unit,
) {
    val refusal = coordinator?.steerRefusals?.collectAsStateWithLifecycle()?.value?.get(item.id)
    if (refusal != null) {
        Text(
            text = stringResource(R.string.b22t_steer_refused, refusal),
            style = PendingNoteStyle, color = GoatTheme.colors.danger,
            modifier = Modifier.fillMaxWidth().padding(horizontal = 2.dp).semantics { liveRegion = LiveRegionMode.Polite },
        )
    }
    if (!isDeliveryUnconfirmed(item)) return
    val notice = pending?.checks?.collectAsStateWithLifecycle()?.value?.get(item.id)
    Column(
        modifier = Modifier.fillMaxWidth().padding(end = 2.dp, bottom = 8.dp).testTag("thread_unconfirmed_message"),
        horizontalAlignment = Alignment.End,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Text(
            text = stringResource(when (notice) {
                ThreadPendingNotice.CHECKING -> R.string.b22t_unconfirmed_checking
                ThreadPendingNotice.NOT_FOUND -> R.string.b22t_unconfirmed_not_found
                ThreadPendingNotice.CHECK_FAILED -> R.string.b22t_unconfirmed_check_failed
                ThreadPendingNotice.ARRIVED -> R.string.b22t_unconfirmed_arrived
                null -> R.string.b22t_unconfirmed
            }),
            style = PendingNoteStyle, color = GoatTheme.colors.foregroundMuted,
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
        )
        val idle = notice != ThreadPendingNotice.CHECKING && notice != ThreadPendingNotice.ARRIVED
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (pending != null) GoatPillButton(stringResource(R.string.b22t_check), enabled = idle, onClick = { pending.check(item) })
            GoatPillButton(stringResource(R.string.b22t_resend), enabled = idle, onClick = { onResend(item.id) })
            GoatPillButton(stringResource(R.string.b22t_discard), enabled = idle, onClick = { onDiscard(item.id) })
        }
    }
}

/** Marks the work a steer interrupted (web `MessagesTimeline.tsx:1818-1848`). */
@Composable
internal fun ThreadCutOffBySteerRow() {
    Text(
        text = stringResource(R.string.b22t_cut_off_by_steer),
        style = PendingNoteStyle, color = GoatTheme.colors.foregroundMuted,
        modifier = Modifier.padding(horizontal = 4.dp, vertical = 4.dp),
    )
}

/** A thread that is loaded and has nothing to show says so. */
@Composable
internal fun BoxScope.ThreadFeedEmptyState(hidesRows: Boolean) {
    Text(
        stringResource(if (hidesRows) R.string.b26_feed_tools_hidden else R.string.b26_feed_empty),
        style = PendingBodyStyle, color = GoatTheme.colors.foregroundMuted, textAlign = TextAlign.Center,
        modifier = Modifier.align(Alignment.Center).padding(24.dp).testTag("thread_feed_empty"),
    )
}
