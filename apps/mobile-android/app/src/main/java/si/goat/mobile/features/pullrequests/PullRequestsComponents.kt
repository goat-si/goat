package si.goat.mobile.features.pullrequests

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.ArrowDropDown
import androidx.compose.material.icons.rounded.CallMerge
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Notifications
import androidx.compose.material.icons.rounded.NotificationsNone
import androidx.compose.material.icons.rounded.RemoveCircleOutline
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.PrCheckConclusion
import si.goat.mobile.core.PrCheckRollupState
import si.goat.mobile.core.PrCheckStatus
import si.goat.mobile.core.PrDetailItem
import si.goat.mobile.core.PrMergeMethod
import si.goat.mobile.core.PrMergeableState
import si.goat.mobile.core.PrState
import si.goat.mobile.core.PrSummaryItem
import si.goat.mobile.features.diffviewer.DiffReviewCommentCard
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Semantic Pull Request status badge strictly observing the >= 12sp typography floor (`labelMedium`).
 */
@Composable
fun PrStatusBadge(state: PrState) {
    val colors = GoatTheme.colors
    val (fg, bg) = when (state) {
        PrState.OPEN -> colors.prOpen to colors.prOpenSurface
        PrState.MERGED -> colors.prMerged to colors.prMergedSurface
        PrState.CLOSED -> colors.prClosed to colors.prClosedSurface
        PrState.DRAFT -> colors.prDraft to colors.prDraftSurface
    }
    Surface(
        shape = RoundedCornerShape(8.dp),
        color = bg,
    ) {
        Text(
            text = state.label,
            style = MaterialTheme.typography.labelMedium,
            color = fg,
            maxLines = 1,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
        )
    }
}

/**
 * Flat borderless PR row inside one unified hairline-bordered list container (PHIL-01, PHIL-02,
 * PHIL-03 pure monochrome watch action and quiet passing-checks text).
 */
@Composable
fun PrListRowCard(
    summary: PrSummaryItem,
    isFirst: Boolean,
    isLast: Boolean,
    onTap: () -> Unit,
    onToggleWatch: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val checksColor = when (summary.checkRollup.state) {
        PrCheckRollupState.FAILING -> colors.danger
        PrCheckRollupState.PENDING -> colors.warning
        PrCheckRollupState.PASSING,
        PrCheckRollupState.CANCELLED,
        PrCheckRollupState.EMPTY,
        -> colors.foregroundMuted
    }
    val rowShape = prGroupedRowShape(isFirst = isFirst, isLast = isLast, radius = GoatTokens.CardRadius)

    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(rowShape)
            .background(colors.card)
            .drawPrGroupedFrameOverlay(
                borderColor = colors.border,
                drawTop = isFirst,
                drawBottom = isLast,
                radius = GoatTokens.CardRadius,
            ),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .clickable(onClick = onTap)
                .padding(start = 14.dp, end = 4.dp, top = 12.dp, bottom = 12.dp),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    PrStatusBadge(summary.state)
                    Text("#${summary.number}", style = GoatTokens.TabularNumericStyle, color = colors.foregroundMuted)
                    Text(
                        text = summary.repo,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Text(
                    text = summary.title,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(
                        text = humanizeRollupSummary(summary.checkRollup),
                        style = GoatTokens.TabularNumericStyle,
                        color = checksColor,
                    )
                    Text(
                        text = "${summary.changedFilesCount} files",
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                    )
                    Text("+${summary.additions}", style = GoatTokens.TabularNumericStyle, color = colors.diffAddForeground)
                    Text("-${summary.deletions}", style = GoatTokens.TabularNumericStyle, color = colors.diffRemoveForeground)
                }
            }
            IconButton(
                onClick = onToggleWatch,
                modifier = Modifier
                    .size(GoatTokens.MinTouchTarget)
                    .semantics {
                        stateDescription = if (summary.watched) "Watching" else "Not watching"
                    },
            ) {
                Icon(
                    imageVector = if (summary.watched) Icons.Rounded.Notifications else Icons.Rounded.NotificationsNone,
                    contentDescription = if (summary.watched) "Unwatch PR #${summary.number}" else "Watch PR #${summary.number}",
                    tint = if (summary.watched) colors.foreground else colors.foregroundTertiary,
                )
            }
        }
        if (!isLast) {
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        }
    }
}

