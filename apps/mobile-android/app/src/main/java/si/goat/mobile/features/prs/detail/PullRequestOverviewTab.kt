package si.goat.mobile.features.prs.detail

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.ContextWrapper
import android.net.Uri
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.features.prs.files.PullRequestFilesStateHolder
import si.goat.mobile.features.prs.files.pullRequestFilesSectionItems
import androidx.compose.material3.HorizontalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import java.lang.ref.WeakReference
import org.json.JSONObject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestForgeActionKind
import si.goat.mobile.features.prs.data.PullRequestMergeMethod
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestUpdateMethod
import si.goat.mobile.features.prs.ui.PullRequestCardGroup
import si.goat.mobile.features.prs.ui.PullRequestToolbarClearance
import si.goat.mobile.features.threads.newtask.NewTaskFlowHolder
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.RichContentWebLinks

internal tailrec fun Context.findComponentActivity(): ComponentActivity? = when (this) {
    is ComponentActivity -> this
    is ContextWrapper -> baseContext.findComponentActivity()
    else -> null
}

/**
 * The app's new-task drafts, for the helper that starts a new thread. The draft screen reads its text from this store,
 * which lives in the activity (NewTaskFlowHolder), so the pull request screens hand it over when they are drawn.
 */
internal object PullRequestNewTaskDrafts {
    @Volatile
    private var store: WeakReference<NewTaskFlowStore>? = null

    fun attach(drafts: NewTaskFlowStore) {
        if (store?.get() !== drafts) store = WeakReference(drafts)
    }

    fun current(): NewTaskFlowStore? = store?.get()
}

/** The text an agent helper leaves in a thread's draft: the pull request, the diff file on screen, then the task prompt. */
internal object PullRequestHelperPrompts {
    private const val MAX_CONTEXT_PATH = 2048

    /** Puts the prompt of [task] in a linked thread's draft; typed text stays and an earlier helper's prompt goes. */
    fun replaceIn(
        draft: String,
        pr: PullRequestDetail,
        task: PullRequestAgentTask,
        terminology: ChangeRequestTerminology,
        previousPrompt: String?,
        filePath: String?,
    ): String {
        // The earlier prompt goes first, so this one replaces it even when the file changed in between.
        val replaced = PullRequestAgentLogic.appendPrompt(draft, PullRequestAgentTask.ASK, terminology, previousPrompt)
        // The same prompt left by another screen moves to the end; one the person added to stays as it is.
        val prompt = PullRequestAgentLogic.prompt(task, terminology)
        val kept = if (prompt.isEmpty()) replaced else replaced.replace(Regex("\n\n" + Regex.escape(prompt) + "(?=\n\n|\\z)"), "")
        val withContext = if (task == PullRequestAgentTask.ASK && filePath == null) kept else withContext(kept, pr, filePath)
        return PullRequestAgentLogic.appendPrompt(withContext, task, terminology)
    }

    /** Fills the draft of a new thread that works in a worktree on the pull request's head. */
    fun writeNewTask(
        store: NewTaskFlowStore,
        requestId: String,
        project: NewTaskProjectRef,
        pr: PullRequestDetail,
        task: PullRequestAgentTask,
        terminology: ChangeRequestTerminology,
        filePath: String?,
    ) {
        store.update(requestId) {
            it.copy(
                project = project,
                text = PullRequestAgentLogic.appendPrompt(withContext("", pr, filePath), task, terminology),
                workspaceMode = NewTaskWorkspaceMode.WORKTREE,
                selectedBranch = pr.headBranch,
                worktreePath = null,
                startFromOrigin = false,
                pullRequestReference = pr.url,
            )
        }
    }

    /** Names the pull request, and the diff file on screen, that a prompt is about (RN pullRequestComposerContext). */
    private fun withContext(text: String, pr: PullRequestDetail, filePath: String?): String {
        val file = filePath?.trim()?.take(MAX_CONTEXT_PATH)?.takeIf { it.isNotEmpty() }
        val context = listOfNotNull(pr.url, file?.let { "File: ${quoted(it)}" })
            .filter { it !in text }.joinToString("\n")
        return listOf(text.trimEnd(), context).filter { it.isNotEmpty() }.joinToString("\n\n")
    }

