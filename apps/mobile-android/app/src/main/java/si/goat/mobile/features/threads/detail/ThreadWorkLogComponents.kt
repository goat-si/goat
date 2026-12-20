package si.goat.mobile.features.threads.detail

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Group
import androidx.compose.material.icons.outlined.Public
import androidx.compose.material.icons.outlined.Smartphone
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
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
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import si.goat.mobile.features.threads.SubagentCallPayload
import si.goat.mobile.features.threads.SubagentRunStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.designsystem.components.GoatGlyphRenderingMode
import si.goat.mobile.designsystem.components.GoatProviderGlyph
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType

private const val DISCLOSURE_DURATION_MS = 180
private val WORK_LOG_ICON_SLOT = 24.dp
private val WORK_LOG_GLYPH_SIZE = 14.dp
private val WORK_LOG_ROW_MIN_HEIGHT = 36.dp
private val EXPANDABLE_ROW_MIN_HEIGHT = 48.dp
private val WORK_GROUP_MAX_HEIGHT = 256.dp
private val WORK_DETAIL_MAX_HEIGHT = 240.dp
private val SUBAGENT_AVATAR_SIZE = 28.dp
private val SUBAGENT_AVATAR_OVERLAP = (-7).dp
private val SUBAGENT_CARD_RADIUS = 12.dp

/**
 * Recessed Precision 6 canonical work-log micro-glyphs (14dp, 1.5dp round stroke, monochrome)
 * matching RN `WorkLogMicroGlyph.tsx` and iOS `ThreadWorkLogGlyphs.swift`.
 */
