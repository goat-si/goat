package si.goat.mobile.features.threads.list

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.CallSplit
import androidx.compose.material.icons.automirrored.outlined.MergeType
import androidx.compose.material.icons.automirrored.outlined.ScheduleSend
import androidx.compose.material.icons.outlined.AccountTree
import androidx.compose.material.icons.outlined.ChatBubbleOutline
import androidx.compose.material.icons.outlined.CloudOff
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.EditNote
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.outlined.GppMaybe
import androidx.compose.material.icons.outlined.HourglassTop
import androidx.compose.material.icons.outlined.Layers
import androidx.compose.material.icons.outlined.PersonOutline
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.core.models.PullRequestBadgeState
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.threads.ThreadChildKindBadge
import si.goat.mobile.features.threads.detail.ThreadAutoReviewBadge
import si.goat.mobile.features.threads.ThreadHistoryArchive
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.designsystem.components.GoatConfirmDialog
import si.goat.mobile.designsystem.components.GoatListSectionHeader
import si.goat.mobile.designsystem.components.GoatProviderGlyph
import si.goat.mobile.designsystem.components.GoatSpinner
import si.goat.mobile.designsystem.components.GoatSwipeActionRow
import si.goat.mobile.designsystem.components.GoatSwipeActionSpec
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

@Composable
internal fun StatusWordBadge(
    word: ThreadStatusWord,
    durationLabel: String?,
    colors: GoatColorTokens,
    machineReachability: ThreadMachineReachability = ThreadMachineReachability.ONLINE,
) {
    val isOfflineWorking = word.status == ThreadListStatus.WORKING && machineReachability == ThreadMachineReachability.OFFLINE
    val tint = if (isOfflineWorking) {
        colors.foregroundMuted
    } else {
        when (word.tone) {
            ThreadStatusTone.WARNING -> colors.warning
            ThreadStatusTone.FOCUS -> colors.focus
            ThreadStatusTone.MUTED -> colors.foregroundMuted
            ThreadStatusTone.DANGER -> colors.danger
        }
    }
    val label = if (isOfflineWorking) {
        stringResource(R.string.common_offline)
    } else {
        stringResource(word.labelRes)
    }
    val showLiveSpinner = word.showsSpinner && machineReachability == ThreadMachineReachability.ONLINE
    val text = if (!isOfflineWorking && !durationLabel.isNullOrBlank()) "$label $durationLabel" else label
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            text = text,
            style = GoatTokens.TabularNumericStyle.copy(
                fontSize = 12.sp,
                fontWeight = FontWeight.Bold,
            ),
            color = tint,
            maxLines = 1,
        )
        if (showLiveSpinner) {
            GoatSpinner(
                modifier = Modifier.size(12.dp),
                strokeWidth = 1.5.dp,
                color = tint,
            )
        } else {
            val icon = when {
                isOfflineWorking -> Icons.Outlined.CloudOff
                word.status == ThreadListStatus.APPROVAL -> Icons.Outlined.GppMaybe
                word.status == ThreadListStatus.INPUT -> Icons.Outlined.ChatBubbleOutline
                word.status == ThreadListStatus.REQUEST -> Icons.Outlined.PersonOutline
                word.status == ThreadListStatus.WAITING -> Icons.Outlined.HourglassTop
                word.status == ThreadListStatus.FAILED || word.status == ThreadListStatus.LIMITED -> Icons.Outlined.ErrorOutline
                else -> Icons.Outlined.HourglassTop
            }
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(13.dp),
            )
        }
    }
}

