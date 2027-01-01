package si.goat.mobile.features.threads.detail

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.Public
import androidx.compose.material.icons.outlined.Smartphone
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.delay
import si.goat.mobile.R
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.designsystem.components.rememberBoundedClipboard
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private const val DISCLOSURE_DURATION_MS = 180
private val WORK_LOG_ICON_SLOT = 24.dp
private val WORK_LOG_GLYPH_SIZE = 14.dp
private val WORK_LOG_ROW_MIN_HEIGHT = 36.dp
private val EXPANDABLE_ROW_MIN_HEIGHT = 48.dp
private val WORK_GROUP_MAX_HEIGHT = 256.dp
private val WORK_DETAIL_MAX_HEIGHT = 240.dp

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
    checkpoint: ThreadFeedCheckpoint? = TurnItemRichMetadataStore.checkpointForRun(row.runId),
    onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Unit)? = null,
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
                .heightIn(min = EXPANDABLE_ROW_MIN_HEIGHT),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = EXPANDABLE_ROW_MIN_HEIGHT)
                    .clip(RoundedCornerShape(6.dp))
                    .clickable(role = Role.Button, onClick = onToggle)
                    .padding(horizontal = 4.dp)
                    .describedAs(state = stringResource(if (row.expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed))
                    .describedAs(pluralStringResource(R.plurals.label_work_items, row.hiddenItemCount, row.label, row.hiddenItemCount))
                    .semantics(mergeDescendants = true) {
                    },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = row.label,
                    style = ThreadWorkLogMetrics.LabelStyle.copy(fontWeight = FontWeight.Medium, fontFeatureSettings = "tnum"),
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
            if (checkpoint != null) {
                TurnDiffStat(
                    checkpoint = checkpoint,
                    onOpenTurnDiff = onOpenTurnDiff,
                    compact = true,
                )
            }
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
                .describedAs(state = stringResource(if (row.expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed))
                .semantics(mergeDescendants = true) {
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
    lazyDetailState: TurnItemLazyDetailState? = TurnItemLazyDetailStore.get(row.item.id),
    onRetryLazyDetail: (() -> Unit)? = null,
    onOpenThread: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val tool = row.item.toolCall ?: return
    val clipboard = rememberBoundedClipboard()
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
                        copied = clipboard.copy(copyPayload)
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
                        text = if (ComposerCopy.isKorean()) "복사됨" else "Copied",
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

    val metaRev by TurnItemRichMetadataStore.revisionFlow.collectAsStateWithLifecycle()
    val lazyRev by TurnItemLazyDetailStore.revisionFlow.collectAsStateWithLifecycle()
    val resolvedLazyState = lazyDetailState ?: remember(row.item.id, lazyRev) { TurnItemLazyDetailStore.get(row.item.id) }
    val threadCreatedTarget = remember(row.item.id, metaRev) { TurnItemRichMetadataStore.threadCreatedForItem(row.item.id) }
    val itemAttachments = remember(row.item.id, row.item.attachments, resolvedLazyState, metaRev) {
        val loadedImages = (resolvedLazyState as? TurnItemLazyDetailState.Loaded)?.images.orEmpty()
        (row.item.attachments + TurnItemRichMetadataStore.attachmentsForItem(row.item.id) + loadedImages)
            .distinctBy { it.id }
    }
    val itemLinks = remember(row.item.id, resolvedLazyState, metaRev) {
        val loadedLinks = (resolvedLazyState as? TurnItemLazyDetailState.Loaded)?.links.orEmpty()
        (TurnItemRichMetadataStore.linksForItem(row.item.id) + loadedLinks).distinctBy { it.uri }
    }
    val effectiveCanExpand = row.canExpand || itemAttachments.isNotEmpty() || itemLinks.isNotEmpty() || resolvedLazyState != null
    val canTapThread = threadCreatedTarget != null && onOpenThread != null

    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = if (effectiveCanExpand || canTapThread) EXPANDABLE_ROW_MIN_HEIGHT else WORK_LOG_ROW_MIN_HEIGHT)
                .clip(RoundedCornerShape(6.dp))
                .combinedClickable(
                    role = if (effectiveCanExpand || canTapThread) Role.Button else null,
                    onClick = {
                        when {
                            canTapThread -> onOpenThread!!.invoke(
                                resolveTurnThreadOpenId(threadCreatedTarget!!, currentEnvironmentId = null, workspace = null),
                            )
                            effectiveCanExpand -> onToggleExpanded()
                        }
                    },
                    onLongClick = {
                        copied = clipboard.copy(copyPayload)
                    },
                )
                .padding(horizontal = 2.dp)
                .describedAs(state = stringResource(if (expanded) R.string.rich_details_expanded else R.string.rich_details_collapsed))
                .semantics(mergeDescendants = true) {
                    if (effectiveCanExpand) {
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
                    text = if (ComposerCopy.isKorean()) "복사됨" else "Copied",
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.statusOnline,
                )
            }
            if (tool.additions != null && tool.deletions != null) {
                WorkLogLineCounts(additions = tool.additions, deletions = tool.deletions, colors = colors)
            }
            if (!expanded && itemAttachments.isNotEmpty()) {
                Icon(
                    imageVector = Icons.Outlined.Image,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(14.dp),
                )
            }
            if (effectiveCanExpand) {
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

        if (expanded && effectiveCanExpand) {
            val isReasoning = row.item.isReasoning || tool.itemType == "reasoning"
            val loaded = resolvedLazyState as? TurnItemLazyDetailState.Loaded
            val resolvedCall = loaded?.callText?.takeIf { it.isNotBlank() } ?: tool.commandOrPath
            val resolvedOutput = when (resolvedLazyState) {
                TurnItemLazyDetailState.Loading -> tool.outputPreview.ifBlank { "Loading output…" }
                is TurnItemLazyDetailState.Loaded -> resolvedLazyState.outputText?.ifBlank { tool.outputPreview } ?: tool.outputPreview
                is TurnItemLazyDetailState.Empty -> tool.outputPreview.ifBlank { resolvedLazyState.note }
                is TurnItemLazyDetailState.Error -> "Couldn't load output: ${resolvedLazyState.message}"
                null -> tool.outputPreview
            }
            val resolvedExitCode = loaded?.exitCode ?: tool.exitCode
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
                if (!isReasoning && resolvedCall.isNotBlank()) {
                    Text(
                        text = resolvedCall,
                        style = GoatTokens.MonoStyle,
                        color = colors.foreground,
                    )
                }
                if (resolvedOutput.isNotBlank()) {
                    Text(
                        text = resolvedOutput,
                        style = if (isReasoning) MaterialTheme.typography.bodyMedium else GoatTokens.MonoStyle,
                        color = colors.foregroundMuted,
                    )
                }
                if (resolvedExitCode != null && resolvedExitCode != 0) {
                    Text(
                        text = "exit $resolvedExitCode",
                        style = GoatTokens.MonoStyle,
                        color = colors.danger,
                    )
                }
            }
            WorkLogOutputLinksAndImages(
                attachments = itemAttachments,
                links = itemLinks,
                errorMessage = (resolvedLazyState as? TurnItemLazyDetailState.Error)?.message,
                onRetry = onRetryLazyDetail,
                onOpenThread = onOpenThread,
            )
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