@Composable
internal fun WorkLogMicroGlyph(
    kind: WorkLogMicroGlyphKind,
    tint: Color,
    modifier: Modifier = Modifier,
    size: Dp = WORK_LOG_GLYPH_SIZE,
) {
    when (kind) {
        WorkLogMicroGlyphKind.BROWSER -> Icon(
            imageVector = Icons.Outlined.Public,
            contentDescription = null,
            tint = tint,
            modifier = modifier.size(size),
        )
        WorkLogMicroGlyphKind.COMPUTER -> Icon(
            imageVector = Icons.Outlined.Computer,
            contentDescription = null,
            tint = tint,
            modifier = modifier.size(size),
        )
        WorkLogMicroGlyphKind.PHONE -> Icon(
            imageVector = Icons.Outlined.Smartphone,
            contentDescription = null,
            tint = tint,
            modifier = modifier.size(size),
        )
        WorkLogMicroGlyphKind.ERROR -> Icon(
            imageVector = Icons.Outlined.ErrorOutline,
            contentDescription = null,
            tint = tint,
            modifier = modifier.size(size),
        )
        else -> Canvas(modifier = modifier.size(size)) {
            val scale = minOf(this.size.width, this.size.height) / 14f
            val stroke = Stroke(
                width = 1.5f * scale,
                cap = StrokeCap.Round,
                join = StrokeJoin.Round,
            )
            fun pt(x: Float, y: Float) = Offset(x * scale, y * scale)
            when (kind) {
                WorkLogMicroGlyphKind.COMMAND -> {
                    val chevron = Path().apply {
                        moveTo(2.75f * scale, 4.25f * scale)
                        lineTo(6f * scale, 7f * scale)
                        lineTo(2.75f * scale, 9.75f * scale)
                    }
                    drawPath(chevron, color = tint, style = stroke)
                    drawLine(tint, pt(7.25f, 10.25f), pt(11.25f, 10.25f), strokeWidth = stroke.width, cap = StrokeCap.Round)
                }
                WorkLogMicroGlyphKind.THOUGHT -> {
                    drawCircle(color = tint, radius = 4.5f * scale, center = pt(7f, 7f), style = stroke)
                    drawCircle(color = tint, radius = 1.45f * scale, center = pt(7f, 7f))
                }
                WorkLogMicroGlyphKind.FANOUT -> {
                    drawCircle(color = tint, radius = 1.35f * scale, center = pt(3.25f, 7f), style = stroke)
                    drawCircle(color = tint, radius = 1.35f * scale, center = pt(10.75f, 3.75f), style = stroke)
                    drawCircle(color = tint, radius = 1.35f * scale, center = pt(10.75f, 10.25f), style = stroke)
                    drawLine(tint, pt(4.6f, 6.4f), pt(9.4f, 4.3f), strokeWidth = stroke.width, cap = StrokeCap.Round)
                    drawLine(tint, pt(4.6f, 7.6f), pt(9.4f, 9.7f), strokeWidth = stroke.width, cap = StrokeCap.Round)
                }
                WorkLogMicroGlyphKind.FILE -> {
                    val doc = Path().apply {
                        moveTo(4f * scale, 2.25f * scale)
                        lineTo(8.25f * scale, 2.25f * scale)
                        lineTo(10.75f * scale, 4.75f * scale)
                        lineTo(10.75f * scale, 11.75f * scale)
                        lineTo(4f * scale, 11.75f * scale)
                        close()
                    }
                    val fold = Path().apply {
                        moveTo(8.25f * scale, 2.25f * scale)
                        lineTo(8.25f * scale, 4.75f * scale)
                        lineTo(10.75f * scale, 4.75f * scale)
                    }
                    drawPath(doc, color = tint, style = stroke)
                    drawPath(fold, color = tint, style = stroke)
                }
                WorkLogMicroGlyphKind.DIFF -> {
                    drawLine(tint, pt(7f, 2.75f), pt(7f, 8.25f), strokeWidth = stroke.width, cap = StrokeCap.Round)
                    drawLine(tint, pt(4.25f, 5.5f), pt(9.75f, 5.5f), strokeWidth = stroke.width, cap = StrokeCap.Round)
                    drawLine(tint, pt(4.25f, 11f), pt(9.75f, 11f), strokeWidth = stroke.width, cap = StrokeCap.Round)
                }
                WorkLogMicroGlyphKind.SEARCH -> {
                    drawCircle(color = tint, radius = 3.6f * scale, center = pt(6.25f, 6.25f), style = stroke)
                    drawLine(tint, pt(9f, 9f), pt(11.5f, 11.5f), strokeWidth = stroke.width, cap = StrokeCap.Round)
                }
                else -> Unit
            }
        }
    }
}

/**
 * Turn fold header row (`Worked for 1.1s >` / `Worked for 1.1s v`) with bottom hairline border,
 * matching RN `RunFoldButton.tsx` and `renderFeedEntry.tsx:69-103`.
 */
@Composable
internal fun ThreadRunFoldRow(
    row: ThreadFeedPresentationRow.RunFold,
    onToggle: () -> Unit,
) {
    val colors = GoatTheme.colors
    val rotation = animateFloatAsState(
        targetValue = if (row.expanded) 90f else 0f,
        animationSpec = tween(durationMillis = DISCLOSURE_DURATION_MS),
        label = "run-fold-chevron",
    )
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = EXPANDABLE_ROW_MIN_HEIGHT)
                .clip(RoundedCornerShape(6.dp))
                .clickable(role = Role.Button, onClick = onToggle)
                .padding(horizontal = 4.dp)
                .semantics(mergeDescendants = true) {
                    stateDescription = if (row.expanded) "Expanded" else "Collapsed"
                    contentDescription = "${row.label}, ${row.hiddenItemCount} work ${if (row.hiddenItemCount == 1) "item" else "items"}"
                },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = row.label,
                style = GoatType.Body.copy(
                    fontSize = 14.sp,
                    fontWeight = FontWeight.Medium,
                    fontFeatureSettings = "tnum",
                ),
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier
                    .size(16.dp)
                    .graphicsLayer { rotationZ = rotation.value },
            )
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    }
}