    /** A JSON string like RN's JSON.stringify; Android's own quoting also escapes each slash. */
    private fun quoted(path: String): String = JSONObject.quote(path).replace("\\/", "/")
}

/** The tabs' first row. Every tab draws it, so it also hands the activity's new-task drafts to the agent helpers. */
@Composable
internal fun DetailTabHeader(
    state: PullRequestDetailUiState,
    pr: PullRequestDetail,
    onSelectTab: (PullRequestDetailTab) -> Unit,
    onSelectStatusAction: (PullRequestAction) -> Unit,
    onCopyBranch: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    val activity = LocalContext.current.findComponentActivity()
    SideEffect {
        if (activity != null) PullRequestNewTaskDrafts.attach(ViewModelProvider(activity)[NewTaskFlowHolder::class.java].store)
    }
    val availableStatusActions = remember(state.detail, state.actionBusy, state.permissions) {
        PullRequestActionsLogic.STATUS_ACTIONS.filter(state::isActionAvailable)
    }
    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        PullRequestIdentitySection(
            pr = pr,
            availableStatusActions = availableStatusActions,
            onSelectStatusAction = onSelectStatusAction,
            onCopyBranch = onCopyBranch,
        )
        PullRequestSegmentedControl(
            selectedTab = state.selectedTab,
            showGuide = state.guidesEnabled,
            onSelect = onSelectTab,
        )
    }
}

/**
 * Overview tab LazyColumn (RN `PullRequestRouteScreen.tsx:121-159, 340-368`).
 */
