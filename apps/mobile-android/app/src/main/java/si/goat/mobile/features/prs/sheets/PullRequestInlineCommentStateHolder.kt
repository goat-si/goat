package si.goat.mobile.features.prs.sheets

import java.util.UUID
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PendingReviewComment
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestPermissions
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.ReviewDraftState

data class PullRequestInlineCommentArgs(
    val target: PullRequestTarget,
    val path: String,
    val oldPath: String?,
    val position: PullRequestReviewPosition,
    val headSha: String,
    val code: String,
    val draftId: String?,
)

data class PullRequestInlineCommentUiState(
    val params: PullRequestInlineCommentArgs,
    val detail: PullRequestDetail? = null,
    val isLoading: Boolean = true,
    val loadError: String? = null,
    val draftReady: Boolean = false,
    val draftError: String? = null,
    val isEditing: Boolean = false,
    val body: String = "",
    /** [body] differs from the saved draft. */
    val unsaved: Boolean = false,
    val stale: Boolean = false,
    val canInlineComment: Boolean = false,
    val canSave: Boolean = false,
    val busy: Boolean = false,
) {
    val title: String get() = if (isEditing) "Edit review comment" else "Review comment"
    val subtitle: String get() = "#${params.target.number} · ${reviewPositionLabel(params.position)}"
}

/**
 * State holder for [PullRequestInlineCommentScreen] (`PullRequestInlineCommentScreen.tsx:31-175`).
 * Adds or replaces a [PendingReviewComment] in [PullRequestReviewDraftStore] using a stable
 * comment ID across retries, checks `headSha` staleness and [PullRequestPermissions.canInlineComment],
 * flushes persistence on save, and supports deleting an existing draft.
 */
class PullRequestInlineCommentStateHolder(
    private val coreClient: GoatCoreClient,
    private val drafts: PullRequestReviewDraftStore,
    private val params: PullRequestInlineCommentArgs,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
    private val ioDispatcher: CoroutineDispatcher = dispatcher,
    private val onDismiss: () -> Unit,
) {
    private val _uiState = MutableStateFlow(PullRequestInlineCommentUiState(params = params))
    val uiState: StateFlow<PullRequestInlineCommentUiState> = _uiState.asStateFlow()

    // Stable across retries after a failed flush (`PullRequestInlineCommentScreen.tsx:37-38`).
    private val commentId: String = params.draftId ?: UUID.randomUUID().toString()
    private var environment: PullRequestEnvironment? = null
    private var detail: PullRequestDetail? = null
    private var isLoading: Boolean = true
    private var loadError: String? = null
    private var draftState: ReviewDraftState = drafts.state.value
    private var editedBody: String? = null
    private var busy: Boolean = false

    init {
        scope.launch(dispatcher) {
            withContext(ioDispatcher) { drafts.load() }
            drafts.state.collectLatest { next ->
                draftState = next
                recompute()
            }
        }
        refresh()
    }

    fun refresh() {
        scope.launch(dispatcher) {
            isLoading = detail == null
            loadError = null
            recompute()

            val envResult = coreClient.loadPullRequestEnvironments()
            if (envResult is CoreValueResult.Success) {
                environment = envResult.value.firstOrNull { it.id == params.target.environmentId }
            }
            when (val detailResult = coreClient.loadPullRequestDetail(params.target.ref)) {
                is CoreValueResult.Success -> {
                    detail = detailResult.value
                    loadError = null
                }
                is CoreValueResult.Failure -> {
                    loadError = detailResult.message
                }
            }
            isLoading = false
            recompute()
        }
    }

    fun updateBody(next: String) {
        if (!draftState.ready || busy) return
        editedBody = if (next.length <= 65_536) next else next.take(65_536)
        recompute()
    }

    fun save() {
        val current = _uiState.value
        if (!current.canSave || busy) return
        scope.launch(dispatcher) {
            busy = true
            recompute()

            val comment = PendingReviewComment(
                id = commentId,
                path = params.path,
                position = params.position,
                body = current.body,
                headSha = params.headSha,
                code = params.code,
                oldPath = params.oldPath,
            )
            drafts.update(params.target) { draft ->
                draft.copy(comments = draft.comments.filterNot { it.id == commentId } + comment)
            }
            val savedOk = withContext(ioDispatcher) { drafts.flush() }
            busy = false
            recompute()
            if (savedOk) {
                onDismiss()
            }
        }
    }

    fun deleteDraft() {
        val savedId = params.draftId ?: return
        if (busy) return
        scope.launch(dispatcher) {
            busy = true
            recompute()
            drafts.update(params.target) { draft ->
                draft.copy(comments = draft.comments.filterNot { it.id == savedId })
            }
            withContext(ioDispatcher) { drafts.flush() }
            busy = false
            recompute()
            onDismiss()
        }
    }

    private fun recompute() {
        val pr = detail
        val permissions = PullRequestPermissions.of(environment, pr)
        val existing = params.draftId?.let { id ->
            drafts.draft(params.target).comments.firstOrNull { it.id == id }
        }
        val body = editedBody ?: existing?.body.orEmpty()
        val stale = pr != null && pr.headSha != params.headSha
        val canSave = draftState.ready &&
            body.trim().isNotEmpty() &&
            !isLoading &&
            loadError == null &&
            !stale &&
            permissions.canInlineComment &&
            !busy

        _uiState.value = PullRequestInlineCommentUiState(
            params = params,
            detail = pr,
            isLoading = isLoading,
            loadError = loadError,
            draftReady = draftState.ready,
            draftError = draftState.error,
            isEditing = existing != null,
            body = body,
            unsaved = body != existing?.body.orEmpty(),
            stale = stale,
            canInlineComment = permissions.canInlineComment,
            canSave = canSave,
            busy = busy,
        )
    }
}
