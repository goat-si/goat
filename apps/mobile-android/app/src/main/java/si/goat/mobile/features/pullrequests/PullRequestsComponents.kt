package si.goat.mobile.features.pullrequests

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.PrCheckConclusion
import si.goat.mobile.core.PrCheckRollupState
import si.goat.mobile.core.PrDetailItem
import si.goat.mobile.core.PrMergeMethod
import si.goat.mobile.core.PrMergeableState
import si.goat.mobile.core.PrState
import si.goat.mobile.core.PrSummaryItem
import si.goat.mobile.features.diffviewer.DiffReviewCommentCard
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
fun PrStatusBadge(state: PrState) {
    val colors = GoatTheme.colors
    val (fg, bg) = when (state) {
        PrState.OPEN -> colors.prOpen to colors.prOpenSurface
        PrState.MERGED -> colors.prMerged to colors.prMergedSurface
        PrState.CLOSED -> colors.prClosed to colors.prClosedSurface
        PrState.DRAFT -> colors.prDraft to colors.prDraftSurface
    }
    GoatSemanticBadge(label = state.label, containerColor = bg, contentColor = fg, dotColor = fg)
}

@Composable
fun PrListRowCard(
    summary: PrSummaryItem,
    onTap: () -> Unit,
    onToggleWatch: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val checksColor = when (summary.checkRollup.state) {
        PrCheckRollupState.PASSING -> colors.statusOnline
        PrCheckRollupState.FAILING -> colors.danger
        PrCheckRollupState.PENDING -> colors.warning
        PrCheckRollupState.CANCELLED, PrCheckRollupState.EMPTY -> colors.foregroundMuted
    }
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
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
                        text = "${summary.checkRollup.passed}/${summary.checkRollup.total} checks",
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
            IconButton(onClick = onToggleWatch, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(
                    imageVector = if (summary.watched) Icons.Rounded.Notifications else Icons.Rounded.NotificationsNone,
                    contentDescription = if (summary.watched) "Unwatch pull request" else "Watch pull request",
                    tint = if (summary.watched) colors.focus else colors.foregroundMuted,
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
            .navigationBarsPadding(),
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
                LazyColumn(
                    contentPadding = PaddingValues(16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    modifier = Modifier.fillMaxSize(),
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
                                    Text(
                                        text = s.mergeable.label,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = if (s.mergeable == PrMergeableState.MERGEABLE) colors.statusOnline else colors.warning,
                                        modifier = Modifier.weight(1f),
                                    )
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

                    if (state.actionMessage != null) {
                        item(key = "pr-detail-action-banner") {
                            GoatFeedbackBanner(message = state.actionMessage.orEmpty(), isWarning = true)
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
                                    text = "Checks (${s.checkRollup.passed}/${s.checkRollup.total}) · ${s.checkRollup.state.label}",
                                    style = MaterialTheme.typography.titleMedium.copy(
                                        fontFeatureSettings = GoatTokens.TabularFontFeature,
                                    ),
                                    color = colors.foreground,
                                )
                                if (detail.checks.isEmpty()) {
                                    Text("No check runs reported yet.", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                } else {
                                    for (check in detail.checks) {
                                        val (icon, tint) = when (check.conclusion) {
                                            PrCheckConclusion.SUCCESS -> Icons.Rounded.CheckCircle to colors.statusOnline
                                            PrCheckConclusion.FAILURE,
                                            PrCheckConclusion.TIMED_OUT,
                                            PrCheckConclusion.ACTION_REQUIRED,
                                            -> Icons.Rounded.ErrorOutline to colors.danger
                                            PrCheckConclusion.PENDING -> Icons.Rounded.Schedule to colors.warning
                                            else -> Icons.Rounded.RemoveCircleOutline to colors.foregroundMuted
                                        }
                                        Row(
                                            modifier = Modifier.fillMaxWidth(),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                                        ) {
                                            Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(18.dp))
                                            Text(check.name, style = MaterialTheme.typography.bodyMedium, color = colors.foreground, modifier = Modifier.weight(1f))
                                            Text(check.conclusion.label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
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
                            Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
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
                                    for (comment in detail.reviewComments) {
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
                            Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                                Text("Actions", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    for (method in PrMergeMethod.entries) {
                                        GoatFilterPill(
                                            label = method.label,
                                            selected = state.selectedMergeMethod == method,
                                            onClick = { viewModel.selectMergeMethod(method) },
                                        )
                                    }
                                }
                                if (blockedReason != null) {
                                    Text(blockedReason, style = MaterialTheme.typography.bodySmall, color = colors.warning)
                                }
                                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                    Button(
                                        onClick = viewModel::requestMergeConfirmation,
                                        enabled = blockedReason == null && !state.isPerformingAction,
                                        shape = RoundedCornerShape(12.dp),
                                        colors = ButtonDefaults.buttonColors(
                                            containerColor = colors.primary,
                                            contentColor = colors.onPrimary,
                                        ),
                                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                    ) {
                                        Text("${state.selectedMergeMethod.label} Merge")
                                    }
                                    OutlinedButton(
                                        onClick = viewModel::requestApproveConfirmation,
                                        enabled = !state.isPerformingAction,
                                        shape = RoundedCornerShape(12.dp),
                                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                                        modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                    ) {
                                        Text("Approve", color = colors.foreground)
                                    }
                                }
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    OutlinedTextField(
                                        value = state.reviewFeedbackDraft,
                                        onValueChange = viewModel::updateReviewFeedbackDraft,
                                        singleLine = true,
                                        placeholder = { Text("Feedback for Request Changes…", color = colors.foregroundTertiary) },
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
                                if (s.state != PrState.MERGED) {
                                    OutlinedButton(
                                        onClick = viewModel::requestCloseOrReopenConfirmation,
                                        enabled = !state.isPerformingAction,
                                        shape = RoundedCornerShape(12.dp),
                                        border = BorderStroke(
                                            GoatTokens.BorderWidth,
                                            if (s.state == PrState.CLOSED) colors.border else colors.dangerBorder,
                                        ),
                                        modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
                                    ) {
                                        Text(
                                            text = if (s.state == PrState.CLOSED) "Reopen PR" else "Close PR",
                                            color = if (s.state == PrState.CLOSED) colors.foreground else colors.danger,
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
}