@Composable
internal fun OverviewTabContent(
    state: PullRequestDetailUiState,
    pr: PullRequestDetail,
    descriptionExpanded: Boolean,
    onDescriptionExpandedChange: (Boolean) -> Unit,
    canDrawReviewers: Boolean,
    canDrawLabels: Boolean,
    canDrawThread: Boolean,
    canDrawLayer: (Int) -> Boolean,
    listState: LazyListState,
    filesSection: PullRequestFilesStateHolder?,
    filesJumpPending: Boolean,
    onFilesJumpHandled: () -> Unit,
    onSelectTab: (PullRequestDetailTab) -> Unit,
    onSelectStatusAction: (PullRequestAction) -> Unit,
    onCopyBranch: (String) -> Unit,
    onOpenLayer: (Int) -> Unit,
    onOpenReviewers: () -> Unit,
    onOpenLabels: () -> Unit,
    onSelectAgentEvent: (String) -> Unit,
    onApproveWorkflows: () -> Unit,
    onUpdateBranch: (PullRequestUpdateMethod) -> Unit,
    onSelectMergeMethod: (PullRequestMergeMethod) -> Unit,
    onPerformImmediateAction: (PullRequestAction) -> Unit,
    onConfirmMerge: (PullRequestAction, PullRequestMergeMethod?) -> Unit,
    onRetryStack: () -> Unit,
    onTaskToggle: (Int, Boolean) -> Unit,
    onToggleReaction: (PullRequestReactionContent, Boolean) -> Unit,
    onOpenUrl: (String) -> Unit,
    onForgeAction: (PullRequestForgeActionKind) -> Unit = {},
) {
    val forgeActions = remember(state.detail, state.permissions) { state.forgeActions }
    val colors = GoatTheme.colors
    val shownReactions = remember(state.activity?.reactions, state.pendingReactions) {
        PullRequestReactionsLogic.applyPending(state.activity?.reactions.orEmpty(), state.pendingReactions)
    }
    val filesState = filesSection?.uiState?.collectAsStateWithLifecycle()?.value
    // The toolbar's Changed files button scrolls here (RN jumpToFiles, PullRequestRouteScreen.tsx:317-331).
    val filesHeaderIndex = if (state.stack != null) 5 else 4
    LaunchedEffect(filesJumpPending, filesState != null) {
        if (filesJumpPending && filesState != null) {
            listState.animateScrollToItem(filesHeaderIndex)
            onFilesJumpHandled()
        }
    }
    // Sections are 20dp apart; the file rows below them sit flush, as one list (RN overview list).
    val section = Modifier.padding(top = 20.dp)
    LazyColumn(
        state = listState,
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 12.dp, bottom = PullRequestToolbarClearance),
    ) {
        item(key = "header") {
            DetailTabHeader(
                state = state,
                pr = pr,
                onSelectTab = onSelectTab,
                onSelectStatusAction = onSelectStatusAction,
                onCopyBranch = onCopyBranch,
            )
        }
        if (state.stack != null) {
            item(key = "stack") {
                PullRequestStackCard(
                    modifier = section,
                    currentNumber = pr.number,
                    stack = state.stack,
                    isFresh = state.stackFresh,
                    canOpenLayer = canDrawLayer,
                    onOpenLayer = onOpenLayer,
                )
            }
        }
        item(key = "status-group") {
            PullRequestCardGroup(section) {
                PullRequestChecksRow(
                    state = state,
                    pr = pr,
                    canDrawThread = canDrawThread,
                    onSelectAgentEvent = onSelectAgentEvent,
                    onApproveWorkflows = onApproveWorkflows,
                    onOpenUrl = onOpenUrl,
                    forgeActions = forgeActions,
                    onForgeAction = onForgeAction,
                )
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                PullRequestReviewersRow(
                    state = state,
                    pr = pr,
                    activity = state.activity,
                    canDrawReviewers = canDrawReviewers,
                    onOpenReviewers = onOpenReviewers,
                    onOpenUrl = onOpenUrl,
                )
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                PullRequestBranchRow(
                    state = state,
                    pr = pr,
                    canDrawThread = canDrawThread,
                    onUpdateBranch = onUpdateBranch,
                    onSelectAgentEvent = onSelectAgentEvent,
                )
                PullRequestMergeQueueRow(pr, forgeActions, state.actionBusy, onForgeAction)
                PullRequestMergeControls(
                    state = state,
                    pr = pr,
                    onSelectMethod = onSelectMergeMethod,
                    onPerformImmediateAction = onPerformImmediateAction,
                    onConfirmMerge = onConfirmMerge,
                    onRetryStack = onRetryStack,
                )
            }
        }
        item(key = "labels") {
            PullRequestLabelsSection(
                modifier = section,
                pr = pr,
                canEdit = state.permissions.canWrite,
                canDrawLabels = canDrawLabels,
                onEditLabels = onOpenLabels,
            )
        }
        item(key = "description") {
            PullRequestDescriptionSection(
                modifier = section,
                markdown = state.effectiveDescriptionBody,
                provider = pr.provider,
                changeRequestUrl = pr.url,
                expanded = descriptionExpanded,
                onExpandedChange = onDescriptionExpandedChange,
                onTaskToggle = if (state.permissions.canEditChangeRequest) onTaskToggle else null,
                onOpenUrl = onOpenUrl,
                footer = {
                    if (state.activity != null) {
                        PullRequestReactionsRow(
                            reactions = shownReactions,
                            canReact = state.permissions.canReact,
                            onToggle = onToggleReaction,
                        )
                    }
                },
            )
        }
        if (filesSection != null && filesState != null) {
            pullRequestFilesSectionItems(target = state.target, state = filesState, holder = filesSection)
        }
    }
}

/** RN `pullRequestLink.ts:copyPullRequestLink` using Android system clipboard. */
internal fun copyToClipboard(context: Context, text: String) {
    val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
    manager.setPrimaryClip(ClipData.newPlainText("Pull request link", text))
}

/** RN `pullRequestLink.ts:sharePullRequestLink` using Android system share sheet. */
internal fun sharePullRequestLink(context: Context, pr: PullRequestDetail) {
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_SUBJECT, pr.title)
        putExtra(Intent.EXTRA_TEXT, pr.url)
    }
    runCatching {
        context.startActivity(Intent.createChooser(send, "Share\u2026").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}

/** The text of a pull request comes from anyone, so it may not open pairing either. */
internal fun openExternalUrl(context: Context, url: String) {
    if (!url.startsWith("mailto:", ignoreCase = true)) return RichContentWebLinks.openBrowserOrSay(context, url)
    runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
        .onFailure { RichContentWebLinks.sayNotOpened(context) }
}
