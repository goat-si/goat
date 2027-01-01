package si.goat.mobile.features.git

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.toggleableState
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.DomainButton
import si.goat.mobile.designsystem.components.DomainButtonTone
import si.goat.mobile.designsystem.components.GoatDiscardDialog
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.designsystem.components.rememberDiscardGuard
import si.goat.mobile.navigation.GoatBeforeRemove
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

data class GitCommitUiState(
    val status: GitThreadStatusSnapshot? = null,
    val commitMessage: String = "",
    val excludedFiles: Set<String> = emptySet(),
    val isSubmitting: Boolean = false,
) {
    val allFiles: List<GitChangedFile> get() = status?.workingTreeFiles.orEmpty()
    val selectedFiles: List<GitChangedFile> get() = allFiles.filterNot { it.path in excludedFiles }
    /** A message no commit has taken yet, so closing would lose it. */
    val hasUnsentMessage: Boolean get() = commitMessage.isNotBlank() && !isSubmitting
    val allSelected: Boolean get() = selectedFiles.size == allFiles.size
    val noneSelected: Boolean get() = selectedFiles.isEmpty()
    val selectedInsertions: Int get() = selectedFiles.sumOf { it.insertions }
    val selectedDeletions: Int get() = selectedFiles.sumOf { it.deletions }
    val isDefaultRef: Boolean get() = status?.isDefaultRef == true
    val canWriteSourceControl: Boolean get() = status?.capabilities?.canWriteSourceControl ?: true
    val canChangeThreadBranch: Boolean get() = status?.capabilities?.canChangeThreadBranch ?: true
    val gitTextGenerationSupported: Boolean get() = status?.capabilities?.gitTextGenerationSupported ?: false

    fun canCommit(busy: Boolean, featureBranch: Boolean): Boolean {
        if (!canWriteSourceControl) return false
        if (featureBranch && !canChangeThreadBranch) return false
        if (noneSelected || busy || isSubmitting) return false
        return gitTextGenerationSupported || commitMessage.trim().isNotEmpty()
    }
}

/**
 * State controller for [GitCommitDestination] mirroring RN `GitCommitSheet.tsx`.
 */
class GitCommitController(
    private val ref: GoatThreadRef,
    private val gitHostCalls: GitHostCalls,
    private val scope: CoroutineScope,
    private val actionStore: GitActionStateStore = GitActionStateStore,
) {
    private val _uiState = MutableStateFlow(GitCommitUiState())
    val uiState: StateFlow<GitCommitUiState> = _uiState.asStateFlow()

    fun load() {
        scope.launch {
            when (val result = gitHostCalls.loadGitStatus(ref.environmentId, ref.threadId, refresh = false)) {
                is CoreValueResult.Success -> {
                    actionStore.noteFolder(ref, result.value.cwd)
                    _uiState.update { it.copy(status = result.value) }
                }
                is CoreValueResult.Failure -> actionStore.showError(ref, result.message)
            }
        }
    }

    fun updateMessage(message: String) {
        _uiState.update { it.copy(commitMessage = message) }
    }

    fun toggleFile(path: String) {
        _uiState.update { current ->
            val next = if (path in current.excludedFiles) {
                current.excludedFiles - path
            } else {
                current.excludedFiles + path
            }
            current.copy(excludedFiles = next)
        }
    }

    /** Exact RN `GitCommitSheet.tsx:157-160` select-all / deselect-all semantics. */
    fun toggleSelectAll() {
        _uiState.update { current ->
            val next = if (current.allSelected) {
                current.excludedFiles + current.allFiles.map { it.path }
            } else {
                emptySet()
            }
            current.copy(excludedFiles = next)
        }
    }

    fun submitCommit(
        featureBranch: Boolean,
        isStillFocused: () -> Boolean,
        onCommitted: () -> Unit,
    ) {
        val current = _uiState.value
        val busy = actionStore.operationLabelFor(ref) != null
        if (!current.canCommit(busy = busy, featureBranch = featureBranch)) return
        val trimmed = current.commitMessage.trim()
        val filePaths = if (current.excludedFiles.isNotEmpty()) {
            current.selectedFiles.map { it.path }
        } else {
            null
        }

        val request = GitStackedActionRequest(
            action = GitStackedAction.COMMIT,
            commitMessage = trimmed.ifEmpty { null },
            featureBranch = featureBranch,
            filePaths = filePaths,
        )
        val deferred = actionStore.runnerFor(ref).runStackedAction(gitHostCalls, request)
        scope.launch {
            _uiState.update { it.copy(isSubmitting = true) }
            try {
                val result = deferred.await()
                if (result is CoreValueResult.Success) {
                    val updated = result.value.updatedStatus ?: actionStore.latestStatusFor(ref)
                    if (updated != null) {
                        _uiState.update { it.copy(status = updated) }
                    }
                    if (isStillFocused()) onCommitted()
                }
            } finally {
                _uiState.update { it.copy(isSubmitting = false) }
            }
        }
    }
}