/**
 * Grouped tools toggle row (`Used 2 tools`, `Ran 2 commands`, etc.) and its nested scrollable
 * tool rows (`maxHeight = 256dp`), matching RN `ThreadWorkGroupToggle` & `ThreadWorkGroupList`.
 */
@Composable
internal fun ThreadWorkGroupRow(
    row: ThreadFeedPresentationRow.WorkGroupToggle,
    expandedToolCallIds: Set<String>,
    onToggleGroup: () -> Unit,
    onToggleToolCall: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val rotation = animateFloatAsState(
        targetValue = if (row.expanded) 180f else 0f,
        animationSpec = tween(durationMillis = DISCLOSURE_DURATION_MS),
        label = "work-group-chevron",
    )
    val glyphTint = if (row.hasFailure) colors.danger.copy(alpha = 0.40f) else colors.foregroundMuted
    val a11ySummary = buildString {
        append(row.summary)
        if (row.additions != null && row.deletions != null) {
            append(", ${row.additions} lines added, ${row.deletions} removed")
        }
        if (row.hasFailure) append(", tool call failed")
    }

    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = EXPANDABLE_ROW_MIN_HEIGHT)
                .clip(RoundedCornerShape(6.dp))
                .clickable(role = Role.Button, onClick = onToggleGroup)
                .padding(horizontal = 2.dp)
                .semantics(mergeDescendants = true) {
                    stateDescription = if (row.expanded) "Expanded" else "Collapsed"
                    contentDescription = a11ySummary
                },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(
                modifier = Modifier.size(WORK_LOG_ICON_SLOT),
                contentAlignment = Alignment.Center,
            ) {
                WorkLogMicroGlyph(kind = row.glyph, tint = glyphTint)
            }
            Text(
                text = row.summary,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (row.additions != null && row.deletions != null) {
                WorkLogLineCounts(additions = row.additions, deletions = row.deletions, colors = colors)
            }
            Icon(
                imageVector = Icons.Rounded.KeyboardArrowDown,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier
                    .size(16.dp)
                    .graphicsLayer { rotationZ = rotation.value },
            )
        }

        if (row.expanded) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = WORK_GROUP_MAX_HEIGHT)
                    .verticalScroll(rememberScrollState())
                    .padding(start = 6.dp, bottom = 4.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                row.items.forEach { child ->
                    val childExpanded = child.id in expandedToolCallIds
                    ThreadWorkActivityRow(
                        row = ThreadFeedPresentationRow.WorkActivity(
                            item = child,
                            glyph = resolveWorkLogGlyph(child),
                            label = resolveWorkLogRowLabel(child, expanded = childExpanded),
                            failed = child.toolCall?.status == si.goat.mobile.features.threads.ToolCallStatus.FAILED,
                            canExpand = canWorkLogRowExpand(child),
                        ),
                        expanded = childExpanded,
                        onToggleExpanded = { onToggleToolCall(child.id) },
                    )
                }
            }
        }
    }
}

