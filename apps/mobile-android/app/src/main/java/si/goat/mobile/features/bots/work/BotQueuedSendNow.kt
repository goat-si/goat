package si.goat.mobile.features.bots.work

import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.BotPill
import si.goat.mobile.features.bots.chat.GoatBotAvailability
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.rememberBotText
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadControlOperationsClient

/** A message that starts right away must not flash this row (GoatBotQueuedSendNow.tsx QUEUED_SEND_NOW_GRACE_MS). */
private const val GRACE_MS = 1_500L

/** Messages held in the bot's paused queue while nothing runs. Send now resumes the queue from its first message. */
@Composable
internal fun BotQueuedSendNow(snapshot: GoatBotFullSnapshot?) {
    val environmentId = snapshot?.environmentId ?: return
    val threadId = snapshot.activeThreadId?.takeIf { it.isNotBlank() } ?: return
    val controls = LocalRichContentScope.current?.host as? ThreadControlOperationsClient ?: return
    val scopedThread = HostScopedThreadId.format(environmentId, threadId)
    val flow = remember(scopedThread) { ServerQueueAndHoldStore.observe(scopedThread) }
    val queue by flow.collectAsStateWithLifecycle()
    val ready = snapshot.isOnline && snapshot.refusedBy == null && snapshot.availability == GoatBotAvailability.READY
    // The row can leave before the host answers, so its scope lives as long as the chat does.
    val scope = rememberCoroutineScope()
    val held = ready && queue.queuedInputs.isNotEmpty() && queue.startingInputIds.isEmpty() && snapshot.activeRunId.isNullOrBlank()
    var waited by remember(scopedThread) { mutableStateOf(false) }
    var sending by remember(scopedThread) { mutableStateOf(false) }
    var failed by remember(scopedThread) { mutableStateOf(false) }
    LaunchedEffect(scopedThread, held) {
        waited = false
        failed = false
        if (held) {
            delay(GRACE_MS)
            waited = true
        }
    }
    if (!held || !waited) return
    val text = rememberBotText()
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Text(
            if (failed) {
                text.of("Could not send the queued message", "대기 중인 메시지를 보내지 못했어요")
            } else {
                text.of("Waiting in the queue", "대기열에서 기다리는 중")
            },
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            modifier = Modifier.weight(1f).semantics { liveRegion = LiveRegionMode.Polite },
        )
        BotPill(
            label = text.of("Send now", "지금 보내기"),
            onClick = {
                sending = true
                failed = false
                scope.launch {
                    try {
                        failed = controls.resumeQueue(scopedThread, queue.queueRevision) != CoreActionResult.Accepted
                    } finally {
                        sending = false
                    }
                }
            },
            about = text.of("The queue resumes from the first message", "대기열은 첫 메시지부터 다시 보내요"),
            enabled = !sending,
        )
    }
}
