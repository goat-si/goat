package si.goat.mobile.features.gitwrite

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.CheckBox
import androidx.compose.material.icons.rounded.CheckBoxOutlineBlank
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.CreateNewFolder
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Shield
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFilterPill
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/** Neutral-chrome header bar with optional back navigation, branch/worktree picker trigger, and refresh CTA. */
@Composable
fun GitWriteHeaderBar(
    currentBranch: String,
    repoPath: String,
    isBusy: Boolean,
    onBack: (() -> Unit)?,
    onOpenPicker: () -> Unit,
    onRefresh: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.HeaderRowHeight)
            .padding(horizontal = GoatTokens.HeaderEdgePadding, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (onBack != null) {
            IconButton(onClick = onBack, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                Icon(Icons.Rounded.ChevronLeft, contentDescription = "Back", tint = colors.foreground)
            }
        }
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text("Git Write", style = MaterialTheme.typography.titleLarge, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (repoPath.isNotEmpty()) {
                Text(
                    repoPath,
                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Surface(
            onClick = onOpenPicker,
            shape = CircleShape,
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier
                .heightIn(min = GoatTokens.MinTouchTarget)
                .semantics { contentDescription = "Switch branch or worktree. Current branch: ${currentBranch.ifEmpty { "none" }}" },
        ) {
            Row(
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
            ) {
                Icon(Icons.Rounded.AccountTree, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(15.dp))
                Text(
                    currentBranch.ifEmpty { "Branches" },
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.widthIn(max = 128.dp),
                )
                Icon(Icons.Rounded.KeyboardArrowDown, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(16.dp))
            }
        }
        IconButton(onClick = onRefresh, enabled = !isBusy, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
            Icon(
                Icons.Rounded.Refresh,
                contentDescription = "Refresh repository status",
                tint = if (isBusy) colors.foregroundTertiary else colors.foreground,
                modifier = Modifier.size(20.dp),
            )
        }
    }
}

/** Single working-tree file row with selection checkbox, 12sp status indicator, and one-tap stage/unstage action. */
@Composable
fun GitWorkingFileRow(
    file: GitWorkingFile,
    isSelected: Boolean,
    actionTitle: String,
    actionIcon: ImageVector,
    isBusy: Boolean,
    onToggleSelection: () -> Unit,
    onPrimaryAction: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val statusColor = when (file.status) {
        GitFileStatus.ADDED -> colors.statusOnline
        GitFileStatus.DELETED, GitFileStatus.CONFLICTED -> colors.danger
        GitFileStatus.MODIFIED, GitFileStatus.RENAMED -> colors.warning
        GitFileStatus.UNTRACKED -> colors.foregroundMuted
    }
    Row(
        modifier = modifier.fillMaxWidth().padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        IconButton(onClick = onToggleSelection, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
            Icon(
                if (isSelected) Icons.Rounded.CheckBox else Icons.Rounded.CheckBoxOutlineBlank,
                contentDescription = "${if (isSelected) "Deselect" else "Select"} ${file.path} (${file.status.accessibilityTitle})",
                tint = if (isSelected) colors.primary else colors.foregroundMuted,
                modifier = Modifier.size(20.dp),
            )
        }
        Box(
            modifier = Modifier
                .clip(RoundedCornerShape(6.dp))
                .background(colors.groupedCard)
                .padding(horizontal = 7.dp, vertical = 3.dp)
                .semantics { contentDescription = file.status.accessibilityTitle },
            contentAlignment = Alignment.Center,
        ) {
            Text(
                text = file.status.shortBadge,
                style = MaterialTheme.typography.labelMedium.copy(fontFamily = FontFamily.Monospace),
                color = statusColor,
                maxLines = 1,
            )
        }
        Text(
            file.path,
            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
            color = colors.foreground,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
        GitOutlinedActionButton(actionTitle, actionIcon, enabled = !isBusy, destructive = false, onClick = onPrimaryAction, pill = true)
    }
}

/** Commit composer card with tabular subject counter (`0/500`), body editor, amend switch, inline validation, and Commit CTA. */
@Composable
fun GitCommitComposerCard(
    subject: String,
    bodyText: String,
    amend: Boolean,
    subjectCharCount: Int,
    validationMessage: String?,
    canCommit: Boolean,
    isBusy: Boolean,
    onSubjectChange: (String) -> Unit,
    onBodyChange: (String) -> Unit,
    onAmendChange: (Boolean) -> Unit,
    onCommit: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    GitSectionCard(modifier = modifier, spacing = 12.dp) {
        Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            Text("Commit message", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(
                "$subjectCharCount/$MAX_COMMIT_SUBJECT_CHARS",
                style = GoatTokens.TabularNumericStyle,
                color = if (subjectCharCount > MAX_COMMIT_SUBJECT_CHARS) colors.danger else colors.foregroundMuted,
            )
        }
        GitOutlinedInput(subject, onSubjectChange, "Summary (required, max 500 chars)")
        GitOutlinedInput(bodyText, onBodyChange, "Extended description (optional)", singleLine = false, minLines = 3, maxLines = 6)
        GitSwitchRow("Amend previous commit", amend, onAmendChange)
        if (validationMessage != null) {
            Text(validationMessage, style = MaterialTheme.typography.bodySmall, color = colors.warning)
        }
        GitPrimaryActionButton(
            label = if (amend) "Amend commit" else "Commit staged changes",
            icon = Icons.Rounded.CheckCircle,
            enabled = canCommit && !isBusy,
            onClick = onCommit,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

/**
 * Branch & Worktree picker sheet supporting checkout, create branch, switch worktree, and create worktree.
 * Surfaces domain errors inline INSIDE the modal sheet (never hidden behind it) and avoids nested cards (`PHIL-01`).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun GitBranchWorktreePickerSheet(
    uiState: GitWriteUiState,
    onUpdatePicker: ((BranchWorktreePickerState) -> BranchWorktreePickerState) -> Unit,
    onCheckoutBranch: (String) -> Unit,
    onCreateBranch: () -> Unit,
    onSwitchWorktree: (String) -> Unit,
    onCreateWorktree: () -> Unit,
    onDismiss: () -> Unit,
    onDismissError: () -> Unit = { onUpdatePicker { it.copy(sheetErrorMessage = null) } },
) {
    val colors = GoatTheme.colors
    val snapshot = uiState.snapshot
    val picker = uiState.pickerState

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                Text("Branches & Worktrees", style = MaterialTheme.typography.titleLarge, color = colors.foreground)
                IconButton(onClick = onDismiss, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.Rounded.Close, contentDescription = "Close branches and worktrees sheet", tint = colors.foregroundMuted)
                }
            }
            picker.sheetErrorMessage?.let { errorMsg ->
                GoatFeedbackBanner(
                    message = errorMsg,
                    isDanger = true,
                    onDismiss = onDismissError,
                )
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                GitWriteSheetTab.entries.forEach { tab ->
                    val count = if (tab == GitWriteSheetTab.BRANCHES) snapshot?.branches?.size ?: 0 else snapshot?.worktrees?.size ?: 0
                    GoatFilterPill(tab.label, selected = picker.selectedTab == tab, onClick = { onUpdatePicker { it.copy(selectedTab = tab) } }, count = count)
                }
            }
            if (picker.selectedTab == GitWriteSheetTab.BRANCHES) {
                BranchesSheetSection(snapshot?.branches.orEmpty(), snapshot?.currentBranch.orEmpty(), picker, uiState.isBusy, onUpdatePicker, onCheckoutBranch, onCreateBranch)
            } else {
                WorktreesSheetSection(snapshot?.worktrees.orEmpty(), picker, uiState.isBusy, onUpdatePicker, onSwitchWorktree, onCreateWorktree)
            }
        }
    }
}

@Composable
private fun BranchesSheetSection(
    branches: List<String>,
    currentBranch: String,
    picker: BranchWorktreePickerState,
    isBusy: Boolean,
    onUpdatePicker: ((BranchWorktreePickerState) -> BranchWorktreePickerState) -> Unit,
    onCheckoutBranch: (String) -> Unit,
    onCreateBranch: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Switch branch", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        branches.forEach { branch ->
            val isCurrent = branch == currentBranch
            GitPickerItemRow(
                icon = if (isCurrent) Icons.Rounded.CheckCircle else Icons.Rounded.AccountTree,
                iconTint = if (isCurrent) colors.primary else colors.foregroundMuted,
                title = branch,
                titleMonospace = true,
                subtitle = null,
                trailingText = if (isCurrent) "Current" else null,
                enabled = !isCurrent && !isBusy,
                onClick = { onCheckoutBranch(branch) },
            )
        }
    }
    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text("Create branch", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        GitOutlinedInput(picker.newBranchName, { v -> onUpdatePicker { it.copy(newBranchName = v) } }, "Branch name (e.g. feat/my-change)", monospace = true)
        GitOutlinedInput(picker.newBranchBaseRef, { v -> onUpdatePicker { it.copy(newBranchBaseRef = v) } }, "Base ref (optional)", monospace = true)
        GitSwitchRow("Checkout after creating", picker.checkoutNewBranch, onCheckedChange = { c -> onUpdatePicker { it.copy(checkoutNewBranch = c) } })
        GitPrimaryActionButton("Create branch", Icons.Rounded.Add, enabled = picker.newBranchName.trim().isNotEmpty() && !isBusy, onClick = onCreateBranch, modifier = Modifier.fillMaxWidth())
    }
}

@Composable
private fun WorktreesSheetSection(
    worktrees: List<GitWorktreeSummary>,
    picker: BranchWorktreePickerState,
    isBusy: Boolean,
    onUpdatePicker: ((BranchWorktreePickerState) -> BranchWorktreePickerState) -> Unit,
    onSwitchWorktree: (String) -> Unit,
    onCreateWorktree: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text("Attached worktrees", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        worktrees.forEach { wt ->
            GitPickerItemRow(
                icon = if (wt.isCurrent) Icons.Rounded.CheckCircle else Icons.Rounded.Folder,
                iconTint = if (wt.isCurrent) colors.primary else colors.foregroundMuted,
                title = wt.branch,
                titleMonospace = false,
                subtitle = wt.path,
                trailingText = wt.headSha.take(7),
                enabled = !wt.isCurrent && !isBusy,
                onClick = { onSwitchWorktree(wt.path) },
            )
        }
    }
    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Text("Create worktree", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        GitOutlinedInput(picker.newWorktreeBranch, { v -> onUpdatePicker { it.copy(newWorktreeBranch = v) } }, "Branch name", monospace = true)
        GitOutlinedInput(picker.newWorktreePath, { v -> onUpdatePicker { it.copy(newWorktreePath = v) } }, "Worktree path (e.g. /Users/dev/goat-wt)", monospace = true)
        GitOutlinedInput(picker.newWorktreeBaseRef, { v -> onUpdatePicker { it.copy(newWorktreeBaseRef = v) } }, "Base ref (optional)", monospace = true)
        GitPrimaryActionButton(
            label = "Create worktree",
            icon = Icons.Rounded.CreateNewFolder,
            enabled = picker.newWorktreeBranch.trim().isNotEmpty() && picker.newWorktreePath.trim().isNotEmpty() && !isBusy,
            onClick = onCreateWorktree,
            modifier = Modifier.fillMaxWidth(),
        )
    }
}

@Composable
private fun GitPickerItemRow(
    icon: ImageVector,
    iconTint: Color,
    title: String,
    titleMonospace: Boolean,
    subtitle: String?,
    trailingText: String?,
    enabled: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(12.dp),
        color = colors.groupedCard,
        modifier = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(icon, contentDescription = null, tint = iconTint, modifier = Modifier.size(18.dp))
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    title,
                    style = if (titleMonospace) MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace) else MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (subtitle != null) {
                    Text(
                        subtitle,
                        style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (trailingText != null) {
                Text(
                    trailingText,
                    style = MaterialTheme.typography.bodySmall.copy(
                        fontFamily = FontFamily.Monospace,
                        fontFeatureSettings = GoatTokens.TabularFontFeature,
                    ),
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}

/**
 * Explicit single-use confirmation challenge dialog for destructive Git actions (Discard / Stash).
 * Shows the exact branch, repository path, every affected file path, and any inline confirmation error.
 */
@Composable
fun GitConfirmationChallengeDialog(
    confirmation: ActiveConfirmationDialogState,
    remainingSeconds: Int,
    isBusy: Boolean,
    isArmed: Boolean,
    onArmedChange: (Boolean) -> Unit,
    onConfirm: () -> Unit,
    onCancel: () -> Unit,
) {
    val colors = GoatTheme.colors
    val pathsToShow = when (val intent = confirmation.intent) {
        is PendingConfirmationIntent.Discard -> confirmation.affectedPaths.ifEmpty { intent.paths }
        is PendingConfirmationIntent.Stash -> confirmation.affectedPaths
    }
    val stashMessage = (confirmation.intent as? PendingConfirmationIntent.Stash)?.message

    Dialog(
        onDismissRequest = { if (!isBusy) onCancel() },
        properties = DialogProperties(dismissOnBackPress = !isBusy, dismissOnClickOutside = !isBusy),
    ) {
        Surface(
            shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth().widthIn(max = 420.dp),
        ) {
            Column(
                modifier = Modifier
                    .padding(18.dp)
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Icon(Icons.Rounded.Shield, contentDescription = null, tint = colors.danger, modifier = Modifier.size(22.dp))
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text("Confirm ${confirmation.challenge.action.displayTitle}", style = MaterialTheme.typography.titleLarge, color = colors.foreground)
                        Text("Single-use destructive token required", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                }

                confirmation.dialogErrorMessage?.let { err ->
                    GoatFeedbackBanner(message = err, isDanger = true)
                }

                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(12.dp))
                        .background(colors.groupedCard)
                        .padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(confirmation.challenge.targetSummary, style = MaterialTheme.typography.labelLarge, color = colors.foreground)
                    if (confirmation.branchName.isNotEmpty()) {
                        Text(
                            text = "Branch: ${confirmation.branchName}",
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = colors.foreground,
                        )
                    }
                    if (confirmation.repoPath.isNotEmpty()) {
                        Text(
                            text = "Repo: ${confirmation.repoPath}",
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = colors.foregroundMuted,
                        )
                    }
                    if (!stashMessage.isNullOrEmpty()) {
                        Text(
                            text = "Message: $stashMessage",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                    if (pathsToShow.isNotEmpty()) {
                        Text(
                            text = "Affected files (${pathsToShow.size}):",
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                        )
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(max = 160.dp)
                                .verticalScroll(rememberScrollState()),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            pathsToShow.forEach { path ->
                                Text(
                                    text = "• $path",
                                    style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                                    color = colors.foreground,
                                )
                            }
                        }
                    }
                    Row(modifier = Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                        Text(
                            "Token: ${confirmation.challenge.tokenPrefix}…",
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            "${remainingSeconds}s TTL",
                            style = GoatTokens.TabularNumericStyle,
                            color = if (remainingSeconds > 0) colors.warning else colors.danger,
                        )
                    }
                }
                GitSwitchRow("Arm destructive confirmation", isArmed, onArmedChange)
                Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    GitOutlinedActionButton("Cancel", null, enabled = !isBusy, destructive = false, onClick = onCancel, modifier = Modifier.weight(1f))
                    GitOutlinedActionButton(
                        label = "Confirm",
                        icon = Icons.Rounded.Warning,
                        enabled = isArmed && !isBusy && remainingSeconds > 0,
                        destructive = true,
                        onClick = onConfirm,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
        }
    }
}

@Composable
internal fun GitOutlinedInput(
    value: String,
    onValueChange: (String) -> Unit,
    placeholder: String,
    modifier: Modifier = Modifier,
    singleLine: Boolean = true,
    minLines: Int = 1,
    maxLines: Int = 1,
    monospace: Boolean = false,
) {
    val colors = GoatTheme.colors
    val textStyle = if (monospace) MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace) else MaterialTheme.typography.bodyMedium
    OutlinedTextField(
        value = value,
        onValueChange = onValueChange,
        textStyle = textStyle,
        placeholder = { Text(placeholder, style = textStyle, color = colors.foregroundTertiary, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        singleLine = singleLine,
        minLines = minLines,
        maxLines = maxLines,
        shape = RoundedCornerShape(12.dp),
        colors = OutlinedTextFieldDefaults.colors(
            focusedBorderColor = colors.focus,
            unfocusedBorderColor = colors.border,
            focusedContainerColor = colors.groupedCard,
            unfocusedContainerColor = colors.groupedCard,
            focusedTextColor = colors.foreground,
            unfocusedTextColor = colors.foreground,
        ),
        modifier = modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
    )
}

@Composable
internal fun GitSwitchRow(
    label: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.Switch) { onCheckedChange(!checked) },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, style = MaterialTheme.typography.bodyMedium, color = colors.foreground, modifier = Modifier.weight(1f))
        Box(modifier = Modifier.padding(start = 12.dp)) {
            Switch(
                checked = checked,
                onCheckedChange = onCheckedChange,
                colors = SwitchDefaults.colors(
                    checkedTrackColor = colors.switchActiveTrack,
                    checkedThumbColor = colors.switchActiveThumb,
                    uncheckedTrackColor = colors.switchInactiveTrack,
                    uncheckedThumbColor = colors.switchInactiveThumb,
                    uncheckedBorderColor = colors.border,
                ),
            )
        }
    }
}
