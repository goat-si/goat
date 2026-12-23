package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.RadioButtonChecked
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.rpc.FeedInnerCall
import si.goat.mobile.core.rpc.FeedInnerCallStatus
import si.goat.mobile.core.rpc.FeedInnerCalls
import si.goat.mobile.core.rpc.FeedPlanStep
import si.goat.mobile.core.rpc.FeedPlanStepStatus
import si.goat.mobile.core.rpc.FeedRunEnd
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.mcpapp.ThreadMcpAppInline
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** Draws a row a fork inherited in the thread it came from, where its files and pages are. */
@Composable
internal fun InSourceThread(sourceThreadId: String?, content: @Composable () -> Unit) {
    val scope = LocalRichContentScope.current
    if (sourceThreadId == null || scope == null) return content()
    CompositionLocalProvider(LocalRichContentScope provides remember(scope, sourceThreadId) { scope.copy(threadId = sourceThreadId) }, content = content)
}

/**
 * An MCP app of an inherited row. Its page and tools belong to [sourceThreadId]; what it says goes to [forkThreadId], the
 * thread the person is in (web `mcp-app/feature.tsx`). It stays inline, because the full screen finds the conversation by
 * itself and would answer the source.
 */
@Composable
internal fun ThreadInheritedMcpApp(
    environmentId: String, sourceThreadId: String, forkThreadId: String, itemId: String, revision: String?, host: GoatRichContentHost,
) {
    val navigator = LocalGoatNavigator.current
    val inline = remember(navigator) { GoatNavigator(navigator.state, GoatDestinationRegistry(), navigator.effects, onUnregisteredRoute = {}) }
    val forkHost = remember(host, sourceThreadId, forkThreadId) { ForkConversationHost(host, sourceThreadId, forkThreadId) }
    CompositionLocalProvider(LocalGoatNavigator provides inline) {
        ThreadMcpAppInline(environmentId, sourceThreadId, forkThreadId, itemId, revision, forkHost)
    }
}

/** The phone's host confirms no lineage. The feed knows it here: the fork showed the source's own row. */
internal class ForkConversationHost(private val host: GoatRichContentHost, private val source: String, private val fork: String) : GoatRichContentHost by host {
    override fun conversationThreadFor(environmentId: String, threadId: String, requested: String?): String =
        if (threadId == source && requested == fork) fork else host.conversationThreadFor(environmentId, threadId, requested)
}

/** The end of a run that was stopped, with the computer's reason. A failed run draws as [ThreadWorkErrorRow]. */
@Composable
internal fun ThreadRunEndRow(end: FeedRunEnd, reason: String?, copied: Boolean, onLongPress: () -> Unit) {
    val colors = GoatTheme.colors
    val text = reason?.trim()?.ifEmpty { null }
        ?: stringResource(if (end == FeedRunEnd.UNKNOWN) R.string.b24f_run_no_result else R.string.b24f_run_stopped)
    Column(
        Modifier.fillMaxWidth().testTag("thread_run_end").workLogPressable(onTap = null, onLongPress = onLongPress).padding(vertical = 4.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.weight(1f)) {
                ThreadWorkLabelLine(
                    glyph = ThreadWorkGlyph.FANOUT, glyphColor = colors.foregroundTertiary,
                    label = stringResource(R.string.b24f_run_interrupted), labelColor = colors.foregroundMuted, live = false,
                )
            }
            if (copied) ThreadCopiedNote()
        }
        Text(
            text = text, style = ThreadWorkLogMetrics.LabelStyle, color = colors.foreground,
            modifier = Modifier.padding(start = ThreadWorkLogMetrics.DetailIndent),
        )
    }
}