/**
 * Single flat inline worklog row (no card border) matching RN `ThreadWorkLogRow`
 * (`thread-work-log.tsx:995-1570`):
 * - Failed tool calls tint their micro-glyph at 40% danger (`colors.danger.copy(alpha = 0.40f)`).
 * - Tap expands inline monospace command/args + scrollable output (`240dp` max) + red `exit <code>`.
 * - Long-press copies tool command/output with brief inline `Copied` confirmation.
 * - Severe provider errors render inline with alert icon, error tone, timestamp, message & log.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ThreadWorkActivityRow(
    row: ThreadFeedPresentationRow.WorkActivity,
    expanded: Boolean,
    onToggleExpanded: () -> Unit,
) {
    val colors = GoatTheme.colors
    val tool = row.item.toolCall ?: return
    val clipboard = LocalClipboardManager.current
    var copied by remember(row.item.id) { mutableStateOf(false) }

    LaunchedEffect(copied) {
        if (copied) {
            delay(1_500L)
            copied = false
        }
    }

    val copyPayload = remember(tool, row.label) {
        buildString {
            if (tool.commandOrPath.isNotBlank()) appendLine(tool.commandOrPath)
            if (tool.outputPreview.isNotBlank()) appendLine(tool.outputPreview)
            if (isEmpty()) append(row.label)
        }.trim()
    }

    if (tool.isSevereError) {
        val accent = if (tool.isUsageLimit) colors.warning else colors.danger
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(6.dp))
                .combinedClickable(
                    onClick = {},
                    onLongClick = {
                        clipboard.setText(AnnotatedString(copyPayload))
                        copied = true
                    },
                )
                .padding(horizontal = 2.dp, vertical = 4.dp),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Box(modifier = Modifier.size(WORK_LOG_ICON_SLOT), contentAlignment = Alignment.Center) {
                    WorkLogMicroGlyph(kind = WorkLogMicroGlyphKind.ERROR, tint = accent)
                }
                Text(
                    text = row.label,
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = accent,
                    modifier = Modifier.weight(1f),
                )
                if (copied) {
                    Text(
                        text = "Copied",
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.statusOnline,
                    )
                }
                Text(
                    text = row.item.timestampLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                )
            }
            if (!tool.isUsageLimit && tool.outputPreview.isNotBlank() && tool.outputPreview != row.label) {
                Text(
                    text = tool.outputPreview,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foreground,
                    modifier = Modifier.padding(start = 30.dp),
                )
            }
            if (!tool.errorLog.isNullOrBlank()) {
                Text(
                    text = tool.errorLog,
                    style = GoatTokens.MonoStyle,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(start = 30.dp, top = 2.dp),
                )
            }
        }
        return
    }

    val glyphTint = when {
        tool.isUsageLimit -> colors.warning
        row.failed -> colors.danger.copy(alpha = 0.40f)
        else -> colors.foregroundMuted
    }
    val rotation = animateFloatAsState(
        targetValue = if (expanded) 180f else 0f,
        animationSpec = tween(durationMillis = DISCLOSURE_DURATION_MS),
        label = "work-row-chevron",
    )
    val a11yLabel = buildString {
        append(row.label)
        if (tool.additions != null && tool.deletions != null) {
            append(", ${tool.additions} lines added, ${tool.deletions} removed")
        }
        if (row.failed) append(", tool call failed")
    }

    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = if (row.canExpand) EXPANDABLE_ROW_MIN_HEIGHT else WORK_LOG_ROW_MIN_HEIGHT)
                .clip(RoundedCornerShape(6.dp))
                .combinedClickable(
                    role = if (row.canExpand) Role.Button else null,
                    onClick = { if (row.canExpand) onToggleExpanded() },
                    onLongClick = {
                        clipboard.setText(AnnotatedString(copyPayload))
                        copied = true
                    },
                )
                .padding(horizontal = 2.dp)
                .semantics(mergeDescendants = true) {
                    if (row.canExpand) {
                        stateDescription = if (expanded) "Expanded" else "Collapsed"
                    }
                    contentDescription = a11yLabel
                },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Box(
                modifier = Modifier.size(WORK_LOG_ICON_SLOT),
                contentAlignment = Alignment.Center,
            ) {
                WorkLogMicroGlyph(kind = row.glyph, tint = glyphTint)
            }
            Text(
                text = row.label,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (copied) {
                Text(
                    text = "Copied",
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.statusOnline,
                )
            }
            if (tool.additions != null && tool.deletions != null) {
                WorkLogLineCounts(additions = tool.additions, deletions = tool.deletions, colors = colors)
            }
            if (row.canExpand) {
                Icon(
                    imageVector = Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier
                        .size(16.dp)
                        .graphicsLayer { rotationZ = rotation.value },
                )
            }
        }

        if (expanded && row.canExpand) {
            val isReasoning = row.item.isReasoning || tool.itemType == "reasoning"
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(max = WORK_DETAIL_MAX_HEIGHT)
                    .verticalScroll(rememberScrollState())
                    .padding(
                        start = if (isReasoning) 30.dp else 4.dp,
                        end = 8.dp,
                        top = 2.dp,
                        bottom = 6.dp,
                    ),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (!isReasoning && tool.commandOrPath.isNotBlank()) {
                    Text(
                        text = tool.commandOrPath,
                        style = GoatTokens.MonoStyle,
                        color = colors.foreground,
                    )
                }
                if (tool.outputPreview.isNotBlank()) {
                    Text(
                        text = tool.outputPreview,
                        style = if (isReasoning) MaterialTheme.typography.bodyMedium else GoatTokens.MonoStyle,
                        color = colors.foregroundMuted,
                    )
                }
                if (tool.exitCode != null && tool.exitCode != 0) {
                    Text(
                        text = "exit ${tool.exitCode}",
                        style = GoatTokens.MonoStyle,
                        color = colors.danger,
                    )
                }
            }
        }
    }
}

@Composable
private fun WorkLogLineCounts(
    additions: Int,
    deletions: Int,
    colors: GoatColorTokens,
) {
    val addColor = if (colors.isDark) colors.diffAddForeground else colors.statusOnline
    val delColor = if (colors.isDark) colors.diffRemoveForeground else colors.danger
    Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(text = "+$additions", style = GoatTokens.TabularNumericStyle, color = addColor)
        Text(text = "−$deletions", style = GoatTokens.TabularNumericStyle, color = delColor)
    }
}

/**
 * Subagents group row & expanded card matching RN `ThreadSubagentGroup` + `SubagentRow`
 * (`thread-subagent-group.tsx:94-235`, `SubagentRow.tsx:73-247`, Screenshot 3).
 */
