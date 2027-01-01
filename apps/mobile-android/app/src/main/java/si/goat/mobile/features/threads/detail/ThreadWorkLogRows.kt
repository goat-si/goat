package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material3.Icon
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.core.rpc.FeedRowFactsStore
import si.goat.mobile.designsystem.components.rememberGoatHaptics
import si.goat.mobile.designsystem.l10n.threadCopy
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ProviderNativeReadOnlyBadge
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedLineCounts
import si.goat.mobile.features.threads.ThreadFeedSubagent
import si.goat.mobile.features.threads.ThreadFeedSubagentStatus
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Group header (RN `ThreadWorkGroupHeader`, `thread-work-log.tsx:1577-1690`): while live and collapsed the latest
 * thought shows above it (four lines), then glyph, one-line summary, line counts and a down chevron. Tap toggles with a
 * selection haptic; the spoken label adds "tool call failed" when an item failed (`:1605`).
 */
@Composable
internal fun ThreadWorkGroupHeader(
    glyph: ThreadWorkGlyph,
    summary: String,
    lineCounts: ThreadFeedLineCounts?,
    expanded: Boolean,
    live: Boolean,
    hasFailure: Boolean,
    thought: String?,
    hiddenCount: Int,
    onToggle: () -> Unit,
) {
    val colors = GoatTheme.colors
    val copy = threadCopy()
    val spoken = buildString {
        if (!thought.isNullOrBlank()) append(thought).append(' ')
        append(summary)
        if (lineCounts != null) append(", ").append(copy("${lineCounts.additions} lines added, ${lineCounts.deletions} removed"))
        if (hasFailure) append(", ").append(copy("tool call failed"))
    }
    Column(Modifier.fillMaxWidth()) {
        if (!thought.isNullOrBlank()) {
            Row(
                modifier = Modifier.fillMaxWidth().workLogPressable(onTap = onToggle, onLongPress = null),
                horizontalArrangement = Arrangement.spacedBy(ThreadWorkLogMetrics.IconGap),
            ) {
                Box(Modifier.size(ThreadWorkLogMetrics.IconSlot), contentAlignment = Alignment.Center) {
                    ThreadWorkGlyphView(ThreadWorkGlyph.THOUGHT, colors.foregroundTertiary)
                }
                Text(
                    text = thought,
                    style = ThreadWorkLogMetrics.LabelStyle,
                    color = colors.foregroundMuted,
                    maxLines = 4,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(vertical = 2.dp),
                )
            }
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = ThreadWorkLogMetrics.ExpandableRowMinHeight)
                .workLogPressable(onTap = onToggle, onLongPress = null)
                .semantics {
                    contentDescription = spoken
                    stateDescription = copy(if (expanded) "Showing $hiddenCount tool calls" else "Collapsed")
                },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            ThreadWorkLabelLine(
                glyph = glyph,
                glyphColor = colors.foregroundTertiary,
                label = summary,
                labelColor = colors.foregroundMuted,
                live = live,
                modifier = Modifier.weight(1f, fill = false),
            )
            if (lineCounts != null) ThreadLineCounts(lineCounts)
            ThreadDisclosureChevron(expanded, pointsRight = false, size = 11.dp, color = colors.foregroundTertiary)
        }
    }
}

/**
 * One work item row (RN `thread-work-log.tsx:1260-1440`): glyph (40% danger tint when the call failed, warning ink for
 * a usage limit), one-line label, "Copied", line counts, and a chevron only when it has details. Tap expands with a
 * haptic, or opens the child agent thread a notification names; long-press copies. A running browser, desktop or phone
 * step opens its live screen instead, and a running command shows its newest output lines (iOS
 * ThreadRunningToolRowView.swift).
 */
