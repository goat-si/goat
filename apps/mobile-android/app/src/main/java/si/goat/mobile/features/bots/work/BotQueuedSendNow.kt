package si.goat.mobile.features.bots.work

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.BotPill
import si.goat.mobile.features.bots.chat.GoatBotAvailability
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotQueueCalls
import si.goat.mobile.features.bots.rememberBotText
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadCardStateStore
import si.goat.mobile.features.threads.ThreadControlOperationsClient

/** A message that starts right away must not flash this row (GoatBotQueuedSendNow.tsx QUEUED_SEND_NOW_GRACE_MS). */
private const val GRACE_MS = 1_500L

/**
 * Messages in the computer's queue. While the bot works they wait for the turn, and the first can go in now if the turn takes
 * it. Held in a paused queue, they start again with Send now. One that waits on this phone says so under itself.
 */
@Composable
internal fun BotQueuedSendNow(snapshot: GoatBotFullSnapshot?) {
    val environmentId = snapshot?.environmentId ?: return
    val threadId = snapshot.activeThreadId?.takeIf { it.isNotBlank() } ?: return
    val controls = LocalRichContentScope.current?.host as? ThreadControlOperationsClient ?: return
    val scopedThread = HostScopedThreadId.format(environmentId, threadId)
    val flow = remember(scopedThread) { ServerQueueAndHoldStore.observe(scopedThread) }
    val queue by flow.collectAsStateWithLifecycle()
    val cardFlow = remember(scopedThread) { ThreadCardStateStore.observe(scopedThread) }
    val card by cardFlow.collectAsStateWithLifecycle()
    val ready = snapshot.isOnline && snapshot.refusedBy == null && snapshot.availability == GoatBotAvailability.READY
    // Child reports and board wakes wait here too; only the person's own messages count and can go in now.
    val own = remember(queue.queuedInputs) { queue.queuedInputs.filterNot { it.isInternalDelivery } }
    val first = own.firstOrNull()?.takeIf { ready }
    val running = !snapshot.activeRunId.isNullOrBlank()
    // The row can leave before the host answers, so its scope lives as long as the chat does.
    val scope = rememberCoroutineScope()
    val held = first != null && queue.startingInputIds.isEmpty() && !running
    var waited by remember(scopedThread) { mutableStateOf(false) }
    var sending by remember(scopedThread) { mutableStateOf(false) }
    var failure by remember(scopedThread) { mutableStateOf<String?>(null) }
    LaunchedEffect(scopedThread, held) {
        waited = false
        failure = null
        if (held) {
            delay(GRACE_MS)
            waited = true
        }
    }
    if (first == null || !(running || (held && waited))) return
    val text = rememberBotText()
    val act = { call: suspend () -> CoreActionResult ->
        sending = true
        failure = null
        scope.launch {
            try {
                failure = GoatBotQueueCalls.failure(call())
            } finally {
                sending = false
            }
        }
        Unit
    }
    if (running) {
        val steers = card.canPromoteToSteer != false && card.runStop == null && first.canSteerNow
        val steer: @Composable () -> Unit = {
            BotPill(
                label = stringResource(R.string.b22_bot_steer),
                onClick = { act { controls.promoteQueuedToSteer(scopedThread, first.id) } },
                about = first.text,
                enabled = !sending,
            )
        }
        QueueRow(stringResource(R.string.b22_bot_queued_waiting, own.size), failure, steer.takeIf { steers })
    } else {
        QueueRow(
            message = if (failure != null) {
                text.of("Could not send the queued message", "대기 중인 메시지를 보내지 못했어요")
            } else {
                text.of("Waiting in the queue", "대기열에서 기다리는 중")
            },
            failure = failure,
        ) {
            BotPill(
                label = text.of("Send now", "지금 보내기"),
                onClick = { act { controls.resumeQueue(scopedThread, queue.queueRevision) } },
                about = text.of("The queue resumes from the first message", "대기열은 첫 메시지부터 다시 보내요"),
                enabled = !sending,
            )
        }
    }
}

@Composable
private fun QueueRow(message: String, failure: String? = null, action: (@Composable () -> Unit)? = null) {
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite }) {
            Text(message, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            failure?.takeIf { it.isNotBlank() }?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = colors.danger) }
        }
        action?.invoke()
    }
}
