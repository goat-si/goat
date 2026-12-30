package si.goat.mobile.features.bots.chat

import android.animation.ValueAnimator
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * One running background task or child worker thread owned by GOAT Bot (RN `MobileBotActiveWork`,
 * `apps/mobile/src/features/goat-bot/mobileBotLiveStatus.ts`).
 */
data class GoatBotActiveWorkItem(
    val taskId: String,
    val title: String,
    val worker: GoatBotWorkThreadRef? = null,
) {
    val isSlack: Boolean
        get() = worker?.threadId?.startsWith("thr_slack_") == true
}

enum class GoatBotLivePhase { THINKING, WORKING, WRAPPING_UP }

sealed interface GoatBotLiveStatus {
    data class Phase(val phase: GoatBotLivePhase) : GoatBotLiveStatus
    data class Background(val count: Int) : GoatBotLiveStatus
}

/**
 * Pure resolver matching RN `deriveMobileBotLiveStatus` & `mobileBotActiveWork`
 * (`mobileBotLiveStatus.ts`): surfaces active background tasks / child worker threads even when
 * the bot's own chat turn is idle (`activeRunId == null`), while staying quiet when offline or
 * waiting on a person (pending approval or open question).
 */
object GoatBotLiveStatusResolver {
    fun activeWork(snapshot: GoatBotFullSnapshot?): List<GoatBotActiveWorkItem> {
        if (snapshot == null) return emptyList()
        val byKey = LinkedHashMap<String, GoatBotActiveWorkItem>()
        for (item in snapshot.activeWork) {
            val key = item.worker?.threadId?.takeIf { it.isNotBlank() } ?: item.taskId
            byKey[key] = item
        }
        for (task in snapshot.workTasks) {
            if (task.section != GoatBotWorkSection.RUNNING) continue
            val worker = task.ownThread ?: task.threads.firstOrNull()
            val key = worker?.threadId?.takeIf { it.isNotBlank() } ?: task.taskId
            if (key !in byKey) {
                byKey[key] = GoatBotActiveWorkItem(
                    taskId = task.taskId,
                    title = task.title,
                    worker = worker,
                )
            }
        }
        return byKey.values.toList()
    }

    fun waitsOnPerson(snapshot: GoatBotFullSnapshot, closedApprovalIds: Set<String>): Boolean =
        snapshot.turnsWaitingInChatCount > 0 || snapshot.entries.any { entry ->
            (entry is GoatBotEntry.Approval && entry.request.requestId !in closedApprovalIds) ||
                (entry is GoatBotEntry.Bot && entry.isQuestionOpen)
        }

    fun deriveStatus(state: GoatBotFullUiState): GoatBotLiveStatus? {
        val snap = state.snapshot ?: return null
        if (!snap.isOnline ||
            snap.refusedBy != null ||
            snap.availability == GoatBotAvailability.OFFLINE ||
            snap.availability == GoatBotAvailability.HOME_OFFLINE
        ) {
            return null
        }
        if (waitsOnPerson(snap, state.closedApprovalIds)) return null

        val hasStreaming = state.hasStreamingTail || state.extractStreamingEntry() != null
        val hasActiveRun = !snap.activeRunId.isNullOrBlank() || hasStreaming
        if (hasActiveRun) {
            if (hasStreaming) return GoatBotLiveStatus.Phase(GoatBotLivePhase.WRAPPING_UP)
            val hasRunningTool = snap.entries.any { it is GoatBotEntry.WorkLog && it.isRunning }
            return if (hasRunningTool) {
                GoatBotLiveStatus.Phase(GoatBotLivePhase.WORKING)
            } else {
                GoatBotLiveStatus.Phase(GoatBotLivePhase.THINKING)
            }
        }

        val running = activeWork(snap)
        if (running.isNotEmpty()) {
            return GoatBotLiveStatus.Background(running.size)
        }
        return null
    }
}