@Composable
internal fun ThreadWorkActivityRow(
    activity: ThreadFeedActivity,
    glyph: ThreadWorkGlyph,
    expanded: Boolean,
    live: Boolean,
    copied: Boolean,
    onTap: (() -> Unit)?,
    onLongPress: () -> Unit,
    inlineDiffState: FileChangeInlineDiffState? = null,
    onCopyDiff: ((String) -> Unit)? = null,
    onRetryInlineDiff: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val failed = activity.outcome == si.goat.mobile.features.threads.ThreadFeedActivityOutcome.FAILURE
    val glyphColor = when {
        activity.isUsageLimit -> colors.warning
        failed -> colors.danger.copy(alpha = 0.4f)
        else -> colors.foregroundTertiary
    }
    val running = activity.lifecycle == ThreadFeedLifecycle.IN_PROGRESS
    val isCommand = activity.kind == ThreadFeedItemKind.COMMAND_EXECUTION
    val tool = if (activity.kind == ThreadFeedItemKind.DYNAMIC_TOOL) rememberToolDetail(activity.resolvedTurnItemId) else null
    val screenRun = tool?.screenRun
    val openLiveView = if (running && screenRun != null) screenStepLiveView(screenRun) else null
    val factsRevision by FeedRowFactsStore.revisionFlow.collectAsStateWithLifecycle()
    val facts = remember(activity.id, factsRevision) { FeedRowFactsStore.of(activity.resolvedTurnItemId) }
    val hostLabel = facts?.toolLabel ?: if (live && !expanded) activity.liveLabel ?: activity.label else activity.label
    val copy = threadCopy()
    val label = when {
        screenRun != null -> screenStepLabel(screenRun, hostLabel)
        activity.kind == ThreadFeedItemKind.REASONING || activity.isUsageLimit -> copy.phrase(hostLabel)
        else -> hostLabel
    }
    val innerCalls = facts?.innerCalls
    val planSteps = facts?.planSteps.orEmpty()
    val autoReview = facts?.autoReview
    val autoReviewLabel = autoReview?.let { copy.phrase(it.sourceLabel) }
    val canExpand = (activity.canExpand || innerCalls != null || planSteps.isNotEmpty()) && openLiveView == null
    val haptics = rememberGoatHaptics()
    val runningState = stringResource(R.string.b22_tools_step_running)
    Column(Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = if (openLiveView == null) ThreadWorkLogMetrics.RowMinHeight else GoatTokens.MinTouchTarget)
                .workLogPressable(
                    onTap = if (openLiveView == null) onTap else ({ haptics.selection(); openLiveView() }),
                    onLongPress = onLongPress,
                    tapLabel = if (openLiveView == null) null else stringResource(R.string.b22_tools_open_live_view),
                )
                .semantics {
                    val base = if (failed) "$label, ${copy("tool call failed")}" else label
                    contentDescription = if (autoReviewLabel != null) "$base, $autoReviewLabel" else base
                    if (openLiveView != null) stateDescription = runningState else if (canExpand) stateDescription = copy(if (expanded) "Expanded" else "Collapsed")
                },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(1.dp),
        ) {
            Box(Modifier.weight(1f)) {
                ThreadWorkLabelLine(
                    glyph = glyph,
                    glyphColor = glyphColor,
                    label = label,
                    labelColor = if (activity.isUsageLimit) colors.warning else colors.foregroundMuted,
                    live = live && !expanded,
                    icon = screenRun?.let { run -> { WorkLogSurfaceIcon(run, glyph, glyphColor, failed) } },
                )
            }
            if (copied) ThreadCopiedNote()
            if (autoReview != null && !copied) {
                ThreadAutoReviewBadge(
                    decision = autoReview,
                    colors = colors,
                    modifier = Modifier.padding(start = 6.dp, end = 4.dp),
                )
            }
            if (openLiveView != null && !copied) {
                Text(
                    text = stringResource(R.string.b22_tools_view_live),
                    style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                    maxLines = 1,
                    modifier = Modifier.padding(start = 6.dp),
                )
            }
            activity.lineCounts?.let { counts -> Box(Modifier.padding(end = 4.dp)) { ThreadLineCounts(counts) } }
            if (!running && openLiveView == null) ThreadItemDuration(activity.resolvedTurnItemId)
            Box(Modifier.size(16.dp), contentAlignment = Alignment.Center) {
                if (openLiveView != null) {
                    ThreadDisclosureChevron(expanded = false, pointsRight = true, size = 11.dp, color = colors.foregroundTertiary)
                } else if (canExpand) {
                    ThreadDisclosureChevron(expanded, pointsRight = false, size = 11.dp, color = colors.foregroundTertiary)
                }
            }
        }
        if (running && isCommand && !expanded) activity.detail?.let { ThreadLiveOutputPreview(it) }
        if (expanded && canExpand) {
            val isInlineDiffRow = activity.kind == ThreadFeedItemKind.FILE_CHANGE &&
                !failed &&
                (inlineDiffState != null || !activity.inlineDiff.isNullOrBlank() || activity.patchOmitted)
            if (isInlineDiffRow) {
                val resolvedDiffState = inlineDiffState ?: activity.inlineDiff?.takeIf { it.isNotBlank() }?.let { raw ->
                    FileChangeInlineDiffExtractor.buildLoadedState(
                        rawPatch = raw,
                        targetPaths = activity.changedFiles.ifEmpty { listOf(activity.label) },
                        fallbackDisplayPath = activity.label,
                    )
                } ?: FileChangeInlineDiffState.Loading
                val openFile = si.goat.mobile.features.richcontent.LocalRichContentScope.current?.onGenUiOpenFile
                val fullDiffPath = (resolvedDiffState as? FileChangeInlineDiffState.Loaded)?.displayPath?.takeIf { it.isNotBlank() }
                FileChangeInlineDiffCard(
                    state = resolvedDiffState,
                    onCopy = onCopyDiff,
                    onRetry = onRetryInlineDiff,
                    onOpenFullDiff = if (openFile != null && fullDiffPath != null) { { openFile(fullDiffPath, null) } } else null,
                )
            } else if (planSteps.isNotEmpty()) {
                ThreadPlanSteps(planSteps)
            } else {
                if (innerCalls != null) ThreadInnerCalls(innerCalls)
                ThreadWorkRowDetails(
                    callText = activity.callText,
                    detail = activity.inlineDiff ?: activity.detail.takeUnless { isCommand },
                    isProse = activity.kind == ThreadFeedItemKind.REASONING,
                    answer = activity.questionAnswer,
                    commandOutput = activity.detail.takeIf { isCommand },
                    running = running,
                    exitCode = activity.exitCode.takeIf { isCommand && !running },
                )
                if (tool?.viewsImage == true && !running && !failed) {
                    Box(Modifier.padding(start = ThreadWorkLogMetrics.DetailIndent, end = 4.dp, bottom = 6.dp)) {
                        // Attachments are drawn below the row with the call's other output.
                        ThreadItemImages(activity.resolvedTurnItemId, tool, tool.namedImagePath, drawAttachments = false)
                    }
                }
            }
        }
    }
}

