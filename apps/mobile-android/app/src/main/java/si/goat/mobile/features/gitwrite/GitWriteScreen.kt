package si.goat.mobile.features.gitwrite

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Delete
import androidx.compose.material.icons.rounded.ErrorOutline
import androidx.compose.material.icons.rounded.Inventory2
import androidx.compose.material.icons.rounded.Remove
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.LocalViewModelStoreOwner
import kotlinx.coroutines.delay
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatStateCard
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * GOAT 2 Native M4-B Git Write screen: staging, commit composer, branch/worktree management,
 * and single-use confirmation fencing for destructive discard & stash actions.
 */
@Composable
fun GitWriteScreen(
    client: GitWriteClient,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val owner = LocalViewModelStoreOwner.current
    val viewModel = if (owner != null) {
        val providerKey = "m4b_git_write_${client::class.java.name}_${System.identityHashCode(client)}"
        remember(owner, client) {
            ViewModelProvider(owner, GitWriteViewModel.factory(client))[
                providerKey,
                GitWriteViewModel::class.java,
            ]
        }
    } else {
        remember(client) { GitWriteViewModel(client = client) }
    }
    GitWriteScreen(
        viewModel = viewModel,
        onBack = onBack,
        modifier = modifier,
    )
}

@Composable
fun GitWriteScreen(
    viewModel: GitWriteViewModel,
    onBack: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val uiState by viewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors

    LaunchedEffect(viewModel) {
        if (viewModel.uiState.value.loadState is GitWriteLoadState.Idle) {
            viewModel.launchLoad()
        }
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding()
            .navigationBarsPadding()
            .imePadding(),
    ) {
        GitWriteHeaderBar(
            currentBranch = uiState.snapshot?.currentBranch.orEmpty(),
            repoPath = uiState.snapshot?.repoPath.orEmpty(),
            isBusy = uiState.isBusy,
            onBack = onBack,
            onOpenPicker = { viewModel.updatePickerState { it.copy(isPresented = true) } },
            onRefresh = { viewModel.launchLoad() },
        )
        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.border)

        when (val loadState = uiState.loadState) {
            is GitWriteLoadState.Idle,
            is GitWriteLoadState.Loading,
            -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.CheckCircle,
                    headline = "Loading repository state",
                    detail = "Fetching working tree, branches, and attached worktrees…",
                    isLoading = true,
                )
            }

            is GitWriteLoadState.Offline -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.WifiOff,
                    headline = "Repository offline",
                    detail = loadState.message,
                    primaryLabel = "Reconnect",
                    onPrimaryClick = { viewModel.launchLoad() },
                )
            }

            is GitWriteLoadState.Failed -> Column(modifier = Modifier.padding(16.dp)) {
                GoatStateCard(
                    icon = Icons.Rounded.ErrorOutline,
                    headline = "Could not load repository",
                    detail = loadState.message,
                    primaryLabel = "Retry",
                    onPrimaryClick = { viewModel.launchLoad() },
                )
            }

            is GitWriteLoadState.Loaded -> GitWriteLoadedContent(
                snapshot = loadState.snapshot,
                uiState = uiState,
                viewModel = viewModel,
                onRefresh = { viewModel.launchLoad() },
                onStageSelected = { viewModel.launchStageSelected() },
                onUnstageSelected = { viewModel.launchUnstageSelected() },
                onStageSingle = { path -> viewModel.launchStageSingleFile(path) },
                onUnstageSingle = { path -> viewModel.launchUnstageSingleFile(path) },
                onCommit = { viewModel.launchCommit() },
                onRequestDiscard = { paths -> viewModel.launchRequestDiscardConfirmation(paths) },
                onRequestStash = {
                    viewModel.launchRequestStashConfirmation(uiState.stashMessage, uiState.stashIncludeUntracked)
                },
            )
        }
    }

    if (uiState.pickerState.isPresented) {
        GitBranchWorktreePickerSheet(
            uiState = uiState,
            onUpdatePicker = viewModel::updatePickerState,
            onCheckoutBranch = { branch -> viewModel.launchCheckoutBranch(branch) },
            onCreateBranch = {
                val p = uiState.pickerState
                viewModel.launchCreateBranch(p.newBranchName, p.newBranchBaseRef, p.checkoutNewBranch)
            },
            onSwitchWorktree = { path -> viewModel.launchSwitchWorktree(path) },
            onCreateWorktree = {
                val p = uiState.pickerState
                viewModel.launchCreateWorktree(p.newWorktreeBranch, p.newWorktreePath, p.newWorktreeBaseRef)
            },
            onDismiss = { viewModel.updatePickerState { it.copy(isPresented = false) } },
            onDismissError = viewModel::dismissPickerError,
        )
    }

    val confirmation = uiState.activeConfirmation
    if (confirmation != null) {
        var remainingSeconds by remember(confirmation.challenge.token) {
            mutableIntStateOf(viewModel.remainingConfirmationSeconds())
        }
        LaunchedEffect(confirmation.challenge.token) {
            while (true) {
                remainingSeconds = viewModel.remainingConfirmationSeconds()
                if (remainingSeconds <= 0) break
                delay(1_000L)
            }
        }
        GitConfirmationChallengeDialog(
            confirmation = confirmation,
            remainingSeconds = remainingSeconds,
            isBusy = uiState.isBusy,
            isArmed = uiState.isConfirmationArmed,
            onArmedChange = viewModel::setConfirmationArmed,
            onConfirm = {
                viewModel.launchConfirmPendingChallenge(
                    expectedToken = confirmation.challenge.token,
                    requireArmed = true,
                )
            },
            onCancel = viewModel::cancelPendingChallenge,
        )
    }
}

