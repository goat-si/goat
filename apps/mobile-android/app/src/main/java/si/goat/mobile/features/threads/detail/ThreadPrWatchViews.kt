package si.goat.mobile.features.threads.detail

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallMerge
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.outlined.GridView
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.liveview.overlay.Wave11FBoardBinding
import si.goat.mobile.features.threads.ComposerAttachment

private val EventCardRadius = 18.dp

/**
 * Quiet compact collapsible card for GitHub pull request watch updates (RN `PrWatchEventRow.tsx`
 * & `prWatchLabels.ts`): collapsed shows summary (`PR #4856 · All 25 checks passed`), expanded
 * shows clickable `#N` PR link, status pill, fresh events with detail links & Markdown/code fences,
 * and muted earlier events — never agent instructions.
 */
@Composable
internal fun ThreadPrWatchEventRow(
    id: String,
    wake: PrWatchWake,
    timestampLabel: String,
    onCopy: (String) -> Unit,
    onOpenUrl: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    attachments: List<ComposerAttachment> = emptyList(),
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var expanded by rememberSaveable(id) { mutableStateOf(false) }
    val summary = prWatchSummaryLabel(wake)
    val primaryItem = wake.items.singleOrNull()?.takeIf { it.url.isNotBlank() }
    val primaryOpenA11y = primaryItem?.let { stringResource(R.string.thread_pr_watch_open_pr_a11y, it.number) }

    Surface(
        shape = RoundedCornerShape(EventCardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp)
            .animateContentSize(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .testTag("thread-pr-watch-card-$id")
                    .clickable(role = Role.Button) { expanded = !expanded }
                    .padding(start = 14.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.CallMerge,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(15.dp),
                )
                Text(
                    text = summary,
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (primaryItem != null && primaryOpenA11y != null) {
                    Box(
                        modifier = Modifier
                            .size(GoatTokens.MinTouchTarget)
                            .clip(CircleShape)
                            .testTag("thread-pr-watch-open-$id")
                            .clickable(role = Role.Button) { onOpenUrl(primaryItem.url) }
                            .semantics { contentDescription = primaryOpenA11y },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                            contentDescription = null,
                            tint = colors.focus,
                            modifier = Modifier.size(14.dp),
                        )
                    }
                }
                if (timestampLabel.isNotBlank()) {
                    Text(
                        text = timestampLabel,
                        style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
                Icon(
                    imageVector = if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }

            if (expanded) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 14.dp, end = 14.dp, bottom = 12.dp, top = 2.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    wake.items.forEach { item ->
                        PrWatchItemDetails(
                            item = item,
                            onCopy = onCopy,
                            onOpenUrl = onOpenUrl,
                            onOpenThreadLink = onOpenThreadLink,
                        )
                    }
                    if (attachments.isNotEmpty()) {
                        ThreadAttachmentStrip(attachments)
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PrWatchItemDetails(
    item: PrWatchItem,
    onCopy: (String) -> Unit,
    onOpenUrl: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val fresh = item.events.filterNot { it.earlier }
    val earlier = item.events.filter { it.earlier }
    val terminal = item.status == PrWatchStatus.MERGED || item.status == PrWatchStatus.CLOSED
    val statusColor = when (item.status) {
        PrWatchStatus.CHECKS_FAILED, PrWatchStatus.CONFLICT, PrWatchStatus.QUEUE_REMOVED -> colors.danger
        PrWatchStatus.REBASE, PrWatchStatus.APPROVAL -> colors.warning
        PrWatchStatus.MERGED, PrWatchStatus.CHECKS_PASSED -> colors.statusOnline
        else -> colors.foregroundMuted
    }
    val openPrDesc = stringResource(R.string.thread_pr_watch_open_pr_a11y, item.number)

    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        FlowRow(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(
                modifier = Modifier
                    .clip(RoundedCornerShape(6.dp))
                    .clickable(enabled = item.url.isNotBlank(), role = Role.Button) { onOpenUrl(item.url) }
                    .semantics { contentDescription = openPrDesc }
                    .padding(horizontal = 2.dp, vertical = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    text = "#${item.number}",
                    style = GoatTokens.TabularNumericStyle.copy(fontWeight = FontWeight.SemiBold, fontSize = 14.sp),
                    color = colors.focus,
                )
                if (item.url.isNotBlank()) {
                    Icon(
                        imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                        contentDescription = null,
                        tint = colors.focus,
                        modifier = Modifier.size(12.dp),
                    )
                }
            }
            EventCapsuleTag(text = prWatchStatusLabel(item.status), color = statusColor)
            if (item.stoppedWatching && !terminal) {
                Text(
                    text = stringResource(R.string.thread_pr_watch_status_stopped),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
        if (fresh.isNotEmpty()) {
            PrWatchEventLines(
                events = fresh,
                onCopy = onCopy,
                onOpenUrl = onOpenUrl,
                onOpenThreadLink = onOpenThreadLink,
            )
        }
        if (earlier.isNotEmpty()) {
            Column(
                modifier = Modifier.alpha(0.8f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = stringResource(R.string.thread_pr_watch_earlier),
                    style = MaterialTheme.typography.labelSmall,
                    color = colors.foregroundMuted,
                )
                PrWatchEventLines(
                    events = earlier,
                    onCopy = onCopy,
                    onOpenUrl = onOpenUrl,
                    onOpenThreadLink = onOpenThreadLink,
                )
            }
        }
    }
}

@Composable
private fun PrWatchEventLines(
    events: List<PrWatchEvent>,
    onCopy: (String) -> Unit,
    onOpenUrl: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val openLinkDesc = stringResource(R.string.thread_pr_watch_open_link_a11y)
    Column(
        modifier = Modifier.padding(start = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        events.forEach { event ->
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = prWatchEventLabel(event),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                    if (!event.commit.isNullOrBlank()) {
                        Text(
                            text = event.commit,
                            style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                            color = colors.foregroundTertiary,
                        )
                    }
                }
                event.details.forEach { detail ->
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(start = 8.dp),
                        verticalAlignment = Alignment.Top,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Box(modifier = Modifier.weight(1f)) {
                            if (event.kind == PrWatchEventKind.COMMENT ||
                                detail.text.contains("```") ||
                                detail.text.contains("~~~") ||
                                detail.text.contains('\n')
                            ) {
                                MarkdownMessageBody(
                                    markdown = detail.text,
                                    onCopyCode = onCopy,
                                    onOpenThreadLink = onOpenThreadLink,
                                    inCardContainer = true,
                                )
                            } else {
                                Text(
                                    text = detail.text,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                )
                            }
                        }
                        if (!detail.url.isNullOrBlank()) {
                            Box(
                                modifier = Modifier
                                    .size(GoatTokens.MinTouchTarget)
                                    .clickable(role = Role.Button) { onOpenUrl(detail.url) }
                                    .semantics { contentDescription = openLinkDesc },
                                contentAlignment = Alignment.Center,
                            ) {
                                Icon(
                                    imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(14.dp),
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

/**
 * Quiet compact collapsible card for host `[board wake] ...` notifications (RN `BoardWakeEventRow.tsx`):
 * displays `"Board update"` (KO: `"보드 업데이트"`), optional board badge, summary preview, and
 * expands to clean Markdown/code-fence content with agent boilerplate stripped.
 */
@Composable
internal fun ThreadBoardWakeEventRow(
    id: String,
    wake: ThreadBoardWake,
    timestampLabel: String,
    onCopy: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    onOpenBoard: (() -> Unit)? = null,
    boardFlow: StateFlow<Wave11FBoardBinding?>? = null,
    attachments: List<ComposerAttachment> = emptyList(),
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var expanded by rememberSaveable(id) { mutableStateOf(false) }
    val openBoardLabel = stringResource(R.string.thread_board_wake_open_board)
    val activeBoardId = boardFlow?.collectAsStateWithLifecycle()?.value?.boardId
    val effectiveOpenBoard: (() -> Unit)? = when {
        onOpenBoard == null -> null
        boardFlow == null -> onOpenBoard
        !activeBoardId.isNullOrBlank() && !wake.boardId.isNullOrBlank() && activeBoardId == wake.boardId -> onOpenBoard
        else -> null
    }
    val hasExpandableBody = wake.body.isNotBlank() || attachments.isNotEmpty()

    Surface(
        shape = RoundedCornerShape(EventCardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
        modifier = modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp)
            .animateContentSize(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = if (!expanded && wake.summary.isNotBlank()) 2.dp else 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.GridView,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(15.dp),
                )
                if (effectiveOpenBoard != null) {
                    Row(
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .clip(RoundedCornerShape(6.dp))
                            .testTag("thread-board-wake-open-$id")
                            .clickable(role = Role.Button, onClick = effectiveOpenBoard)
                            .semantics { contentDescription = openBoardLabel }
                            .padding(horizontal = 2.dp, vertical = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = stringResource(R.string.thread_board_wake_title),
                            style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(12.dp),
                        )
                    }
                } else {
                    Text(
                        text = stringResource(R.string.thread_board_wake_title),
                        style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier
                            .weight(1f)
                            .then(
                                if (hasExpandableBody) Modifier.clickable(role = Role.Button) { expanded = !expanded } else Modifier,
                            ),
                    )
                }
                if (timestampLabel.isNotBlank()) {
                    Text(
                        text = timestampLabel,
                        style = GoatTokens.TabularNumericStyle.copy(fontSize = 12.sp),
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
                if (hasExpandableBody) {
                    Box(
                        modifier = Modifier
                            .size(GoatTokens.MinTouchTarget)
                            .clip(CircleShape)
                            .testTag("thread-board-wake-card-$id")
                            .clickable(role = Role.Button) { expanded = !expanded },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            }
            if (!expanded && wake.summary.isNotBlank()) {
                Text(
                    text = wake.summary,
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(role = Role.Button) { expanded = true }
                        .padding(start = 14.dp, end = 14.dp, top = 2.dp, bottom = 10.dp),
                )
            }

            if (expanded) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 14.dp, end = 14.dp, bottom = 12.dp, top = 2.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (wake.body.isNotBlank()) {
                        MarkdownMessageBody(
                            markdown = wake.body,
                            onCopyCode = onCopy,
                            onOpenThreadLink = onOpenThreadLink,
                            inCardContainer = true,
                        )
                    }
                    if (attachments.isNotEmpty()) {
                        ThreadAttachmentStrip(attachments)
                    }
                    if (onOpenBoard != null) {
                        Row(
                            modifier = Modifier
                                .clip(RoundedCornerShape(6.dp))
                                .clickable(role = Role.Button, onClick = onOpenBoard)
                                .padding(vertical = 2.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Text(
                                text = openBoardLabel,
                                style = MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.Medium),
                                color = colors.focus,
                            )
                            Icon(
                                imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                                contentDescription = null,
                                tint = colors.focus,
                                modifier = Modifier.size(12.dp),
                            )
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun EventCapsuleTag(text: String, color: Color) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .clip(CircleShape)
            .background(colors.groupedCard)
            .padding(horizontal = 7.dp, vertical = 2.dp),
    ) {
        Text(
            text = text,
            fontSize = 12.sp,
            lineHeight = 16.sp,
            fontWeight = FontWeight.Medium,
            color = color,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
internal fun prWatchStatusLabel(status: PrWatchStatus): String = when (status) {
    PrWatchStatus.MERGED -> stringResource(R.string.thread_pr_watch_status_merged)
    PrWatchStatus.CLOSED -> stringResource(R.string.thread_pr_watch_status_closed)
    PrWatchStatus.STOPPED -> stringResource(R.string.thread_pr_watch_status_stopped)
    PrWatchStatus.CHECKS_FAILED -> stringResource(R.string.thread_pr_watch_status_checks_failed)
    PrWatchStatus.CONFLICT -> stringResource(R.string.thread_pr_watch_status_conflict)
    PrWatchStatus.QUEUE_REMOVED -> stringResource(R.string.thread_pr_watch_status_queue_removed)
    PrWatchStatus.REBASE -> stringResource(R.string.thread_pr_watch_status_rebase)
    PrWatchStatus.APPROVAL -> stringResource(R.string.thread_pr_watch_status_approval)
    PrWatchStatus.COMMENT -> stringResource(R.string.thread_pr_watch_status_comment)
    PrWatchStatus.CHECKS_PASSED -> stringResource(R.string.thread_pr_watch_status_checks_passed)
    PrWatchStatus.NO_CHECKS -> stringResource(R.string.thread_pr_watch_status_no_checks)
    PrWatchStatus.OTHER -> stringResource(R.string.thread_pr_watch_status_other)
}

@Composable
internal fun prWatchEventLabel(event: PrWatchEvent): String {
    val count = event.count ?: 0
    return when (event.kind) {
        PrWatchEventKind.CHECKS_PASSED -> when {
            event.count == null -> prWatchStatusLabel(PrWatchStatus.CHECKS_PASSED)
            event.required -> pluralStringResource(R.plurals.thread_pr_watch_required_checks_passed, count, count)
            else -> pluralStringResource(R.plurals.thread_pr_watch_checks_passed, count, count)
        }
        PrWatchEventKind.CHECKS_FAILED -> if (count == 0) {
            prWatchStatusLabel(PrWatchStatus.CHECKS_FAILED)
        } else {
            pluralStringResource(R.plurals.thread_pr_watch_checks_failed, count, count)
        }
        PrWatchEventKind.COMMENT -> pluralStringResource(R.plurals.thread_pr_watch_new_comments, count, count)
        PrWatchEventKind.APPROVAL -> pluralStringResource(R.plurals.thread_pr_watch_approvals, count, count)
        PrWatchEventKind.CONFLICT -> stringResource(R.string.thread_pr_watch_conflicts_with, event.base.orEmpty())
        PrWatchEventKind.REBASE -> stringResource(R.string.thread_pr_watch_rebase_onto, event.base.orEmpty())
        PrWatchEventKind.QUEUE_REMOVED -> stringResource(R.string.thread_pr_watch_queue_removed_detail)
        PrWatchEventKind.NO_CHECKS -> if (event.count == null) {
            stringResource(R.string.thread_pr_watch_no_checks_detail)
        } else {
            pluralStringResource(R.plurals.thread_pr_watch_no_checks_after, count, count)
        }
        PrWatchEventKind.OTHER -> event.text?.takeIf { it.isNotBlank() } ?: prWatchStatusLabel(PrWatchStatus.OTHER)
    }
}

@Composable
internal fun prWatchSummaryLabel(wake: PrWatchWake): String = when (val summary = ThreadPrWatchParser.summarize(wake)) {
    is PrWatchSummary.Single -> {
        val item = summary.item
        val fresh = ThreadPrWatchParser.freshEvents(item)
        val status = if (item.status == PrWatchStatus.MERGED || item.status == PrWatchStatus.CLOSED || fresh.isEmpty()) {
            prWatchStatusLabel(item.status)
        } else {
            fresh.map { prWatchEventLabel(it) }.joinToString(", ")
        }
        "${stringResource(R.string.thread_pr_watch_pr_ref, item.number)} · $status"
    }
    is PrWatchSummary.Batch -> {
        val groups = summary.groups.map { group ->
            val label = prWatchStatusLabel(group.status)
            if (group.numbers.size > 4) {
                "$label (${group.numbers.size})"
            } else {
                "$label ${group.numbers.joinToString(", ") { "#$it" }}"
            }
        }
        val head = pluralStringResource(R.plurals.thread_pr_watch_updates_count, summary.total, summary.total)
        "$head · ${groups.joinToString(", ")}"
    }
}