/**
 * A failed provider error stands alone in the danger tone (warning tone for a usage limit) with its message and time;
 * long-press copies, it never expands (RN `thread-work-log.tsx:1022-1109`).
 */
@Composable
internal fun ThreadWorkErrorRow(
    title: String,
    message: String?,
    timeLabel: String?,
    usageLimit: Boolean,
    copied: Boolean,
    onLongPress: () -> Unit,
) {
    val colors = GoatTheme.colors
    val tone = if (usageLimit) colors.warning else colors.danger
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .workLogPressable(onTap = null, onLongPress = onLongPress)
            .padding(vertical = 4.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Box(Modifier.size(ThreadWorkLogMetrics.IconSlot), contentAlignment = Alignment.Center) {
                ThreadWorkGlyphView(ThreadWorkGlyph.FANOUT, tone)
            }
            Text(
                text = title,
                style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.Medium),
                color = tone,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (copied) ThreadCopiedNote()
            if (timeLabel != null) {
                Text(timeLabel, style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundTertiary)
            }
        }
        if (!message.isNullOrBlank()) {
            Text(
                text = message,
                style = ThreadWorkLogMetrics.LabelStyle,
                color = colors.foreground,
                modifier = Modifier.padding(start = ThreadWorkLogMetrics.DetailIndent),
            )
        }
    }
}

/**
 * Two or more subagents: a card whose header reads "N subagents", status counts ("2 working · 1 done") and opens the
 * rows; one subagent draws as its row in the card (RN `thread-subagent-group.tsx:94-235`).
 */
