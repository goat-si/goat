package si.goat.mobile.features.git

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
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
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
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GitChangedFile
import si.goat.mobile.core.GitHostCalls
import si.goat.mobile.core.GitStackedAction
import si.goat.mobile.core.GitStackedActionOutcome
import si.goat.mobile.core.GitStackedActionRequest
import si.goat.mobile.core.GitThreadStatusSnapshot
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.domainkit.DomainButton
import si.goat.mobile.features.domainkit.DomainButtonTone
import si.goat.mobile.features.domainkit.DomainHeader
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

data class GitCommitUiState(
    val status: GitThreadStatusSnapshot? = null,
    val commitMessage: String = "",
    val excludedFiles: Set<String> = emptySet(),
    val isSubmitting: Boolean = false,
) {
    val allFiles: List<GitChangedFile> get() = status?.workingTreeFiles.orEmpty()
    val selectedFiles: List<GitChangedFile> get() = allFiles.filterNot { it.path in excludedFiles }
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
                is CoreValueResult.Success -> _uiState.update { it.copy(status = result.value) }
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

        scope.launch {
            _uiState.update { it.copy(isSubmitting = true) }
            actionStore.beginOperation(ref, "Running source control action")
            try {
                val request = GitStackedActionRequest(
                    action = GitStackedAction.COMMIT,
                    commitMessage = trimmed.ifEmpty { null },
                    featureBranch = featureBranch,
                    filePaths = filePaths,
                )
                when (val result = gitHostCalls.runGitStackedAction(ref.environmentId, ref.threadId, request)) {
                    is CoreValueResult.Success -> handleCommitSuccess(result.value, isStillFocused, onCommitted)
                    is CoreValueResult.Failure -> {
                        // Sheet and typed message stay intact on failure (GitCommitSheet.tsx:74).
                        actionStore.showError(ref, result.message)
                    }
                }
            } finally {
                actionStore.endOperation(ref)
                _uiState.update { it.copy(isSubmitting = false) }
            }
        }
    }

    private fun handleCommitSuccess(
        outcome: GitStackedActionOutcome,
        isStillFocused: () -> Boolean,
        onCommitted: () -> Unit,
    ) {
        if (outcome.updatedStatus != null) {
            _uiState.update { it.copy(status = outcome.updatedStatus) }
        }
        actionStore.showResult(
            ref,
            GitActionNotification(
                isError = false,
                title = outcome.toastTitle,
                description = outcome.toastDescription,
                prUrl = outcome.prUrl,
            ),
        )
        actionStore.bumpStatusRevision(ref)
        if (isStillFocused()) onCommitted()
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
    val uiState by controller.uiState.collectAsState()
    val actionSnapshot by GitActionStateStore.state.collectAsState()

    var active by remember { mutableStateOf(true) }
    DisposableEffect(Unit) {
        active = true
        onDispose { active = false }
    }
    LaunchedEffect(route.ref) { controller.load() }

    val colors = GoatTheme.colors
    val busy = actionSnapshot.operationLabels[route.ref] != null
    val notification = actionSnapshot.notifications[route.ref]
    val subtitle = uiState.status?.refName ?: "(detached HEAD)"

    fun isStillFocused(): Boolean =
        active && (navigator.topRoute == null || navigator.topRoute == route)

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card),
    ) {
        DomainHeader(
            title = "Commit changes",
            subtitle = subtitle,
            onClose = { navigator.goBack() },
            closeLabel = "Cancel commit",
            showBottomBorder = false,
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
                    text = "You\u2019re on the default branch. You can create a new branch when committing.",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.warning,
                )
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = "Commit message",
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                )
                GitSheetTextField(
                    value = uiState.commitMessage,
                    onValueChange = controller::updateMessage,
                    placeholder = "Describe your changes\u2026",
                    accessibilityLabel = "Commit message",
                    singleLine = false,
                    minLines = 4,
                    enabled = !busy,
                    useSubtleBackground = true,
                )
                if (uiState.gitTextGenerationSupported) {
                    Text(
                        text = "Leave empty to generate a message automatically.",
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
                            text = "Changed files",
                            style = MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.Bold),
                            color = colors.foreground,
                        )
                        Text(
                            text = "${uiState.selectedFiles.size} of ${uiState.allFiles.size} selected \u00b7 " +
                                "+${formatDiffCount(uiState.selectedInsertions)} " +
                                "\u2212${formatDiffCount(uiState.selectedDeletions)}",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                        )
                    }
                    if (uiState.allFiles.isNotEmpty()) {
                        DomainButton(
                            label = if (uiState.allSelected) "Deselect all" else "Select all",
                            onClick = controller::toggleSelectAll,
                            tone = DomainButtonTone.Text,
                        )
                    }
                }

                if (uiState.allFiles.isEmpty()) {
                    Text(
                        text = "No changed files to commit.",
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
                    label = "Commit changes",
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
                    label = "Commit on a new branch",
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