@Composable
private fun GitWriteLoadedContent(
    snapshot: GitRepoSnapshot,
    uiState: GitWriteUiState,
    viewModel: GitWriteViewModel,
    onRefresh: () -> Unit,
    onStageSelected: () -> Unit,
    onUnstageSelected: () -> Unit,
    onStageSingle: (String) -> Unit,
    onUnstageSingle: (String) -> Unit,
    onCommit: () -> Unit,
    onRequestDiscard: (List<String>) -> Unit,
    onRequestStash: () -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        GitWriteBannersSection(uiState, viewModel::dismissFeedback)

        if (snapshot.files.isEmpty()) {
            GoatStateCard(
                icon = Icons.Rounded.CheckCircle,
                headline = "Working tree clean",
                detail = "No modified, staged, or untracked files on ${snapshot.currentBranch}.",
                primaryLabel = "Refresh",
                onPrimaryClick = onRefresh,
            )
        } else {
            GitFileListCard(
                title = "Staged changes",
                emptyMessage = "No files staged for commit yet.",
                files = uiState.stagedFiles,
                selectedPaths = uiState.selectedUnstagePaths,
                rowActionTitle = "Unstage",
                rowActionIcon = Icons.Rounded.Remove,
                batchActionLabel = "Unstage (${uiState.selectedUnstagePaths.size})",
                batchPrimary = false,
                isBusy = uiState.isBusy,
                onToggleSelection = viewModel::toggleUnstageSelection,
                onRowAction = onUnstageSingle,
                onBatchAction = onUnstageSelected,
            )
            GitFileListCard(
                title = "Working tree",
                emptyMessage = "No unstaged or untracked files.",
                files = uiState.unstagedFiles,
                selectedPaths = uiState.selectedStagePaths,
                rowActionTitle = "Stage",
                rowActionIcon = Icons.Rounded.Add,
                batchActionLabel = "Stage (${uiState.selectedStagePaths.size})",
                batchPrimary = true,
                isBusy = uiState.isBusy,
                onToggleSelection = viewModel::toggleStageSelection,
                onRowAction = onStageSingle,
                onBatchAction = onStageSelected,
            )
        }

        GitCommitComposerCard(
            subject = uiState.commitDraft.subject,
            bodyText = uiState.commitDraft.body,
            amend = uiState.commitDraft.amend,
            subjectCharCount = uiState.commitSubjectCharCount,
            validationMessage = uiState.commitValidationMessage,
            canCommit = uiState.canCommit,
            isBusy = uiState.isBusy,
            onSubjectChange = viewModel::updateCommitSubject,
            onBodyChange = viewModel::updateCommitBody,
            onAmendChange = viewModel::updateCommitAmend,
            onCommit = onCommit,
        )

        GitDestructiveActionsCard(
            snapshot = snapshot,
            uiState = uiState,
            onStashMessageChange = viewModel::updateStashMessage,
            onStashIncludeUntrackedChange = viewModel::updateStashIncludeUntracked,
            onRequestDiscard = { onRequestDiscard(uiState.selectedStagePaths.sorted()) },
            onRequestStash = onRequestStash,
        )
    }
}