/** Why the thread failed, what a search found in it, or where its history went. */
@Composable
internal fun RowScope.ThreadRowDetail(entry: ThreadListV2Entry.ThreadRow, colors: GoatColorTokens) {
    when {
        entry.lastError != null -> Text(
            text = entry.lastError,
            style = MaterialTheme.typography.bodySmall,
            color = if (entry.status == ThreadListStatus.LIMITED) colors.warning else colors.danger,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        entry.searchExcerpt != null -> Text(
            text = InlineMarkScanner.strip(entry.searchExcerpt, excerpt = true),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
    if (entry.lastError == null && entry.searchExcerpt == null && entry.historyArchive != null) {
        Text(
            text = stringResource(when (entry.historyArchive) {
                ThreadHistoryArchive.ARCHIVED -> R.string.thread_history_archived
                ThreadHistoryArchive.DELETED -> R.string.thread_history_deleted
            }),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundTertiary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
internal fun CardMetadataLine(
    entry: ThreadListV2Entry.ThreadRow,
    prControl: ThreadListV2PrControl?,
    colors: GoatColorTokens,
    onOpenPullRequest: (GoatRoute) -> Unit,
    showMachine: Boolean = true,
    narrowSidebar: Boolean = false,
) {
    val hasDetail = entry.lastError != null || entry.searchExcerpt != null || entry.historyArchive != null
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            modifier = Modifier.weight(1f).widthIn(min = if (narrowSidebar) 64.dp else 0.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            entry.childKind?.let { kind ->
                ThreadChildKindBadge(kind = kind, colors = colors)
            }
            if (entry.hasProject) {
                Icon(
                    imageVector = Icons.Outlined.Folder,
                    contentDescription = null,
                    tint = colors.foregroundTertiary,
                    modifier = Modifier.size(13.dp),
                )
            }
            if (entry.folderAndOriginLabel.isNotEmpty()) {
                Text(
                    text = entry.folderAndOriginLabel,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundTertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = if (hasDetail) Modifier.widthIn(max = 112.dp) else Modifier.weight(1f, fill = false),
                )
            }
            ThreadRowDetail(entry, colors)
            if (entry.showWorktreeGlyph) {
                Icon(
                    imageVector = Icons.Outlined.AccountTree,
                    contentDescription = null,
                    tint = colors.foregroundTertiary,
                    modifier = Modifier.size(12.dp),
                )
            }
        }

        if (entry.autoReviewActive) {
            ThreadAutoReviewBadge(active = true, colors = colors)
        }

        if (prControl != null) {
            val onPrClick = remember(prControl.route, onOpenPullRequest) {
                { onOpenPullRequest(prControl.route) }
            }
            ThreadPrControlButton(
                pr = prControl,
                colors = colors,
                onClick = onPrClick,
            )
        }

        if (showMachine && entry.machineLabel != null) {
            Row(
                modifier = Modifier.widthIn(max = if (narrowSidebar) 84.dp else 120.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Computer,
                    contentDescription = null,
                    tint = colors.foregroundTertiary,
                    modifier = Modifier.size(12.dp),
                )
                Text(
                    text = entry.machineLabel,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundTertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

/** What a tap on the pull request control does, in words. */
@Composable
internal fun threadPrActionLabel(pr: ThreadListV2PrControl): String {
    val stateLabel = stringResource(when {
        pr.isDraft -> R.string.thread_pr_draft
        pr.state == PullRequestBadgeState.OPEN -> R.string.thread_pr_open
        pr.state == PullRequestBadgeState.MERGED -> R.string.thread_pr_merged
        pr.state == PullRequestBadgeState.CLOSED -> R.string.thread_pr_closed
        else -> R.string.thread_pr_pending
    })
    val description = when {
        pr.isStack -> stringResource(R.string.thread_pr_stack, pr.linkedCount, stateLabel)
        pr.opensList -> stringResource(R.string.thread_pr_linked, pr.linkedCount, stateLabel)
        else -> stringResource(R.string.thread_pr_single, pr.number, stateLabel)
    }
    return stringResource(if (pr.opensList) R.string.thread_pr_show else R.string.thread_pr_open_action, description)
}

/**
 * Interactive pull-request control matching RN `thread-list-v2-items.tsx:1199-1238` and
 * `thread-pr-presentation.ts:37-137`. Only rendered when the navigator can open its destination.
 */
@Composable
internal fun ThreadPrControlButton(
    pr: ThreadListV2PrControl,
    colors: GoatColorTokens,
    onClick: () -> Unit,
) {
    val actionDescription = threadPrActionLabel(pr)
    val tint = when {
        pr.state == null || pr.isDraft -> colors.foregroundMuted
        pr.state == PullRequestBadgeState.OPEN -> colors.prOpen
        pr.state == PullRequestBadgeState.CLOSED -> colors.prClosed
        else -> colors.prMerged
    }
    val icon = when {
        pr.isStack -> Icons.Outlined.Layers
        pr.state == PullRequestBadgeState.MERGED -> Icons.AutoMirrored.Outlined.MergeType
        else -> Icons.AutoMirrored.Outlined.CallSplit
    }
    Row(
        modifier = Modifier
            .clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) {
                contentDescription = actionDescription
            }
            .padding(horizontal = 4.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(3.dp),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(12.dp),
        )
        Text(
            text = pr.label,
            style = GoatTokens.MonoStyle.copy(fontSize = 12.sp, lineHeight = 16.sp),
            color = tint,
            maxLines = 1,
        )
    }
}

/**
 * Pending draft / unsent row matching RN `ThreadListV2PendingRow`
 * (`features/threads/thread-list-v2-items.tsx:128-356`).
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun ThreadListV2PendingRow(
    entry: ThreadListV2Entry.PendingRow,
    onSelectDraft: () -> Unit,
    modifier: Modifier = Modifier,
    onDiscardDraft: (() -> Unit)? = null,
    swipeRevealed: Boolean = false,
    onSwipeRevealedChange: (Boolean) -> Unit = {},
    unsentCount: Int = 0,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    val draft = entry.draft
    var menuExpanded by remember(entry.key) { mutableStateOf(false) }
    // A full swipe would throw the words away in one fling, so it asks first. The revealed button is already a second tap.
    var confirmingDiscard by remember(entry.key) { mutableStateOf(false) }
    val deleteLabel = if (draft.isDraft) tr("Discard") else tr("Delete")
    val deleteSwipe = remember(onDiscardDraft, deleteLabel, draft.title) {
        onDiscardDraft?.let { discard ->
            GoatSwipeActionSpec(
                label = deleteLabel,
                icon = Icons.Outlined.DeleteOutline,
                accessibilityLabel = "$deleteLabel ${draft.title}",
                destructive = true,
                isPrimary = true,
                onClick = discard,
            )
        }
    }
    val onFullSwipeCommit = remember(onDiscardDraft) {
        {
            if (onDiscardDraft != null) confirmingDiscard = true
            Unit
        }
    }
    if (confirmingDiscard && onDiscardDraft != null) {
        GoatConfirmDialog(
            title = stringResource(if (draft.isDraft) R.string.hb_swipe_discard_draft_title else R.string.hb_swipe_delete_unsent_title),
            message = stringResource(R.string.hb_swipe_discard_message),
            confirmLabel = stringResource(if (draft.isDraft) R.string.hb_swipe_discard else R.string.hb_swipe_delete),
            dismissLabel = stringResource(R.string.action_cancel),
            onConfirm = {
                confirmingDiscard = false
                onDiscardDraft()
            },
            onDismiss = { confirmingDiscard = false },
        )
    }
    val onRowClick = remember(swipeRevealed, onSwipeRevealedChange, onSelectDraft) {
        { if (swipeRevealed) onSwipeRevealedChange(false) else onSelectDraft() }
    }
    val onRowLongClick: (() -> Unit)? = remember(onDiscardDraft, swipeRevealed, onSwipeRevealedChange) {
        if (onDiscardDraft != null) {
            {
                if (swipeRevealed) onSwipeRevealedChange(false)
                menuExpanded = true
            }
        } else {
            null
        }
    }
    val meta = remember(draft.projectName, draft.environmentLabel) {
        listOfNotNull(
            draft.projectName.takeIf { it.isNotBlank() },
            draft.environmentLabel?.takeIf { it.isNotBlank() },
        ).joinToString(" · ")
    }

    Column(
        modifier = modifier
            .fillMaxWidth()
            .background(colors.screen),
    ) {
        if (entry.showPendingDivider) {
            GoatListSectionHeader(label = if (unsentCount > 0) tr("Unsent ($unsentCount)") else tr("Unsent"))
        }
        GoatSwipeActionRow(
            enabled = deleteSwipe != null,
            primaryAction = deleteSwipe,
            secondaryAction = null,
            compact = false,
            revealed = swipeRevealed,
            onRevealedChange = onSwipeRevealedChange,
            onFullSwipeCommit = onFullSwipeCommit,
        ) {
            Box(modifier = Modifier.fillMaxWidth()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.screen)
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .combinedClickable(
                            role = Role.Button,
                            onClick = onRowClick,
                            onLongClick = onRowLongClick,
                        )
                        .padding(horizontal = 20.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Icon(
                            imageVector = if (draft.isDraft) Icons.Outlined.EditNote else Icons.AutoMirrored.Outlined.ScheduleSend,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(15.dp),
                        )
                        Text(
                            text = draft.title,
                            style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            text = if (draft.isDraft) tr("Draft") else tr("Queued"),
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                        )
                    }
                    if (meta.isNotEmpty()) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Folder,
                                contentDescription = null,
                                tint = colors.foregroundTertiary,
                                modifier = Modifier.size(13.dp),
                            )
                            Text(
                                text = meta,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundTertiary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
                if (menuExpanded && onDiscardDraft != null) {
                    DropdownMenu(
                        expanded = true,
                        onDismissRequest = { menuExpanded = false },
                        containerColor = colors.card,
                    ) {
                        DropdownMenuItem(
                            text = { Text(deleteLabel, color = colors.danger) },
                            leadingIcon = {
                                Icon(
                                    imageVector = Icons.Outlined.DeleteOutline,
                                    contentDescription = null,
                                    tint = colors.danger,
                                    modifier = Modifier.size(18.dp),
                                )
                            },
                            onClick = {
                                menuExpanded = false
                                onDiscardDraft()
                            },
                        )
                    }
                }
            }
        }
        if (entry.showTrailingDivider) {
            HorizontalDivider(
                modifier = Modifier.padding(start = 20.dp),
                thickness = GoatTokens.BorderWidth,
                color = colors.divider,
            )
        }
    }
}

@Composable
internal fun ProviderMark(
    providerId: String?,
    providerHistory: List<String>,
    tint: Color,
) {
    if (providerId.isNullOrBlank()) return
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(2.dp),
    ) {
        if (providerHistory.size > 1) {
            for (index in 0 until providerHistory.lastIndex) {
                GoatProviderGlyph(
                    provider = providerHistory[index],
                    size = 12.dp,
                    tint = tint,
                    modifier = Modifier.alpha(0.35f),
                )
            }
        }
        GoatProviderGlyph(
            provider = providerId,
            size = 14.dp,
            tint = tint,
        )
    }
}