/**
 * Bare, calm live status footer + tappable Active Work pill above [GoatBotComposerBar]
 * (RN `MobileBotLiveStatusFooter.tsx` & `MobileBotActiveWorkPill.tsx`):
 * - Tapping 1 active task opens its worker thread directly (or falls back to Bot Work sheet if unreachable).
 * - Tapping 2+ active tasks opens the Bot Work / Home sheet.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun GoatBotLiveStatusFooter(
    state: GoatBotFullUiState,
    botName: String,
    canOpenThread: (environmentId: String, threadId: String) -> Boolean,
    onOpenThread: ((environmentId: String, threadId: String) -> Unit)?,
    onOpenWorkSheet: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val status = GoatBotLiveStatusResolver.deriveStatus(state) ?: return
    val activeWork = GoatBotLiveStatusResolver.activeWork(state.snapshot)
    val pill: (@Composable () -> Unit)? = if (activeWork.isNotEmpty()) {
        {
            GoatBotActiveWorkPill(
                items = activeWork,
                onClick = {
                    if (activeWork.size == 1) {
                        val worker = activeWork.single().worker
                        if (worker != null &&
                            onOpenThread != null &&
                            worker.environmentId.isNotBlank() &&
                            worker.threadId.isNotBlank() &&
                            canOpenThread(worker.environmentId, worker.threadId)
                        ) {
                            onOpenThread(worker.environmentId, worker.threadId)
                        } else {
                            onOpenWorkSheet()
                        }
                    } else {
                        onOpenWorkSheet()
                    }
                },
            )
        }
    } else {
        null
    }

    FlowRow(
        modifier = modifier
            .fillMaxWidth()
            .padding(horizontal = GoatLayout.ComposerScreenInset, vertical = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        if (status is GoatBotLiveStatus.Phase) {
            GoatBotLivePhaseLabel(phase = status.phase, botName = botName)
        }
        pill?.invoke()
    }
}

@Composable
private fun GoatBotLivePhaseLabel(phase: GoatBotLivePhase, botName: String) {
    val colors = GoatTheme.colors
    val label = when (phase) {
        GoatBotLivePhase.THINKING -> stringResource(R.string.bot_live_phase_thinking)
        GoatBotLivePhase.WORKING -> stringResource(R.string.bot_live_phase_working)
        GoatBotLivePhase.WRAPPING_UP -> stringResource(R.string.bot_live_phase_wrapping_up)
    }
    Row(
        modifier = Modifier
            .heightIn(min = 32.dp)
            .testTag("goat-bot-live-status")
            .semantics { contentDescription = "$botName: $label" }
            .padding(horizontal = 6.dp, vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        PulseOnlineDot(color = colors.foregroundMuted, sizeDp = 5)
        Text(
            text = label,
            style = MaterialTheme.typography.labelMedium,
            color = colors.foregroundMuted,
            maxLines = 1,
        )
    }
}

@Composable
internal fun GoatBotActiveWorkPill(
    items: List<GoatBotActiveWorkItem>,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val first = items.firstOrNull() ?: return
    val colors = GoatTheme.colors
    val untitled = stringResource(R.string.bot_active_work_untitled)
    val title = first.title.trim().ifEmpty { untitled }
    val count = items.size
    val label = if (count == 1) {
        stringResource(R.string.bot_active_work_single, title)
    } else {
        stringResource(R.string.bot_active_work_multiple, count, title, count - 1)
    }
    val a11y = if (count == 1) {
        stringResource(R.string.bot_active_work_open_single_a11y, title)
    } else {
        stringResource(R.string.bot_active_work_open_multiple_a11y, count)
    }

    Box(
        modifier = modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .testTag("goat-bot-active-work-pill")
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { contentDescription = a11y },
        contentAlignment = Alignment.CenterStart,
    ) {
        Surface(
            shape = CircleShape,
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                PulseOnlineDot(color = colors.statusOnline, sizeDp = 6)
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun PulseOnlineDot(color: androidx.compose.ui.graphics.Color, sizeDp: Int) {
    val lifecycleState by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val shouldAnimate = lifecycleState.isAtLeast(Lifecycle.State.RESUMED) &&
        ValueAnimator.areAnimatorsEnabled()
    var dimmed by remember { mutableStateOf(false) }
    LaunchedEffect(shouldAnimate) {
        if (!shouldAnimate) {
            dimmed = false
            return@LaunchedEffect
        }
        while (isActive) {
            delay(1_000L)
            dimmed = !dimmed
        }
    }
    val alphaState = animateFloatAsState(
        targetValue = if (shouldAnimate && dimmed) 0.4f else 1f,
        animationSpec = tween(durationMillis = 800, easing = FastOutSlowInEasing),
        label = "bot-active-work-alpha",
    )
    Box(
        modifier = Modifier
            .size(sizeDp.dp)
            .graphicsLayer { alpha = alphaState.value }
            .clip(CircleShape)
            .background(color),
    )
}