@Composable
private fun GitWriteBannersSection(
    uiState: GitWriteUiState,
    onDismissFeedback: () -> Unit,
) {
    val colors = GoatTheme.colors
    if (uiState.isBusy) {
        Row(
            modifier = Modifier.padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            CircularProgressIndicator(color = colors.primary, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
            Text("Applying Git change…", style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
    }

    val offlineError = uiState.lastError as? GitWriteDomainError.Offline
    if (offlineError != null) {
        GoatFeedbackBanner(message = "Host offline — ${offlineError.message}", isWarning = true)
    }
    if (uiState.hasMergeConflicts) {
        GoatFeedbackBanner(
            message = "Unresolved merge conflicts — commits, branch checkouts, and stashes are blocked until resolved.",
            isDanger = true,
        )
    }
    val feedback = uiState.feedback
    if (feedback != null && !(offlineError != null && feedback.isError)) {
        GoatFeedbackBanner(message = feedback.message, isDanger = feedback.isError, onDismiss = onDismissFeedback)
    }
}

@Composable
private fun GitFileListCard(
    title: String,
    emptyMessage: String,
    files: List<GitWorkingFile>,
    selectedPaths: Set<String>,
    rowActionTitle: String,
    rowActionIcon: ImageVector,
    batchActionLabel: String,
    batchPrimary: Boolean,
    isBusy: Boolean,
    onToggleSelection: (String) -> Unit,
    onRowAction: (String) -> Unit,
    onBatchAction: () -> Unit,
) {
    val colors = GoatTheme.colors
    GitSectionCard(spacing = 8.dp) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
            Text(
                text = files.size.toString(),
                style = GoatTokens.TabularNumericStyle,
                color = colors.foregroundMuted,
            )
            Spacer(modifier = Modifier.weight(1f))
            if (selectedPaths.isNotEmpty()) {
                if (batchPrimary) {
                    GitPrimaryActionButton(batchActionLabel, rowActionIcon, enabled = !isBusy, onClick = onBatchAction)
                } else {
                    GitOutlinedActionButton(batchActionLabel, rowActionIcon, enabled = !isBusy, destructive = false, onClick = onBatchAction)
                }
            }
        }
        if (files.isEmpty()) {
            Text(emptyMessage, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, modifier = Modifier.padding(vertical = 4.dp))
        } else {
            files.forEach { file ->
                GitWorkingFileRow(
                    file = file,
                    isSelected = file.path in selectedPaths,
                    actionTitle = rowActionTitle,
                    actionIcon = rowActionIcon,
                    isBusy = isBusy,
                    onToggleSelection = { onToggleSelection(file.path) },
                    onPrimaryAction = { onRowAction(file.path) },
                )
            }
        }
    }
}

@Composable
private fun GitDestructiveActionsCard(
    snapshot: GitRepoSnapshot,
    uiState: GitWriteUiState,
    onStashMessageChange: (String) -> Unit,
    onStashIncludeUntrackedChange: (Boolean) -> Unit,
    onRequestDiscard: () -> Unit,
    onRequestStash: () -> Unit,
) {
    val colors = GoatTheme.colors
    val discardEnabled = uiState.selectedStagePaths.isNotEmpty() && !uiState.isBusy
    val stashEnabled = snapshot.files.isNotEmpty() && !uiState.hasMergeConflicts && !uiState.isBusy

    GitSectionCard(spacing = 10.dp) {
        Text("Destructive actions", style = MaterialTheme.typography.titleMedium, color = colors.foreground)
        GitOutlinedInput(uiState.stashMessage, onStashMessageChange, "Stash message (optional)")
        GitSwitchRow("Include untracked files in stash", uiState.stashIncludeUntracked, onStashIncludeUntrackedChange)
        Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            GitOutlinedActionButton(
                label = "Discard (${uiState.selectedStagePaths.size})",
                icon = Icons.Rounded.Delete,
                enabled = discardEnabled,
                destructive = true,
                onClick = onRequestDiscard,
                modifier = Modifier.weight(1f),
            )
            GitOutlinedActionButton(
                label = "Stash tree",
                icon = Icons.Rounded.Inventory2,
                enabled = stashEnabled,
                destructive = true,
                onClick = onRequestStash,
                modifier = Modifier.weight(1f),
            )
        }
    }
}

@Composable
internal fun GitSectionCard(
    modifier: Modifier = Modifier,
    spacing: Dp = 8.dp,
    padding: Dp = 16.dp,
    content: @Composable ColumnScope.() -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(padding), verticalArrangement = Arrangement.spacedBy(spacing), content = content)
    }
}

@Composable
internal fun GitPrimaryActionButton(
    label: String,
    icon: ImageVector?,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Button(
        onClick = onClick,
        enabled = enabled,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        colors = ButtonDefaults.buttonColors(
            containerColor = colors.primary,
            contentColor = colors.onPrimary,
            disabledContainerColor = colors.groupedCard,
            disabledContentColor = colors.foregroundTertiary,
        ),
        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp),
        modifier = modifier.heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(16.dp))
            Spacer(modifier = Modifier.size(6.dp))
        }
        Text(label, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
internal fun GitOutlinedActionButton(
    label: String,
    icon: ImageVector?,
    enabled: Boolean,
    destructive: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    pill: Boolean = false,
) {
    val colors = GoatTheme.colors
    OutlinedButton(
        onClick = onClick,
        enabled = enabled,
        shape = if (pill) CircleShape else RoundedCornerShape(GoatTokens.CardRadius),
        border = BorderStroke(GoatTokens.BorderWidth, if (destructive && enabled) colors.dangerBorder else colors.border),
        colors = ButtonDefaults.outlinedButtonColors(
            containerColor = if (destructive) colors.dangerSurface else colors.groupedCard,
            contentColor = if (destructive) colors.danger else colors.foreground,
            disabledContainerColor = colors.groupedCard,
            disabledContentColor = colors.foregroundTertiary,
        ),
        contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp),
        modifier = modifier.heightIn(min = GoatTokens.MinTouchTarget),
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, modifier = Modifier.size(15.dp))
            Spacer(modifier = Modifier.size(5.dp))
        }
        Text(label, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}
