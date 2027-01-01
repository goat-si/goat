package si.goat.mobile.features.git

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowForward
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.components.DomainButtonTone
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme

data class GitConfirmUiState(
    val confirmAction: GitStackedAction? = null,
    val status: GitThreadStatusSnapshot? = null,
    val pullRequest: GitPullRequestDraft = GitPullRequestDraft(),
    val defaultBase: String? = null,
) {
    val createsPullRequest: Boolean
        get() = confirmAction == GitStackedAction.CREATE_PR || confirmAction == GitStackedAction.COMMIT_PUSH_PR

    /** On a branch of its own the pull request only needs its fields; on the default branch the person first chooses where it goes. */
    val asksAboutDefaultBranch: Boolean get() = !createsPullRequest || status?.isDefaultRef == true
    val branchName: String? get() = status?.refName
    val includesCommit: Boolean
        get() = confirmAction == GitStackedAction.COMMIT_PUSH ||
            confirmAction == GitStackedAction.COMMIT_PUSH_PR
    val canWriteSourceControl: Boolean
        get() = status?.capabilities?.canWriteSourceControl ?: true
    val canChangeThreadBranch: Boolean
        get() = status?.capabilities?.canChangeThreadBranch ?: true
    val canManageBranchRefs: Boolean
        get() = status?.capabilities?.canManageBranchRefs ?: canChangeThreadBranch
    val canFeatureBranchContinue: Boolean
        get() = if (includesCommit) canChangeThreadBranch else canManageBranchRefs

    val copy: DefaultBranchActionDialogCopy?
        get() {
            val action = confirmAction ?: return null
            val branch = branchName ?: return null
            val terminology = changeRequestTerminologyFor(status?.sourceControlProviderKind)
            return resolveDefaultBranchActionDialogCopy(
                action = action,
                branchName = branch,
                includesCommit = includesCommit,
                terminology = terminology,
            )
        }
}

/**
 * State controller for [GitConfirmDestination] mirroring RN `GitConfirmSheet.tsx`.
 * Honours `route.confirmAction` verbatim (`GitConfirmSheet.tsx:28-32, 64`).
 */
@OptIn(ExperimentalCoroutinesApi::class)
class GitConfirmController(
    private val ref: GoatThreadRef,
    confirmActionRaw: String?,
    private val gitHostCalls: GitHostCalls,
    private val scope: CoroutineScope,
    private val actionStore: GitActionStateStore = GitActionStateStore,
) {
    private val _uiState = MutableStateFlow(
        GitConfirmUiState(confirmAction = parseConfirmableAction(confirmActionRaw), pullRequest = GitPullRequestDrafts.of(ref)),
    )
    val uiState: StateFlow<GitConfirmUiState> = _uiState.asStateFlow()

    fun load() {
        scope.launch {
            when (val result = gitHostCalls.loadGitStatus(ref.environmentId, ref.threadId, refresh = false)) {
                is CoreValueResult.Success -> {
                    GitPullRequestDrafts.keepFor(ref, result.value.refName)
                    _uiState.update { it.copy(status = result.value, pullRequest = GitPullRequestDrafts.of(ref)) }
                }
                is CoreValueResult.Failure -> actionStore.showError(ref, result.message)
            }
            if (!_uiState.value.createsPullRequest) return@launch
            // Only the hint of the base field needs it, so a failure stays silent.
            val branches = gitHostCalls.listGitBranches(ref.environmentId, ref.threadId, cursor = null, limit = 100, refKind = GitRefKind.LOCAL)
            val default = (branches as? CoreValueResult.Success)?.value?.refs?.firstOrNull(GitBranchRef::isDefault)?.name
            _uiState.update { it.copy(defaultBase = default) }
        }
    }

    fun updatePullRequest(draft: GitPullRequestDraft) {
        GitPullRequestDrafts.put(ref, _uiState.value.status?.refName, draft)
        _uiState.update { it.copy(pullRequest = draft) }
    }

    private fun request(state: GitConfirmUiState, action: GitStackedAction) =
        GitStackedActionRequest(action = action, pullRequest = state.pullRequest.takeIf { state.createsPullRequest })

    /** Keeps what was typed until the pull request exists, so a failed try does not lose it. */
    private fun forgetDraftOnSuccess(running: Deferred<CoreValueResult<GitStackedActionOutcome>>) {
        // The sheet that started the action is gone by the time it ends.
        running.invokeOnCompletion { error ->
            if (error == null && running.getCompleted() is CoreValueResult.Success) GitPullRequestDrafts.clear(ref)
        }
    }

    fun continueOnDefaultBranch(onReturnToThread: () -> Unit) {
        val current = _uiState.value
        val action = current.confirmAction ?: return
        if (!current.canWriteSourceControl || current.copy == null) return
        if (actionStore.operationLabelFor(ref) != null) return
        onReturnToThread()
        forgetDraftOnSuccess(actionStore.runnerFor(ref).runStackedAction(gitHostCalls, request(current, action)))
    }

    fun moveToFeatureBranchAndContinue(onReturnToThread: () -> Unit) {
        val current = _uiState.value
        val action = current.confirmAction ?: return
        if (!current.canFeatureBranchContinue || current.copy == null) return
        if (actionStore.operationLabelFor(ref) != null) return
        onReturnToThread()
        forgetDraftOnSuccess(
            actionStore.runnerFor(ref).moveToFeatureBranchAndRunStackedAction(gitHostCalls, request(current, action), current.includesCommit),
        )
    }
}