/**
 * Entry composable for `GoatRoute.GitCommit` — 1:1 port of RN Android `GitCommitSheet.tsx`.
 */
@Composable
fun GitCommitDestination(
    route: GoatRoute.GitCommit,
    coreClient: GoatCoreClient,
) {
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()
    val controller = remember(route.ref, coreClient) {
        GitCommitController(route.ref, coreClient, scope)
    }
    val uiState by controller.uiState.collectAsStateWithLifecycle()
    val actionSnapshot by GitActionStateStore.state.collectAsStateWithLifecycle()

    var active by remember { mutableStateOf(true) }
    DisposableEffect(Unit) {
        active = true
        onDispose { active = false }
    }
    LaunchedEffect(route.ref) { controller.load() }

    val colors = GoatTheme.colors
    val busy = actionSnapshot.operationLabels[route.ref] != null
    val notification = actionSnapshot.notifications[route.ref]
    val subtitle = uiState.status?.refName ?: stringResource(R.string.a8_git_detached_head_paren)
    val commitTitle = stringResource(R.string.a8_git_commit_title)
    val commitMessageLabel = stringResource(R.string.a8_git_commit_message)

    fun isStillFocused(): Boolean =
        active && (navigator.topRoute == null || navigator.topRoute == route)

    val discard = rememberDiscardGuard(isDirty = uiState.hasUnsentMessage, isBusy = uiState.isSubmitting, onClose = { navigator.goBack() })
    BackHandler(enabled = uiState.hasUnsentMessage, onBack = discard::close)
    GoatBeforeRemove(discard::holds)
    GoatDiscardDialog(discard)

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card),
    ) {
        GoatSheetHeader(
            title = commitTitle,
            subtitle = subtitle,
            onClose = discard::close,
            closeContentDescription = stringResource(R.string.a8_git_cancel_commit),
        )

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .padding(top = 16.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
            GitActionFailureCard(
                notification = notification,
                onDismiss = { GitActionStateStore.dismissNotification(route.ref) },
            )

            if (uiState.isDefaultRef) {
                Text(
                    text = stringResource(R.string.a8_git_default_branch_commit_hint),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.warning,
                )
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = commitMessageLabel,
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                )
                GitSheetTextField(
                    value = uiState.commitMessage,
                    onValueChange = controller::updateMessage,
                    placeholder = stringResource(R.string.a8_git_commit_message_placeholder),
                    accessibilityLabel = commitMessageLabel,
                    singleLine = false,
                    minLines = 4,
                    enabled = !busy,
                    useSubtleBackground = true,
                )
                if (uiState.gitTextGenerationSupported) {
                    Text(
                        text = stringResource(R.string.a8_git_commit_auto_generate_hint),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }

            Column {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(bottom = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Column(
                        modifier = Modifier.weight(1f),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = stringResource(R.string.a8_git_changed_files),
                            style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Bold),
                            color = colors.foreground,
                        )
                        Text(
                            text = stringResource(
                                R.string.a8_git_selected_files_summary,
                                uiState.selectedFiles.size,
                                uiState.allFiles.size,
                                formatDiffCount(uiState.selectedInsertions),
                                formatDiffCount(uiState.selectedDeletions),
                            ),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                    if (uiState.allFiles.isNotEmpty()) {
                        DomainButton(
                            label = stringResource(
                                if (uiState.allSelected) R.string.a8_git_deselect_all else R.string.a8_git_select_all,
                            ),
                            onClick = controller::toggleSelectAll,
                            tone = DomainButtonTone.Text,
                        )
                    }
                }

                if (uiState.allFiles.isEmpty()) {
                    Text(
                        text = stringResource(R.string.a8_git_no_changed_files),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(vertical = 16.dp),
                    )
                } else {
                    uiState.allFiles.forEach { file ->
                        CommitChangedFileRow(
                            file = file,
                            included = file.path !in uiState.excludedFiles,
                            onToggle = { controller.toggleFile(file.path) },
                        )
                    }
                }
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                GitSheetActionButton(
                    label = commitTitle,
                    icon = Icons.Rounded.Check,
                    tone = DomainButtonTone.Primary,
                    enabled = uiState.canCommit(busy = busy, featureBranch = false),
                    loading = uiState.isSubmitting,
                    onClick = {
                        controller.submitCommit(
                            featureBranch = false,
                            isStillFocused = ::isStillFocused,
                            onCommitted = { navigator.goBack() },
                        )
                    },
                )
                GitSheetActionButton(
                    label = stringResource(R.string.a8_git_commit_new_branch),
                    icon = Icons.AutoMirrored.Rounded.CallSplit,
                    tone = DomainButtonTone.Text,
                    enabled = uiState.canCommit(busy = busy, featureBranch = true),
                    onClick = {
                        controller.submitCommit(
                            featureBranch = true,
                            isStillFocused = ::isStillFocused,
                            onCommitted = { navigator.goBack() },
                        )
                    },
                )
            }
        }
    }
}

