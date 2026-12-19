package si.goat.mobile.features.pullrequests.detail

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.Build
import androidx.compose.material.icons.rounded.ChatBubbleOutline
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Group
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.PersonAdd
import androidx.compose.material.icons.rounded.RemoveCircleOutline
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.WarningAmber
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.pullrequests.data.PullRequestAction
import si.goat.mobile.features.pullrequests.data.PullRequestActivity
import si.goat.mobile.features.pullrequests.data.PullRequestBaseComparison
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestMergeability
import si.goat.mobile.features.pullrequests.data.PullRequestState
import si.goat.mobile.features.pullrequests.data.PullRequestStatus
import si.goat.mobile.features.pullrequests.data.PullRequestUpdateMethod
import si.goat.mobile.features.pullrequests.data.StatusGlyph
import si.goat.mobile.features.pullrequests.data.StatusTone
import si.goat.mobile.features.pullrequests.ui.PullRequestMenu
import si.goat.mobile.features.pullrequests.ui.PullRequestMenuItem
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Shared row inside `PullRequestCardGroup` (RN `PullRequestControls.tsx:33-105`).
 */
@Composable
internal fun PullRequestCardRow(
    title: String,
    icon: ImageVector,
    modifier: Modifier = Modifier,
    iconTint: Color? = null,
    value: String? = null,
    detail: String? = null,
    accessibilityLabel: String? = null,
    destructive: Boolean = false,
    expanded: Boolean? = null,
    hasMenu: Boolean = false,
    showDivider: Boolean = false,
    onClick: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val tint = when {
        destructive -> colors.danger
        iconTint != null -> iconTint
        else -> colors.foregroundMuted
    }
    Column(modifier = modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp)
                .semantics(mergeDescendants = true) {
                    if (accessibilityLabel != null) contentDescription = accessibilityLabel
                    if (expanded != null) stateDescription = if (expanded) "Expanded" else "Collapsed"
                }
                .then(
                    if (onClick != null) Modifier.clickable(role = Role.Button, onClick = onClick)
                    else Modifier,
                )
                .padding(horizontal = 16.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(18.dp),
            )
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = if (destructive) colors.danger else colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (!detail.isNullOrBlank()) {
                    Text(
                        text = detail,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (!value.isNullOrBlank()) {
                Text(
                    text = value,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    textAlign = TextAlign.End,
                )
            }
            if (onClick != null || hasMenu) {
                val chevron = when (expanded) {
                    null -> Icons.AutoMirrored.Rounded.KeyboardArrowRight
                    true -> Icons.Rounded.KeyboardArrowUp
                    false -> Icons.Rounded.KeyboardArrowDown
                }
                Icon(
                    imageVector = chevron,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
            }
        }
        if (showDivider) {
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
        }
    }
}

/**
 * Checks disclosure row (RN `PullRequestStatusRows.tsx:109-192`).
 */
@Composable
internal fun PullRequestChecksRow(
    state: PullRequestDetailUiState,
    pr: PullRequestDetail,
    canDrawThread: Boolean,
    onSelectAgentEvent: (String) -> Unit,
    onApproveWorkflows: () -> Unit,
    onOpenUrl: (String) -> Unit,
) {
    var expanded by remember { mutableStateOf(false) }
    val summary = PullRequestStatus.checksSummary(pr.checks)
    val sortedChecks = remember(pr.checks) {
        pr.checks.sortedBy { PullRequestChecksLogic.sortPriority(it.status) }
    }
    val hasFailing = pr.state == PullRequestState.OPEN && pr.checks.any(PullRequestStatus::isFailing)
    val canApproveWorkflows = state.isActionAvailable(PullRequestAction.APPROVE_WORKFLOWS)

    Column(Modifier.fillMaxWidth()) {
        PullRequestCardRow(
            title = summary.title,
            icon = statusGlyphIcon(summary.glyph),
            iconTint = statusToneColor(summary.tone),
            value = summary.count,
            accessibilityLabel = "Checks, ${summary.label}",
            expanded = expanded,
            onClick = { expanded = !expanded },
        )
        if (expanded) {
            Column(Modifier.fillMaxWidth().padding(start = 24.dp)) {
                if (hasFailing && state.canAsk && canDrawThread && state.agentReachableFor(PullRequestAgentTask.FEEDBACK)) {
                    PullRequestAgentInlineRow(
                        state = state,
                        task = PullRequestAgentTask.FEEDBACK,
                        title = "Fix failing checks",
                        onSelectAgentEvent = onSelectAgentEvent,
                    )
                }
                if (canApproveWorkflows) {
                    val count = pr.workflowApprovalsRequired ?: 0
                    PullRequestCardRow(
                        title = "Approve workflows",
                        icon = Icons.Rounded.Check,
                        detail = "$count waiting for approval",
                        onClick = onApproveWorkflows,
                    )
                }
                sortedChecks.forEach { check ->
                    val checkLabel = PullRequestStatus.check(check)
                    PullRequestCardRow(
                        title = check.name,
                        icon = statusGlyphIcon(checkLabel.glyph),
                        iconTint = statusToneColor(checkLabel.tone),
                        value = checkLabel.label,
                        detail = check.description,
                        onClick = check.url?.let { url -> { onOpenUrl(url) } },
                    )
                }
                if (sortedChecks.isEmpty()) {
                    Text(
                        text = "No checks reported.",
                        style = MaterialTheme.typography.bodySmall,
                        color = GoatTheme.colors.foregroundMuted,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                    )
                }
                PullRequestCardRow(
                    title = "Open checks on provider",
                    icon = Icons.AutoMirrored.Rounded.OpenInNew,
                    onClick = { onOpenUrl(PullRequestActionsLogic.checksUrl(pr.provider, pr.url)) },
                )
            }
        }
    }
}

/**
 * Reviewers disclosure row (RN `PullRequestStatusRows.tsx:257-379`).
 * "Request review" is gated on `canDrawReviewers`.
 */
@Composable
internal fun PullRequestReviewersRow(
    state: PullRequestDetailUiState,
    pr: PullRequestDetail,
    activity: PullRequestActivity?,
    canDrawReviewers: Boolean,
    onOpenReviewers: () -> Unit,
    onOpenUrl: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    val summary = remember(pr.reviewers, activity) { PullRequestStatus.reviewSummary(pr.reviewers, activity) }
    val canRequest = state.connected &&
        state.permissions.canWrite &&
        pr.state == PullRequestState.OPEN &&
        pr.capabilities.reviewers.request &&
        pr.viewerPermissions.requestReviewers &&
        canDrawReviewers

    Column(Modifier.fillMaxWidth()) {
        PullRequestCardRow(
            title = summary.title,
            icon = statusGlyphIcon(summary.glyph),
            iconTint = statusToneColor(summary.tone),
            value = summary.count,
            expanded = expanded,
            onClick = { expanded = !expanded },
        )
        if (expanded) {
            Column(Modifier.fillMaxWidth().padding(start = 24.dp)) {
                summary.reviews.forEach { entry ->
                    val reviewerName = entry.comment.author?.login ?: "Unknown reviewer"
                    val stateLabel = when (entry.state) {
                        "APPROVED" -> if (entry.outdated) "Approved before the latest commit" else "Approved"
                        "CHANGES_REQUESTED" -> "Changes requested"
                        else -> "Commented"
                    }
                    val icon = when (entry.state) {
                        "APPROVED" -> Icons.Rounded.Check
                        "CHANGES_REQUESTED" -> Icons.Rounded.ErrorOutline
                        else -> Icons.Rounded.ChatBubbleOutline
                    }
                    val tint = when {
                        entry.state == "APPROVED" && !entry.outdated -> colors.statusOnline
                        entry.state == "CHANGES_REQUESTED" -> colors.danger
                        else -> colors.foregroundMuted
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 48.dp)
                            .semantics(mergeDescendants = true) {
                                contentDescription = "$reviewerName, $stateLabel"
                            }
                            .padding(horizontal = 16.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(18.dp))
                        PullRequestAvatar(actor = entry.comment.author, size = 28.dp)
                        Text(
                            text = reviewerName,
                            style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        if (entry.outdated) {
                            Text(
                                text = "Outdated",
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
                pr.reviewers
                    .filter { reviewer -> summary.reviews.none { it.comment.author?.login == reviewer.login } }
                    .forEach { reviewer ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                                .semantics(mergeDescendants = true) {
                                    contentDescription = "${reviewer.login}, Review requested"
                                }
                                .padding(horizontal = 16.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(Icons.Rounded.Schedule, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(18.dp))
                            PullRequestAvatar(actor = reviewer, size = 28.dp)
                            Text(
                                text = reviewer.login,
                                style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.weight(1f),
                            )
                        }
                    }
                if (canRequest) {
                    PullRequestCardRow(
                        title = "Request review",
                        icon = Icons.Rounded.PersonAdd,
                        onClick = onOpenReviewers,
                    )
                } else {
                    PullRequestCardRow(
                        title = "View reviewers on provider",
                        icon = Icons.AutoMirrored.Rounded.OpenInNew,
                        onClick = { onOpenUrl(pr.url) },
                    )
                }
            }
        }
    }
}

/**
 * Branch status and update/resolve-conflicts row (RN `PullRequestStatusRows.tsx:194-255`).
 */
@Composable
internal fun PullRequestBranchRow(
    state: PullRequestDetailUiState,
    pr: PullRequestDetail,
    canDrawThread: Boolean,
    onUpdateBranch: (PullRequestUpdateMethod) -> Unit,
    onSelectAgentEvent: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val methods = if (state.isActionAvailable(PullRequestAction.UPDATE_BRANCH)) {
        PullRequestActionsLogic.allowedUpdateMethods(pr)
    } else {
        emptyList()
    }
    val canResolve = canDrawThread &&
        state.agentReachableFor(PullRequestAgentTask.CONFLICTS) &&
        state.canAsk &&
        pr.state == PullRequestState.OPEN &&
        pr.mergeability == PullRequestMergeability.CONFLICTING
    val summary = if (state.actionBusy) "Updating\u2026" else PullRequestStatus.branchSummary(pr)
    val clean = pr.mergeability == PullRequestMergeability.MERGEABLE
    val conflicting = pr.mergeability == PullRequestMergeability.CONFLICTING
    val title = when {
        conflicting -> "Conflicts with ${pr.baseBranch}"
        clean -> "No conflicts with ${pr.baseBranch}"
        else -> "Branch"
    }
    val value = if (conflicting || (clean && pr.baseComparison != PullRequestBaseComparison.BEHIND && !state.actionBusy)) {
        null
    } else {
        summary
    }
    val hasMenu = methods.isNotEmpty() || canResolve
    var menuOpen by remember { mutableStateOf(false) }
    // Settled or archived links go through the thread chooser, as every other agent action does.
    var conflictThreadsOpen by remember { mutableStateOf(false) }

    Box(Modifier.fillMaxWidth()) {
        PullRequestCardRow(
            title = title,
            icon = when {
                conflicting -> Icons.Rounded.WarningAmber
                clean -> Icons.Rounded.CheckCircle
                else -> Icons.AutoMirrored.Rounded.CallSplit
            },
            iconTint = when {
                conflicting -> colors.danger
                clean -> colors.statusOnline
                else -> colors.foregroundMuted
            },
            value = value,
            hasMenu = hasMenu,
            accessibilityLabel = "Branch, $summary",
            onClick = if (hasMenu) ({ menuOpen = true }) else null,
        )
        if (hasMenu) {
            val items = buildList {
                if (canResolve) {
                    add(PullRequestMenuItem(id = PullRequestAgentTask.CONFLICTS.wire, title = "Resolve conflicts"))
                }
                methods.forEach { method ->
                    add(PullRequestMenuItem(id = "update:${method.wire}", title = "Update with ${method.wire}"))
                }
            }
            PullRequestMenu(
                expanded = menuOpen,
                items = items,
                onDismiss = { menuOpen = false },
                onSelect = { item ->
                    menuOpen = false
                    if (item.id == PullRequestAgentTask.CONFLICTS.wire) {
                        if (PullRequestAgentLogic.needsThreadChooser(state.linkedThreads)) {
                            conflictThreadsOpen = true
                        } else {
                            onSelectAgentEvent(PullRequestAgentTask.CONFLICTS.wire)
                        }
                    } else {
                        val methodWire = item.id.removePrefix("update:")
                        methods.firstOrNull { it.wire == methodWire }?.let(onUpdateBranch)
                    }
                },
            )
            PullRequestMenu(
                expanded = conflictThreadsOpen,
                items = PullRequestAgentLogic.androidThreadMenuItems(
                    state.linkedThreads,
                    PullRequestAgentTask.CONFLICTS,
                    state.canAskInNewThread,
                ),
                onDismiss = { conflictThreadsOpen = false },
                onSelect = { item ->
                    conflictThreadsOpen = false
                    onSelectAgentEvent(item.id)
                },
            )
        }
    }
}

/**
 * Changed files summary row in Overview opening PullRequestFiles (gated on `canDrawFiles`).
 */
@Composable
internal fun PullRequestFilesOverviewRow(
    pr: PullRequestDetail,
    canDrawFiles: Boolean,
    onOpenFiles: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (!pr.capabilities.diff) {
        Text(
            text = "Changed files aren't available on this host.",
            style = MaterialTheme.typography.bodySmall,
            color = GoatTheme.colors.foregroundMuted,
            modifier = modifier.padding(vertical = 8.dp),
        )
        return
    }
    val countLabel = if (pr.changedFiles == 1) "1 changed file" else "${pr.changedFiles} changed files"
    PullRequestCardRow(
        title = "Changed files",
        icon = Icons.Rounded.Description,
        detail = countLabel,
        value = "+${pr.additions} \u2212${pr.deletions}",
        onClick = if (canDrawFiles) onOpenFiles else null,
        modifier = modifier,
    )
}

/** Inline agent task row inside Checks disclosure (RN `PullRequestAgentRow.tsx:1-38`). */
@Composable
internal fun PullRequestAgentInlineRow(
    state: PullRequestDetailUiState,
    task: PullRequestAgentTask,
    title: String,
    onSelectAgentEvent: (String) -> Unit,
) {
    val pr = state.detail ?: return
    val spec = PullRequestAgentLogic.actions(pr, state.canWatch).firstOrNull { it.task == task } ?: return
    val chooseThread = PullRequestAgentLogic.needsThreadChooser(state.linkedThreads)
    var menuOpen by remember { mutableStateOf(false) }

    Box(Modifier.fillMaxWidth()) {
        PullRequestCardRow(
            title = title,
            icon = Icons.Rounded.Build,
            accessibilityLabel = title,
            hasMenu = chooseThread && !spec.disabled,
            onClick = if (spec.disabled) null else ({
                if (chooseThread) menuOpen = true else onSelectAgentEvent(task.wire)
            }),
        )
        if (chooseThread && !spec.disabled) {
            PullRequestMenu(
                expanded = menuOpen,
                items = PullRequestAgentLogic.androidThreadMenuItems(state.linkedThreads, task, state.canAskInNewThread),
                onDismiss = { menuOpen = false },
                onSelect = { item ->
                    menuOpen = false
                    onSelectAgentEvent(item.id)
                },
            )
        }
    }
}

@Composable
internal fun statusToneColor(tone: StatusTone): Color {
    val colors = GoatTheme.colors
    return when (tone) {
        StatusTone.SUCCESS -> colors.statusOnline
        StatusTone.DANGER -> colors.danger
        StatusTone.WARNING -> colors.warning
        StatusTone.MUTED -> colors.foregroundMuted
    }
}

internal fun statusGlyphIcon(glyph: StatusGlyph): ImageVector = when (glyph) {
    StatusGlyph.PASSED -> Icons.Rounded.CheckCircle
    StatusGlyph.FAILED -> Icons.Rounded.ErrorOutline
    StatusGlyph.PENDING -> Icons.Rounded.Schedule
    StatusGlyph.MINUS -> Icons.Rounded.RemoveCircleOutline
    StatusGlyph.SKIPPED -> Icons.Rounded.RemoveCircleOutline
    StatusGlyph.REVIEWERS -> Icons.Rounded.Group
    StatusGlyph.COMMENT -> Icons.Rounded.ChatBubbleOutline
}