/** "Retry" and "Continue without setup" under a failed workspace preparation (RN `thread-work-log.tsx:1098-1107`). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ThreadPreparationActions(state: ThreadPreparationState, enabled: Boolean, onRetry: (skipSetup: Boolean) -> Unit, modifier: Modifier = Modifier) {
    if (!state.failure.canRetry) return
    FlowRow(
        modifier = modifier.testTag("thread_preparation_actions"),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        GoatPillButton(
            text = stringResource(if (state.isBusy) R.string.b24f_retrying else R.string.b24f_retry),
            enabled = enabled && !state.isBusy, onClick = { onRetry(false) },
        )
        if (state.failure.canSkipSetup) {
            GoatPillButton(
                text = stringResource(R.string.b24f_continue_without_setup),
                enabled = enabled && !state.isBusy, onClick = { onRetry(true) },
            )
        }
    }
}

/** The steps of a plan under its opened row, each with its state. */
@Composable
internal fun ThreadPlanSteps(steps: List<FeedPlanStep>) {
    val colors = GoatTheme.colors
    Column(
        Modifier.fillMaxWidth().testTag("thread_plan_steps").padding(start = ThreadWorkLogMetrics.DetailIndent, end = 4.dp, top = 2.dp, bottom = 6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        for (step in steps) {
            val isRunning = step.status == FeedPlanStepStatus.RUNNING
            val status = stringResource(when (step.status) {
                FeedPlanStepStatus.COMPLETED -> R.string.b24f_step_done
                FeedPlanStepStatus.RUNNING -> R.string.b24f_step_running
                FeedPlanStepStatus.PENDING -> R.string.b24f_step_pending
            })
            Row(
                Modifier.fillMaxWidth().semantics(mergeDescendants = true) { stateDescription = status },
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = when (step.status) {
                        FeedPlanStepStatus.COMPLETED -> Icons.Rounded.CheckCircle
                        FeedPlanStepStatus.RUNNING -> Icons.Rounded.RadioButtonChecked
                        FeedPlanStepStatus.PENDING -> Icons.Rounded.RadioButtonUnchecked
                    },
                    contentDescription = null,
                    tint = if (isRunning) colors.foreground else colors.foregroundTertiary,
                    modifier = Modifier.padding(top = 2.dp).size(14.dp),
                )
                Text(
                    text = step.text,
                    style = ThreadWorkLogMetrics.LabelStyle.let { if (isRunning) it.copy(fontWeight = FontWeight.Medium) else it },
                    color = if (isRunning) colors.foreground else colors.foregroundMuted,
                    modifier = Modifier.weight(1f),
                )
            }
        }
    }
}

/** The GOAT calls a Code Mode cell made, one line each (web `CodeModeInnerCallsCard.tsx`). */
@Composable
internal fun ThreadInnerCalls(calls: FeedInnerCalls) {
    val colors = GoatTheme.colors
    Column(
        Modifier.fillMaxWidth().testTag("thread_inner_calls").padding(start = ThreadWorkLogMetrics.DetailIndent, end = 4.dp, bottom = 6.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        for (call in calls.calls) ThreadInnerCallRow(call)
        if (calls.total > calls.calls.size) {
            Text(
                stringResource(R.string.b24f_calls_shown, calls.calls.size, calls.total),
                style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundTertiary,
            )
        }
    }
}

@Composable
private fun ThreadInnerCallRow(call: FeedInnerCall) {
    val colors = GoatTheme.colors
    val status = when (call.status) {
        FeedInnerCallStatus.COMPLETED -> null
        FeedInnerCallStatus.RUNNING -> stringResource(R.string.b24f_step_running)
        FeedInnerCallStatus.FAILED -> stringResource(R.string.b24f_call_failed)
        FeedInnerCallStatus.NEEDS_PERSON -> stringResource(R.string.b24f_call_needs_you)
        FeedInnerCallStatus.STOPPED -> stringResource(R.string.b24f_call_stopped)
    }
    val tone = if (call.status == FeedInnerCallStatus.FAILED) colors.danger else colors.foregroundMuted
    Row(
        Modifier.fillMaxWidth().heightIn(min = 22.dp).semantics(mergeDescendants = true) {},
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        val dot = Modifier.size(6.dp)
        when (call.status) {
            FeedInnerCallStatus.NEEDS_PERSON -> Box(dot.border(1.dp, colors.foregroundMuted, CircleShape))
            FeedInnerCallStatus.FAILED -> Box(dot.background(colors.danger, CircleShape))
            FeedInnerCallStatus.RUNNING -> Box(dot.background(colors.foreground, CircleShape))
            else -> Box(dot.background(colors.foregroundTertiary, CircleShape))
        }
        Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(call.name, style = ThreadWorkLogMetrics.ProseNoteStyle, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            call.target?.let {
                Text(
                    it, style = ThreadWorkLogMetrics.ProseNoteStyle, color = colors.foregroundMuted,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f, fill = false),
                )
            }
        }
        call.errorCode?.let {
            Text(
                it, style = ThreadWorkLogMetrics.NoteStyle.copy(fontFamily = FontFamily.Monospace), color = colors.danger,
                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.widthIn(max = 120.dp),
            )
        }
        status?.let { Text(it, style = ThreadWorkLogMetrics.NoteStyle, color = tone, maxLines = 1) }
        call.durationMs?.takeIf { it > 0L }?.let {
            Text(formatThreadWorkDuration(it.toDouble()), style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundTertiary, maxLines = 1)
        }
    }
}

/** At the top of a fork whose earlier conversation the computer no longer has in full. */
@Composable
internal fun ThreadInheritedIncompleteRow() {
    Text(
        stringResource(R.string.b24f_history_incomplete),
        style = ThreadWorkLogMetrics.ProseNoteStyle, color = GoatTheme.colors.foregroundMuted, textAlign = TextAlign.Center,
        modifier = Modifier.fillMaxWidth().testTag("thread_history_incomplete").padding(horizontal = 16.dp, vertical = 12.dp),
    )
}