/**
 * Entry composable for `GoatRoute.GitConfirm` — 1:1 port of RN Android `GitConfirmSheet.tsx`.
 */
@Composable
fun GitConfirmDestination(
    route: GoatRoute.GitConfirm,
    coreClient: GoatCoreClient,
) {
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()
    val controller = remember(route.ref, route.confirmAction, coreClient) {
        GitConfirmController(route.ref, route.confirmAction, coreClient, scope)
    }
    val uiState by controller.uiState.collectAsStateWithLifecycle()
    val actionSnapshot by GitActionStateStore.state.collectAsStateWithLifecycle()

    LaunchedEffect(route.ref, route.confirmAction) { controller.load() }

    val colors = GoatTheme.colors
    val busy = actionSnapshot.operationLabels[route.ref] != null
    val notification = actionSnapshot.notifications[route.ref]
    val copy = uiState.copy

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card),
    ) {
        GoatSheetHeader(
            title = if (uiState.createsPullRequest) {
                stringResource(R.string.a8_git_action_create_cr, changeRequestTerminologyFor(uiState.status?.sourceControlProviderKind).shortLabel.resolve())
            } else {
                stringResource(R.string.a8_git_confirm_action)
            },
            onClose = { navigator.goBack() },
        )

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(top = 8.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            GitActionFailureCard(
                notification = notification,
                onDismiss = { GitActionStateStore.dismissNotification(route.ref) },
            )

            if (uiState.createsPullRequest) {
                GitPullRequestForm(uiState.pullRequest, uiState.defaultBase, enabled = !busy, onChange = controller::updatePullRequest)
            }
            if (!uiState.asksAboutDefaultBranch) {
                GitSheetActionButton(
                    label = stringResource(R.string.b25_git_pr_create),
                    tone = DomainButtonTone.Primary,
                    enabled = uiState.canWriteSourceControl && copy != null && !busy,
                    onClick = { controller.continueOnDefaultBranch { returnToThreadFromGitSheets(navigator) } },
                )
                return@Column
            }

            GitSheetCard {
                Text(
                    text = copy?.title?.resolve() ?: stringResource(R.string.a8_git_confirm_fallback_title),
                    style = MaterialTheme.typography.headlineSmall,
                    color = colors.foreground,
                )
                Text(
                    text = copy?.description?.resolve() ?: stringResource(R.string.a8_git_confirm_fallback_desc),
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foregroundMuted,
                )
            }

            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                GitSheetActionButton(
                    label = copy?.continueLabel?.resolve() ?: stringResource(R.string.a8_git_continue),
                    icon = Icons.AutoMirrored.Rounded.ArrowForward,
                    tone = DomainButtonTone.Secondary,
                    enabled = uiState.canWriteSourceControl && copy != null && !busy,
                    onClick = {
                        controller.continueOnDefaultBranch {
                            returnToThreadFromGitSheets(navigator)
                        }
                    },
                )
                GitSheetActionButton(
                    label = stringResource(R.string.a8_git_feature_branch_continue),
                    icon = Icons.AutoMirrored.Rounded.CallSplit,
                    tone = DomainButtonTone.Primary,
                    enabled = uiState.canFeatureBranchContinue && copy != null && !busy,
                    onClick = {
                        controller.moveToFeatureBranchAndContinue {
                            returnToThreadFromGitSheets(navigator)
                        }
                    },
                )
            }
        }
    }
}