@Composable
private fun CommitChangedFileRow(
    file: GitChangedFile,
    included: Boolean,
    onToggle: () -> Unit,
) {
    val colors = GoatTheme.colors
    val slash = file.path.lastIndexOf('/')
    val fileName = file.path.substring(slash + 1)
    val directory = if (slash >= 0) file.path.substring(0, slash) else null

    HorizontalDivider(color = colors.divider, thickness = 0.5.dp)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 64.dp)
            .clickable(role = Role.Checkbox, onClick = onToggle)
            .semantics(mergeDescendants = true) {
                contentDescription = file.path
                toggleableState = if (included) ToggleableState.On else ToggleableState.Off
            }
            .padding(vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Box(
            modifier = Modifier
                .size(20.dp)
                .clip(CircleShape)
                .then(
                    if (included) {
                        Modifier.background(colors.primary)
                    } else {
                        Modifier.border(1.dp, colors.border, CircleShape)
                    },
                ),
            contentAlignment = Alignment.Center,
        ) {
            if (included) {
                Icon(
                    imageVector = Icons.Rounded.Check,
                    contentDescription = null,
                    tint = colors.onPrimary,
                    modifier = Modifier.size(13.dp),
                )
            }
        }
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            Text(
                text = fileName,
                style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (!directory.isNullOrEmpty()) {
                Text(
                    text = directory,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                text = "+${formatDiffCount(file.insertions)}",
                style = GoatTokens.TabularNumericStyle,
                color = colors.diffAddForeground,
            )
            Text(
                text = "\u2212${formatDiffCount(file.deletions)}",
                style = GoatTokens.TabularNumericStyle,
                color = colors.diffRemoveForeground,
            )
        }
    }
}
