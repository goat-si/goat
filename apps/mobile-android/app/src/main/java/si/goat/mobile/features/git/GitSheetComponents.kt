package si.goat.mobile.features.git

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.ArrowCircleDown
import androidx.compose.material.icons.rounded.ArrowCircleUp
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.CheckCircleOutline
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Layers
import androidx.compose.material.icons.automirrored.rounded.MergeType
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.VisibilityOff
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.GitLinkedPullRequest
import si.goat.mobile.features.domainkit.DomainButton
import si.goat.mobile.features.domainkit.DomainButtonTone
import si.goat.mobile.features.domainkit.DomainKit
import si.goat.mobile.features.domainkit.DomainRowDivider
import si.goat.mobile.features.domainkit.DomainSection
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private val GIT_SHEET_ROUTE_NAMES = setOf(
    GoatRouteName.GitOverview,
    GoatRouteName.GitCommit,
    GoatRouteName.GitBranches,
    GoatRouteName.GitConfirm,
)

/** Pops any stacked Git sheets so the user returns to the underlying Thread route (RN `useReturnToThread`). */
internal fun returnToThreadFromGitSheets(navigator: GoatNavigator) {
    while (navigator.topRoute?.name in GIT_SHEET_ROUTE_NAMES) {
        if (!navigator.goBack()) break
    }
}

/** Mirrors RN `menuItemIconName` (`features/threads/git/gitSheetComponents.tsx:54-60`). */
internal fun gitMenuItemIcon(icon: GitMenuItemIcon): ImageVector = when (icon) {
    GitMenuItemIcon.COMMIT -> Icons.Rounded.CheckCircleOutline
    GitMenuItemIcon.PUSH -> Icons.Rounded.ArrowCircleUp
    GitMenuItemIcon.PR -> Icons.AutoMirrored.Rounded.OpenInNew
}

/**
 * Mirrors RN `GitActionFailure` (`features/threads/git/gitSheetComponents.tsx:28-52`):
 * shown inside any open Git sheet when an action failed for this thread.
 */
@Composable
internal fun GitActionFailureCard(
    notification: GitActionNotification?,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    if (notification == null || !notification.isError) return
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(18.dp),
        color = colors.dangerSurface,
        border = BorderStroke(GoatTokens.BorderWidth, colors.dangerBorder),
        modifier = modifier
            .fillMaxWidth()
            .semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Text(
                text = notification.title,
                style = MaterialTheme.typography.titleMedium,
                color = colors.danger,
            )
            if (!notification.description.isNullOrBlank()) {
                SelectionContainer {
                    Text(
                        text = notification.description,
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            }
            Box(
                modifier = Modifier
                    .heightIn(min = DomainKit.ControlMinSize)
                    .clickable(role = Role.Button, onClick = onDismiss)
                    .semantics { contentDescription = "Dismiss" }
                    .padding(end = 16.dp),
                contentAlignment = Alignment.CenterStart,
            ) {
                Text(
                    text = "Dismiss",
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                )
            }
        }
    }
}

/** Grouped card container matching RN Android Git form cards (`rounded-[20px] p-4 gap-3`). */
@Composable
internal fun GitSheetCard(
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .background(colors.groupedCard)
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
        content = content,
    )
}

/** Text input resting inside a [GitSheetCard] (`android:rounded-xl android:bg-sheet-solid`). */
@Composable
internal fun GitSheetTextField(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    accessibilityLabel: String,
    modifier: Modifier = Modifier,
    singleLine: Boolean = true,
    minLines: Int = 1,
    enabled: Boolean = true,
    useSubtleBackground: Boolean = false,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(12.dp)
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        enabled = enabled,
        singleLine = singleLine,
        minLines = minLines,
        textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
        cursorBrush = SolidColor(colors.focus),
        modifier = modifier
            .fillMaxWidth()
            .semantics { contentDescription = accessibilityLabel },
        decorationBox = { inner ->
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .clip(shape)
                    .background(if (useSubtleBackground) colors.groupedCard else colors.card)
                    .then(
                        if (useSubtleBackground) {
                            Modifier
                        } else {
                            Modifier.border(GoatTokens.BorderWidth, colors.border, shape)
                        },
                    )
                    .heightIn(min = if (minLines > 1) 96.dp else DomainKit.ControlMinSize)
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                contentAlignment = if (minLines > 1) Alignment.TopStart else Alignment.CenterStart,
            ) {
                if (value.isEmpty()) {
                    Text(
                        text = placeholder,
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foregroundTertiary,
                    )
                }
                inner()
            }
        },
    )
}