@Composable
private fun PrMergeMethodDropdown(
    selectedMethod: PrMergeMethod,
    enabled: Boolean,
    onSelectMethod: (PrMergeMethod) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }

    Box(modifier = modifier) {
        Surface(
            onClick = { if (enabled) expanded = true },
            enabled = enabled,
            shape = RoundedCornerShape(12.dp),
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier
                .widthIn(min = 104.dp)
                .heightIn(min = GoatTokens.MinTouchTarget)
                .semantics { stateDescription = selectedMethod.label },
        ) {
            Row(
                modifier = Modifier.padding(start = 12.dp, end = 8.dp, top = 12.dp, bottom = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = selectedMethod.label,
                    style = MaterialTheme.typography.labelLarge,
                    color = if (enabled) colors.foreground else colors.foregroundTertiary,
                    maxLines = 1,
                )
                Icon(
                    imageVector = Icons.Rounded.ArrowDropDown,
                    contentDescription = "Select merge method",
                    tint = if (enabled) colors.foregroundMuted else colors.foregroundTertiary,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
        DropdownMenu(
            expanded = expanded,
            onDismissRequest = { expanded = false },
            containerColor = colors.card,
        ) {
            for (method in PrMergeMethod.entries) {
                val isCurrent = method == selectedMethod
                DropdownMenuItem(
                    text = {
                        Text(
                            text = if (isCurrent) "${method.label}  ✓" else method.label,
                            style = MaterialTheme.typography.labelLarge,
                            color = colors.foreground,
                            fontWeight = if (isCurrent) FontWeight.SemiBold else FontWeight.Normal,
                        )
                    },
                    onClick = {
                        expanded = false
                        onSelectMethod(method)
                    },
                )
            }
        }
    }
}

@Composable
fun PrDetailOverlayScreen(
    state: PullRequestsUiState,
    viewModel: PullRequestsViewModel,
    onInspectDiff: (PrDetailItem) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val pending = state.pendingConfirmation
    if (pending != null) {
        AlertDialog(
            onDismissRequest = viewModel::cancelConfirmation,
            containerColor = colors.card,
            title = { Text(pending.title, color = colors.foreground) },
            text = {
                Text(
                    "Verified head SHA ${pending.shortSha}. Action fails closed if remote head changed.",
                    color = colors.foregroundMuted,
                )
            },
            confirmButton = {
                TextButton(onClick = viewModel::confirmPendingAction) {
                    Text(
                        text = pending.confirmButtonTitle,
                        color = if (pending.isDestructive) colors.danger else colors.primary,
                    )
                }
            },
            dismissButton = {
                TextButton(onClick = viewModel::cancelConfirmation) {
                    Text("Cancel", color = colors.foreground)
                }
            },
        )
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .imePadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(GoatTokens.HeaderRowHeight)
                .padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = viewModel::closeDetail, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.AutoMirrored.Rounded.ArrowBack, contentDescription = "Close detail", tint = colors.foreground)
            }
            Text(
                text = state.activeDetail?.let { "PR #${it.summary.number}" } ?: "Pull Request",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f).padding(horizontal = 8.dp),
            )
        }
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        // Pinned outside LazyColumn and scoped to the open PR so late feedback for another PR never bleeds in.
        val scopedMessage = state.visibleDetailActionMessage
        if (scopedMessage != null) {
            Box(modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
                GoatFeedbackBanner(
                    message = scopedMessage,
                    isWarning = state.actionMessageTone == PrFeedbackTone.WARNING,
                    isDanger = state.actionMessageTone == PrFeedbackTone.DANGER,
                    onDismiss = viewModel::dismissActionMessage,
                )
            }
        }

        when (val dState = state.detailState) {
            is PullRequestDetailLoadState.Idle, is PullRequestDetailLoadState.Loading -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.CallMerge,
                    headline = "Loading pull request",
                    detail = "Fetching checks and review history.",
                    isLoading = true,
                )
            }
            is PullRequestDetailLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.Warning,
                    headline = "Could not load PR",
                    detail = dState.message,
                    primaryLabel = "Retry",
                    onPrimaryClick = { state.selectedPrId?.let(viewModel::openDetail) },
                )
            }
            is PullRequestDetailLoadState.Loaded -> {
                val detail = dState.detail
                val s = detail.summary
                val blockedReason = viewModel.mergeGuardFailureReason(detail)
                val mergeableLabel = humanizeMergeableLabel(s.state, s.mergeable)

                LazyColumn(
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    modifier = Modifier.weight(1f).fillMaxWidth(),
                ) {
                    item(key = "pr-summary") {
                        Surface(
                            shape = RoundedCornerShape(GoatTokens.CardRadius),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    PrStatusBadge(s.state)
                                    if (mergeableLabel != null) {
                                        val isBlockedState = s.mergeable == PrMergeableState.CONFLICTING ||
                                            s.mergeable == PrMergeableState.BLOCKED ||
                                            s.mergeable == PrMergeableState.BEHIND
                                        Text(
                                            text = mergeableLabel,
                                            style = MaterialTheme.typography.labelMedium,
                                            color = if (isBlockedState) colors.warning else colors.foregroundMuted,
                                            modifier = Modifier.weight(1f),
                                        )
                                    } else {
                                        Box(modifier = Modifier.weight(1f))
                                    }
                                    Text(s.headSha.take(7), style = GoatTokens.MonoStyle, color = colors.foregroundMuted)
                                }
                                Text(s.title, style = MaterialTheme.typography.titleLarge, color = colors.foreground)
                                Text(
                                    "${s.headRef} → ${s.baseRef} · by ${s.author}",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                )
                                if (detail.body.isNotEmpty()) {
                                    Text(detail.body, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                                }
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    Button(
                                        onClick = { onInspectDiff(detail) },
                                        shape = RoundedCornerShape(12.dp),
                                        colors = ButtonDefaults.buttonColors(
                                            containerColor = colors.primary,
                                            contentColor = colors.onPrimary,
                                        ),
                                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                    ) {
                                        Text("Inspect Diff (${s.changedFilesCount} files)")
                                    }
                                    OutlinedButton(
                                        onClick = { viewModel.toggleWatch(s.prId, s.watched) },
                                        shape = RoundedCornerShape(12.dp),
                                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                    ) {
                                        Text(if (s.watched) "Watching" else "Watch", color = colors.foreground)
                                    }
                                }
                            }
                        }
                    }

                    item(key = "pr-checks") {
                        Surface(
                            shape = RoundedCornerShape(GoatTokens.CardRadius),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                Text(
                                    text = "Checks · ${humanizeRollupSummary(s.checkRollup)}",
                                    style = MaterialTheme.typography.titleMedium.copy(
                                        fontFeatureSettings = GoatTokens.TabularFontFeature,
                                    ),
                                    color = colors.foreground,
                                )
                                if (detail.checks.isEmpty()) {
                                    Text("No check runs reported yet.", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                } else {
                                    detail.checks.forEachIndexed { index, check ->
                                        if (index > 0) {
                                            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                                        }
                                        val (icon, tint) = when {
                                            check.status == PrCheckStatus.QUEUED || check.status == PrCheckStatus.IN_PROGRESS ->
                                                Icons.Rounded.Schedule to colors.warning
                                            check.conclusion == PrCheckConclusion.SUCCESS ->
                                                Icons.Rounded.CheckCircle to colors.statusOnline
                                            check.conclusion == PrCheckConclusion.FAILURE ||
                                                check.conclusion == PrCheckConclusion.TIMED_OUT ||
                                                check.conclusion == PrCheckConclusion.ACTION_REQUIRED ->
                                                Icons.Rounded.ErrorOutline to colors.danger
                                            check.conclusion == PrCheckConclusion.PENDING ->
                                                Icons.Rounded.Schedule to colors.warning
                                            else -> Icons.Rounded.RemoveCircleOutline to colors.foregroundMuted
                                        }
                                        val humanized = humanizeCheckLabel(check.status, check.conclusion)
                                        Row(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .padding(vertical = 2.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        ) {
                                            Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(18.dp))
                                            Text(
                                                text = check.name,
                                                style = MaterialTheme.typography.bodyMedium,
                                                color = colors.foreground,
                                                modifier = Modifier.weight(1f),
                                            )
                                            Text(
                                                text = humanized,
                                                style = MaterialTheme.typography.bodySmall,
                                                color = colors.foregroundMuted,
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }

                    item(key = "pr-reviews") {
                        Surface(
                            shape = RoundedCornerShape(GoatTokens.CardRadius),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                Text(
                                    text = "Reviews & Comments (${detail.reviewComments.size})",
                                    style = MaterialTheme.typography.titleMedium.copy(
                                        fontFeatureSettings = GoatTokens.TabularFontFeature,
                                    ),
                                    color = colors.foreground,
                                )
                                if (detail.reviewComments.isEmpty()) {
                                    Text("No review comments yet.", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                } else {
                                    // PHIL-01: flat hairline-separated rows inside one container (zero nested bordered cards).
                                    detail.reviewComments.forEachIndexed { index, comment ->
                                        if (index > 0) {
                                            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                                        }
                                        DiffReviewCommentCard(comment = comment)
                                    }
                                }
                            }
                        }
                    }

                    item(key = "pr-actions") {
                        Surface(
                            shape = RoundedCornerShape(GoatTokens.CardRadius),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                                Text("Actions", style = MaterialTheme.typography.titleMedium, color = colors.foreground)

                                // Group 1: Dedicated Merge row so compact viewports and large fonts never squeeze Merge.
                                if (blockedReason != null) {
                                    Text(blockedReason, style = MaterialTheme.typography.bodySmall, color = colors.warning)
                                }
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    PrMergeMethodDropdown(
                                        selectedMethod = state.selectedMergeMethod,
                                        enabled = !state.isPerformingAction && s.state == PrState.OPEN,
                                        onSelectMethod = viewModel::selectMergeMethod,
                                    )
                                    Button(
                                        onClick = viewModel::requestMergeConfirmation,
                                        enabled = blockedReason == null && !state.isPerformingAction,
                                        shape = RoundedCornerShape(12.dp),
                                        colors = ButtonDefaults.buttonColors(
                                            containerColor = colors.primary,
                                            contentColor = colors.onPrimary,
                                        ),
                                        modifier = Modifier
                                            .weight(1f)
                                            .widthIn(min = 120.dp)
                                            .heightIn(min = GoatTokens.MinTouchTarget),
                                    ) {
                                        Text("${state.selectedMergeMethod.label} Merge", maxLines = 1, overflow = TextOverflow.Ellipsis)
                                    }
                                }
                                OutlinedButton(
                                    onClick = viewModel::requestApproveConfirmation,
                                    enabled = !state.isPerformingAction,
                                    shape = RoundedCornerShape(12.dp),
                                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .heightIn(min = GoatTokens.MinTouchTarget),
                                ) {
                                    Text("Approve", color = colors.foreground)
                                }

                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

                                // Group 2: Review feedback composer + Request Changes (busy-guarded in IME action too).
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    OutlinedTextField(
                                        value = state.reviewFeedbackDraft,
                                        onValueChange = viewModel::updateReviewFeedbackDraft,
                                        singleLine = true,
                                        placeholder = { Text("Feedback for Request Changes…", color = colors.foregroundTertiary) },
                                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                                        keyboardActions = KeyboardActions(
                                            onSend = {
                                                if (!state.isPerformingAction) {
                                                    viewModel.requestChangesConfirmation()
                                                }
                                            },
                                        ),
                                        shape = RoundedCornerShape(10.dp),
                                        colors = OutlinedTextFieldDefaults.colors(
                                            focusedBorderColor = colors.focus,
                                            unfocusedBorderColor = colors.border,
                                            focusedTextColor = colors.foreground,
                                            unfocusedTextColor = colors.foreground,
                                        ),
                                        modifier = Modifier.weight(1f),
                                    )
                                    OutlinedButton(
                                        onClick = viewModel::requestChangesConfirmation,
                                        enabled = !state.isPerformingAction,
                                        shape = RoundedCornerShape(12.dp),
                                        border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
                                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                    ) {
                                        Text("Request Changes", color = colors.danger)
                                    }
                                }

                                // Group 3: Close / Reopen lifecycle action (PHIL-04 invariant slot, dimmed when merged).
                                val lifecycleEnabled = s.state != PrState.MERGED && !state.isPerformingAction
                                val lifecycleLabel = when (s.state) {
                                    PrState.CLOSED -> "Reopen PR"
                                    PrState.MERGED -> "Merged"
                                    PrState.OPEN, PrState.DRAFT -> "Close PR"
                                }
                                OutlinedButton(
                                    onClick = viewModel::requestCloseOrReopenConfirmation,
                                    enabled = lifecycleEnabled,
                                    shape = RoundedCornerShape(12.dp),
                                    border = BorderStroke(
                                        GoatTokens.BorderWidth,
                                        when {
                                            !lifecycleEnabled -> colors.border
                                            s.state == PrState.CLOSED -> colors.border
                                            else -> colors.dangerBorder
                                        },
                                    ),
                                    modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                                ) {
                                    Text(
                                        text = lifecycleLabel,
                                        color = when {
                                            !lifecycleEnabled -> colors.foregroundTertiary
                                            s.state == PrState.CLOSED -> colors.foreground
                                            else -> colors.danger
                                        },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

private fun prGroupedRowShape(isFirst: Boolean, isLast: Boolean, radius: Dp): Shape =
    RoundedCornerShape(
        topStart = if (isFirst) radius else 0.dp,
        topEnd = if (isFirst) radius else 0.dp,
        bottomStart = if (isLast) radius else 0.dp,
        bottomEnd = if (isLast) radius else 0.dp,
    )

private fun Modifier.drawPrGroupedFrameOverlay(
    borderColor: Color,
    drawTop: Boolean,
    drawBottom: Boolean,
    radius: Dp,
): Modifier = drawWithContent {
    drawContent()
    val stroke = GoatTokens.BorderWidth.toPx()
    val half = stroke / 2f
    val r = radius.toPx().coerceAtMost(minOf(size.width, size.height) / 2f)
    val left = half
    val right = size.width - half
    val top = half
    val bottom = size.height - half
    val style = Stroke(width = stroke)

    if (drawTop && drawBottom) {
        val path = Path().apply {
            addRoundRect(RoundRect(left, top, right, bottom, r, r))
        }
        drawPath(path, color = borderColor, style = style)
        return@drawWithContent
    }

    val topOffset = if (drawTop) r else 0f
    val bottomOffset = if (drawBottom) r else 0f

    if (drawTop) {
        val topPath = Path().apply {
            moveTo(left, top + r)
            arcTo(Rect(left, top, left + 2f * r, top + 2f * r), 180f, 90f, false)
            lineTo(right - r, top)
            arcTo(Rect(right - 2f * r, top, right, top + 2f * r), 270f, 90f, false)
        }
        drawPath(topPath, color = borderColor, style = style)
    }

    if (drawBottom) {
        val bottomPath = Path().apply {
            moveTo(right, bottom - r)
            arcTo(Rect(right - 2f * r, bottom - 2f * r, right, bottom), 0f, 90f, false)
            lineTo(left + r, bottom)
            arcTo(Rect(left, bottom - 2f * r, left + 2f * r, bottom), 90f, 90f, false)
        }
        drawPath(bottomPath, color = borderColor, style = style)
    }

    drawLine(borderColor, Offset(left, topOffset), Offset(left, size.height - bottomOffset), strokeWidth = stroke)
    drawLine(borderColor, Offset(right, topOffset), Offset(right, size.height - bottomOffset), strokeWidth = stroke)
}