@Composable
internal fun ThreadSubagentGroup(
    subagents: List<ThreadFeedSubagent>,
    statusSummary: String,
    expanded: Boolean,
    onToggle: () -> Unit,
    onOpenChild: ((String) -> Unit)?,
    onOpenWork: ((ThreadFeedSubagent) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(12.dp)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(bottom = 4.dp)
            .background(colors.card.copy(alpha = 0.3f), shape)
            .border(androidx.compose.foundation.BorderStroke(1.dp, colors.border), shape)
            .padding(4.dp),
    ) {
        if (subagents.size > 1) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 56.dp)
                    .workLogPressable(onTap = onToggle, onLongPress = null)
                    .padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(Modifier.weight(1f)) {
                    Text(
                        stringResource(R.string.label_subagents, subagents.size),
                        style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.Medium),
                        color = colors.foreground,
                    )
                    Text(statusSummary, style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundMuted)
                }
                ThreadDisclosureChevron(expanded, pointsRight = false, size = 10.dp, color = colors.foregroundTertiary)
            }
        }
        if (subagents.size == 1 || expanded) {
            subagents.forEach { agent -> ThreadSubagentRow(agent, onOpenChild, onOpenWork) }
        }
    }
}

@Composable
private fun ThreadSubagentRow(agent: ThreadFeedSubagent, onOpenChild: ((String) -> Unit)?, onOpenWork: ((ThreadFeedSubagent) -> Unit)?) {
    val colors = GoatTheme.colors
    val dot: Color = when (agent.status) {
        ThreadFeedSubagentStatus.FAILED -> colors.danger
        ThreadFeedSubagentStatus.COMPLETED -> colors.statusOnline
        else -> if (agent.status.isActive) colors.attention else colors.foregroundTertiary
    }
    val openableChild = agent.childThreadId?.takeIf { it.isNotBlank() && onOpenChild != null }
    // A provider's own subagent has no thread. Its recorded steps open instead.
    val onOpen: (() -> Unit)? = when {
        openableChild != null -> ({ onOpenChild?.invoke(openableChild) })
        onOpenWork != null && agent.hasOwnTranscript() -> ({ onOpenWork(agent) })
        else -> null
    }
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .workLogPressable(onTap = onOpen, onLongPress = null, tapLabel = if (onOpen != null) stringResource(R.string.b24f_subagent_open) else null)
            .padding(12.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(Modifier.padding(top = 6.dp).size(7.dp).background(dot, CircleShape))
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    modifier = Modifier.weight(1f),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        agent.title,
                        style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.Medium),
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    Text("·", style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundMuted)
                    Text(agent.statusLabel, style = ThreadWorkLogMetrics.NoteStyle.copy(fontWeight = FontWeight.Medium), color = dot)
                }
                if (onOpen != null) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                        contentDescription = null,
                        tint = colors.foregroundTertiary,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
            val showReadOnly = agent.isProviderNative && agent.childThreadId.isNullOrBlank()
            if (showReadOnly || !agent.remoteHost.isNullOrBlank()) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (showReadOnly) {
                        ProviderNativeReadOnlyBadge(colors = colors)
                    }
                    if (!agent.remoteHost.isNullOrBlank()) {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                            Icon(
                                imageVector = Icons.Outlined.Computer,
                                contentDescription = null,
                                tint = colors.foregroundTertiary,
                                modifier = Modifier.size(12.dp),
                            )
                            Text(agent.remoteHost, style = ThreadWorkLogMetrics.ProseNoteStyle, color = colors.foregroundTertiary, maxLines = 1)
                        }
                    }
                }
            }
            agent.modelLabel?.let { Text(it, style = ThreadWorkLogMetrics.NoteStyle, color = colors.foregroundMuted, maxLines = 1) }
            agent.detail?.let {
                val tone = if (agent.status == ThreadFeedSubagentStatus.FAILED) colors.danger else colors.foregroundMuted
                Text(it, style = ThreadWorkLogMetrics.NoteStyle, color = tone)
            }
        }
    }
}