/** Full-width sheet action button matching RN `SheetActionButton`. */
@Composable
internal fun GitSheetActionButton(
    label: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    tone: DomainButtonTone = DomainButtonTone.Secondary,
    enabled: Boolean = true,
    loading: Boolean = false,
) {
    DomainButton(
        label = label,
        onClick = onClick,
        modifier = modifier.fillMaxWidth(),
        tone = tone,
        enabled = enabled,
        loading = loading,
        icon = icon,
    )
}

/**
 * Mirrors RN `LinkedPullRequestList` (`features/threads/LinkedPullRequestList.tsx`) inside `GitOverviewSheet`.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun GitLinkedPullRequestsSection(
    terminology: ChangeRequestTerminology,
    pullRequests: List<GitLinkedPullRequest>,
    canEdit: Boolean,
    canWatch: Boolean,
    canStartWatch: Boolean,
    onOpen: (GitLinkedPullRequest) -> Unit,
    onCopyLink: (GitLinkedPullRequest) -> Unit,
    onOpenInBrowser: (GitLinkedPullRequest) -> Unit,
    onToggleWatch: (GitLinkedPullRequest) -> Unit,
    onUnlink: (GitLinkedPullRequest) -> Unit,
) {
    if (pullRequests.isEmpty()) return
    DomainSection(title = "Linked ${terminology.plural}") {
        pullRequests.forEachIndexed { index, pr ->
            if (index > 0) DomainRowDivider()
            LinkedPullRequestRowItem(
                pr = pr,
                terminology = terminology,
                canEdit = canEdit,
                canWatch = canWatch,
                canStartWatch = canStartWatch,
                onOpen = { onOpen(pr) },
                onCopyLink = { onCopyLink(pr) },
                onOpenInBrowser = { onOpenInBrowser(pr) },
                onToggleWatch = { onToggleWatch(pr) },
                onUnlink = { onUnlink(pr) },
            )
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun LinkedPullRequestRowItem(
    pr: GitLinkedPullRequest,
    terminology: ChangeRequestTerminology,
    canEdit: Boolean,
    canWatch: Boolean,
    canStartWatch: Boolean,
    onOpen: () -> Unit,
    onCopyLink: () -> Unit,
    onOpenInBrowser: () -> Unit,
    onToggleWatch: () -> Unit,
    onUnlink: () -> Unit,
) {
    val colors = GoatTheme.colors
    var menuExpanded by remember { mutableStateOf(false) }
    val isOpen = pr.state == null || pr.state == "open"
    val showWatchAction = if (pr.isWatching) canWatch else canStartWatch && isOpen
    val statusColor = when {
        pr.isDraft -> colors.prDraft
        pr.state == "merged" -> colors.prMerged
        pr.state == "closed" -> colors.prClosed
        pr.state == "open" -> colors.prOpen
        else -> colors.foregroundMuted
    }
    val statusIcon = when (pr.state) {
        "merged" -> Icons.AutoMirrored.Rounded.MergeType
        "closed" -> Icons.Rounded.Close
        else -> Icons.AutoMirrored.Rounded.CallSplit
    }
    val spoken = buildString {
        append("${capitalizeTerm(terminology.singular)} ${pr.number}, ")
        append(pr.title ?: "waiting for host state")
        if (!pr.state.isNullOrBlank()) append(", ${pr.state}")
        if (pr.hasConflict) append(", conflicts")
        append(", ${pr.repository}")
        if (pr.stackSize != null) append(", stack of ${pr.stackSize}")
        if (pr.isWatching && isOpen) append(", watching")
    }
    val indentDp = 16.dp + (pr.depth.coerceAtMost(3) * 16).dp

    Box {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .combinedClickable(
                    role = Role.Button,
                    onClick = onOpen,
                    onLongClick = { menuExpanded = true },
                )
                .semantics(mergeDescendants = true) { contentDescription = spoken }
                .padding(start = indentDp, end = 16.dp, top = 12.dp, bottom = 12.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp),
            verticalAlignment = Alignment.Top,
        ) {
            Icon(
                imageVector = statusIcon,
                contentDescription = null,
                tint = statusColor,
                modifier = Modifier.padding(top = 2.dp).size(20.dp),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = pr.repository,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    Text(
                        text = "#${pr.number}",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundTertiary,
                        maxLines = 1,
                    )
                    Spacer(Modifier.weight(1f))
                    if (pr.stackSize != null) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(2.dp),
                        ) {
                            Icon(Icons.Rounded.Layers, null, tint = colors.foregroundMuted, modifier = Modifier.size(12.dp))
                            Text(pr.stackSize.toString(), style = GoatTokens.TabularNumericStyle, color = colors.foregroundMuted)
                        }
                    }
                    if (pr.isWatching && isOpen) {
                        Icon(Icons.Rounded.Visibility, null, tint = colors.foregroundMuted, modifier = Modifier.size(14.dp))
                    }
                    if (pr.hasConflict) {
                        Icon(Icons.Rounded.WarningAmber, null, tint = colors.warning, modifier = Modifier.size(14.dp))
                    }
                    if (isOpen && pr.checksState != null) {
                        val (checkIcon, checkTint) = when (pr.checksState) {
                            "passing" -> Icons.Rounded.CheckCircle to colors.statusOnline
                            "failing" -> Icons.Rounded.ErrorOutline to colors.danger
                            else -> Icons.Rounded.Schedule to colors.foregroundMuted
                        }
                        Icon(checkIcon, null, tint = checkTint, modifier = Modifier.size(14.dp))
                    }
                    if (pr.additions + pr.deletions > 0) {
                        Text(
                            text = "+${formatDiffCount(pr.additions)}",
                            style = GoatTokens.TabularNumericStyle,
                            color = colors.diffAddForeground,
                        )
                        Text(
                            text = "\u2212${formatDiffCount(pr.deletions)}",
                            style = GoatTokens.TabularNumericStyle,
                            color = colors.diffRemoveForeground,
                        )
                    }
                    if (!pr.updatedRelativeLabel.isNullOrBlank()) {
                        Text(
                            text = pr.updatedRelativeLabel,
                            style = GoatTokens.TabularNumericStyle,
                            color = colors.foregroundTertiary,
                        )
                    }
                }
                Text(
                    text = pr.title ?: "Waiting for host state",
                    style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        DropdownMenu(expanded = menuExpanded, onDismissRequest = { menuExpanded = false }) {
            DropdownMenuItem(
                text = { Text("Copy link") },
                leadingIcon = { Icon(Icons.Rounded.ContentCopy, contentDescription = null) },
                onClick = { menuExpanded = false; onCopyLink() },
            )
            DropdownMenuItem(
                text = { Text("Open in browser") },
                leadingIcon = { Icon(Icons.AutoMirrored.Rounded.OpenInNew, contentDescription = null) },
                onClick = { menuExpanded = false; onOpenInBrowser() },
            )
            if (showWatchAction) {
                DropdownMenuItem(
                    text = { Text(if (pr.isWatching) "Stop watching" else "Watch for changes") },
                    leadingIcon = {
                        Icon(
                            if (pr.isWatching) Icons.Rounded.VisibilityOff else Icons.Rounded.Visibility,
                            contentDescription = null,
                        )
                    },
                    onClick = { menuExpanded = false; onToggleWatch() },
                )
            }
            if (canEdit) {
                DropdownMenuItem(
                    text = {
                        Text(
                            text = if (pr.source == "stack") "Dismiss from thread" else "Unlink from thread",
                            color = colors.danger,
                        )
                    },
                    leadingIcon = { Icon(Icons.Rounded.Close, contentDescription = null, tint = colors.danger) },
                    onClick = { menuExpanded = false; onUnlink() },
                )
            }
        }
    }
}

/** Prompt dialog mirroring RN `useLinkedPullRequestActions.ts:86-109`. */
@Composable
internal fun GitLinkPullRequestDialog(
    terminology: ChangeRequestTerminology,
    onDismiss: () -> Unit,
    onConfirm: (String) -> Unit,
) {
    var input by remember { mutableStateOf("") }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Link ${terminology.singular}") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text("Paste a ${terminology.singular} URL, or enter 123 / #123 for this thread's repository.")
                GitSheetTextField(
                    value = input,
                    onValueChange = { input = it },
                    placeholder = "${capitalizeTerm(terminology.singular)} URL or #42",
                    accessibilityLabel = "${capitalizeTerm(terminology.singular)} URL or #42",
                )
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    val trimmed = input.trim()
                    if (trimmed.isNotEmpty()) onConfirm(trimmed)
                },
                enabled = input.trim().isNotEmpty(),
            ) {
                Text("Link")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@Composable
internal fun GitSimpleAlertDialog(
    title: String,
    message: String,
    onDismiss: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = { Text(message) },
        confirmButton = {
            TextButton(onClick = onDismiss) { Text("OK") }
        },
    )
}

internal val PullIcon: ImageVector = Icons.Rounded.ArrowCircleDown