@Composable
internal fun ThreadSubagentGroupView(
    row: ThreadFeedPresentationRow.SubagentGroup,
    onToggleExpanded: () -> Unit,
    onOpenChildThread: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val agents = row.subagents
    if (agents.isEmpty()) return
    val grouped = agents.size > 1
    val label = "${agents.size} subagents"
    val summary = summarizeSubagentStatuses(agents.map { it.status })
    val elapsed = subagentGroupElapsedLabel(agents)
    val summaryInk = when {
        agents.any { it.status.isActive } -> colors.focus
        agents.any { it.status == SubagentRunStatus.FAILED } -> colors.danger
        else -> colors.foregroundMuted
    }

    Column(modifier = Modifier.fillMaxWidth()) {
        if (grouped) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 56.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .clickable(role = Role.Button, onClick = onToggleExpanded)
                    .padding(vertical = 8.dp)
                    .semantics(mergeDescendants = true) {
                        stateDescription = if (row.expanded) "Expanded" else "Collapsed"
                        contentDescription = "$label, $summary"
                    },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                SubagentAvatarStack(agents = agents, colors = colors)
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = label,
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = summary,
                        style = MaterialTheme.typography.bodySmall,
                        color = summaryInk,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (elapsed.isNotEmpty()) {
                    Text(
                        text = elapsed,
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
                Icon(
                    imageVector = if (row.expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
        }

        if (!grouped || row.expanded) {
            Surface(
                shape = RoundedCornerShape(SUBAGENT_CARD_RADIUS),
                color = colors.card.copy(alpha = 0.5f),
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(bottom = 4.dp),
            ) {
                Column(
                    modifier = Modifier.padding(4.dp),
                    verticalArrangement = Arrangement.spacedBy(1.dp),
                ) {
                    agents.forEachIndexed { idx, agent ->
                        SubagentMemberRow(
                            agent = agent,
                            onOpenChildThread = onOpenChildThread,
                        )
                        if (idx < agents.lastIndex) {
                            HorizontalDivider(
                                thickness = GoatTokens.BorderWidth,
                                color = colors.divider,
                                modifier = Modifier.padding(horizontal = 12.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun SubagentAvatarStack(
    agents: List<SubagentCallPayload>,
    colors: GoatColorTokens,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(SUBAGENT_AVATAR_OVERLAP),
    ) {
        agents.take(3).forEach { agent ->
            Box(
                modifier = Modifier
                    .size(SUBAGENT_AVATAR_SIZE)
                    .clip(CircleShape)
                    .background(colors.card, CircleShape)
                    .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                SubagentProviderMark(providerId = agent.providerId, size = 15.dp, colors = colors)
            }
        }
        if (agents.size > 3) {
            Box(
                modifier = Modifier
                    .size(SUBAGENT_AVATAR_SIZE)
                    .clip(CircleShape)
                    .background(colors.card, CircleShape)
                    .border(GoatTokens.BorderWidth, colors.border, CircleShape),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = "+${agents.size - 3}",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                )
            }
        }
    }
}

@Composable
private fun SubagentProviderMark(
    providerId: String?,
    size: Dp,
    colors: GoatColorTokens,
) {
    if (!providerId.isNullOrBlank()) {
        GoatProviderGlyph(
            provider = providerId,
            modelId = "",
            size = size,
            renderingMode = GoatGlyphRenderingMode.MONOCHROME,
            tint = colors.foreground,
        )
    } else {
        Icon(
            imageVector = Icons.Outlined.Group,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(size),
        )
    }
}

@Composable
private fun SubagentMemberRow(
    agent: SubagentCallPayload,
    onOpenChildThread: ((String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val dotColor = when {
        agent.status.isActive -> colors.focus
        agent.status == SubagentRunStatus.FAILED -> colors.danger
        agent.status == SubagentRunStatus.COMPLETED -> colors.statusOnline
        else -> colors.foregroundMuted
    }
    val statusLabel = subagentStatusLabel(agent.status)
    val openableChild = if (onOpenChildThread != null) agent.childThreadId else null

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(RoundedCornerShape(8.dp))
            .let { base ->
                if (openableChild != null) {
                    base.clickable(role = Role.Button, onClick = { onOpenChildThread?.invoke(openableChild) })
                } else {
                    base
                }
            }
            .padding(horizontal = 12.dp, vertical = 12.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = buildString {
                    append("${agent.title}, $statusLabel")
                    if (agent.durationLabel.isNotEmpty()) append(", ${agent.durationLabel}")
                    if (!agent.detail.isNullOrBlank()) append(". ${agent.detail}")
                }
            },
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.Top,
    ) {
        Box(
            modifier = Modifier.height(20.dp),
            contentAlignment = Alignment.Center,
        ) {
            Box(
                modifier = Modifier
                    .size(7.dp)
                    .clip(CircleShape)
                    .background(dotColor),
            )
        }
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(
                    modifier = Modifier.weight(1f),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = agent.title,
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    Text(
                        text = "·",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                    Text(
                        text = statusLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = dotColor,
                        maxLines = 1,
                    )
                }
                if (agent.durationLabel.isNotEmpty()) {
                    Text(
                        text = agent.durationLabel,
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
                if (openableChild != null) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                        contentDescription = "Opens this agent's thread",
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(14.dp),
                    )
                }
            }
            if (!agent.modelLabel.isNullOrBlank() || !agent.providerId.isNullOrBlank()) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    SubagentProviderMark(providerId = agent.providerId, size = 12.dp, colors = colors)
                    Text(
                        text = agent.modelLabel ?: agent.providerId.orEmpty(),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (!agent.detail.isNullOrBlank()) {
                Text(
                    text = agent.detail,
                    style = MaterialTheme.typography.bodySmall,
                    color = if (agent.status == SubagentRunStatus.FAILED) colors.danger else colors.foregroundMuted,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}
