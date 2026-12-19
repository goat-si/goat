package si.goat.mobile.features.pullrequests.sheets

import si.goat.mobile.features.pullrequests.data.PullRequestRefreshSignals
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.pullrequests.data.ChangeRequestTerminology
import si.goat.mobile.features.pullrequests.data.PullRequestActor
import si.goat.mobile.features.pullrequests.data.PullRequestCommentKind
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestEditComment
import si.goat.mobile.features.pullrequests.data.PullRequestEditField
import si.goat.mobile.features.pullrequests.data.PullRequestEditableCommentKind
import si.goat.mobile.features.pullrequests.data.PullRequestEnvironment
import si.goat.mobile.features.pullrequests.data.PullRequestPermissions
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.data.PullRequestUpdateInput
import si.goat.mobile.features.pullrequests.data.capitalizeTerm

data class PullRequestEditUiState(
    val target: PullRequestTarget,
    val field: PullRequestEditField,
    val detail: PullRequestDetail? = null,
    val original: String? = null,
    val value: String = "",
    val allowed: Boolean = false,
    val readOnlyReason: String? = null,
    val unchanged: Boolean = true,
    val invalid: Boolean = false,
    val busy: Boolean = false,
    val loadError: String? = null,
    val saveError: String? = null,
    val terminology: ChangeRequestTerminology = ChangeRequestTerminology.UNKNOWN,
) {
    val title: String
        get() = when (this.field) {
            PullRequestEditField.TITLE -> "Edit title"
            PullRequestEditField.BODY -> "Edit description"
            PullRequestEditField.COMMENT -> "Edit comment"
        }

    val subtitle: String get() = "#${target.number} · ${target.repository}"

    val accessibilityLabel: String
        get() = when (this.field) {
            PullRequestEditField.TITLE -> "${terminology.singular.capitalizeTerm()} title"
            PullRequestEditField.BODY -> "${terminology.singular.capitalizeTerm()} description"
            PullRequestEditField.COMMENT -> "Comment"
        }

    val placeholder: String get() = if (this.field == PullRequestEditField.TITLE) "Title" else "Write in Markdown…"

    val maxLength: Int get() = if (this.field == PullRequestEditField.TITLE) 1024 else 65_536

    val canSave: Boolean get() = allowed && !unchanged && !invalid && original != null && !busy
}

/**
 * State holder for [PullRequestEditScreen] (`PullRequestEditScreen.tsx:31-182`).
 * Edits change request title, description, or an issue/review comment using `updatePullRequest`
 * or `updatePullRequestComment`, with permission gates from [PullRequestPermissions].
 */
class PullRequestEditStateHolder(
    private val coreClient: GoatCoreClient,
    private val target: PullRequestTarget,
    private val field: PullRequestEditField,
    private val comment: PullRequestEditComment?,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
    private val onDismiss: () -> Unit,
) {
    private val _uiState = MutableStateFlow(PullRequestEditUiState(target = target, field = field))
    val uiState: StateFlow<PullRequestEditUiState> = _uiState.asStateFlow()

    private var environment: PullRequestEnvironment? = null
    private var detail: PullRequestDetail? = null
    private var draft: String? = null
    private var busy: Boolean = false
    private var loadError: String? = null
    private var saveError: String? = null

    init {
        recompute()
        load()
    }

    fun load() {
        scope.launch(dispatcher) {
            loadError = null
            recompute()
            val envResult = coreClient.loadPullRequestEnvironments()
            if (envResult is CoreValueResult.Success) {
                environment = envResult.value.firstOrNull { it.id == target.environmentId }
            }
            when (val detailResult = coreClient.loadPullRequestDetail(target.ref)) {
                is CoreValueResult.Success -> {
                    detail = detailResult.value
                    loadError = null
                }
                is CoreValueResult.Failure -> {
                    loadError = detailResult.message
                }
            }
            recompute()
        }
    }

    fun updateValue(next: String) {
        if (busy) return
        val maxLen = if (field == PullRequestEditField.TITLE) 1024 else 65_536
        draft = if (next.length <= maxLen) next else next.take(maxLen)
        recompute()
    }

    fun save() {
        val current = _uiState.value
        if (!current.canSave) return
        scope.launch(dispatcher) {
            busy = true
            saveError = null
            recompute()

            val result = when (field) {
                PullRequestEditField.COMMENT -> {
                    val targetComment = comment
                    if (targetComment == null) {
                        CoreValueResult.Failure("Comment details are missing.")
                    } else {
                        coreClient.updatePullRequestComment(
                            ref = target.ref,
                            commentId = targetComment.id,
                            kind = targetComment.kind,
                            body = current.value,
                        )
                    }
                }
                PullRequestEditField.TITLE -> coreClient.updatePullRequest(
                    PullRequestUpdateInput(ref = target.ref, title = current.value.trim()),
                )
                PullRequestEditField.BODY -> coreClient.updatePullRequest(
                    PullRequestUpdateInput(ref = target.ref, body = current.value),
                )
            }

            busy = false
            when (result) {
                is CoreValueResult.Failure -> {
                    saveError = result.message.ifBlank { "The provider refused the change." }
                    recompute()
                }
                is CoreValueResult.Success -> {
                    if (field != PullRequestEditField.COMMENT) {
                        coreClient.invalidatePullRequests(target.environmentId, target.ref)
                    }
                    PullRequestRefreshSignals.changed(target)
                    recompute()
                    onDismiss()
                }
            }
        }
    }

    private fun recompute() {
        val pr = detail
        val terminology = ChangeRequestTerminology.forProvider(pr?.provider)
        val permissions = PullRequestPermissions.of(environment, pr)
        val original = when (field) {
            PullRequestEditField.COMMENT -> comment?.body
            PullRequestEditField.TITLE -> pr?.title
            PullRequestEditField.BODY -> pr?.body
        }
        val value = draft ?: original.orEmpty()
        val allowed = when (field) {
            PullRequestEditField.COMMENT -> {
                val item = comment
                if (item == null) {
                    false
                } else {
                    val commentKind = when (item.kind) {
                        PullRequestEditableCommentKind.ISSUE_COMMENT -> PullRequestCommentKind.ISSUE_COMMENT
                        PullRequestEditableCommentKind.REVIEW_COMMENT -> PullRequestCommentKind.REVIEW_COMMENT
                    }
                    permissions.canEditComment(
                        author = item.authorLogin?.let { PullRequestActor(it) },
                        canEdit = null,
                        kind = commentKind,
                    )
                }
            }
            PullRequestEditField.TITLE, PullRequestEditField.BODY -> permissions.canEditChangeRequest
        }
        // Name the first thing in the way (`PullRequestEditScreen.tsx:73-84`).
        val readOnlyReason = when {
            pr == null || allowed -> null
            !permissions.connected -> "Reconnect to save changes."
            !permissions.canWrite -> "This device isn't allowed to change source control on this environment."
            field == PullRequestEditField.COMMENT -> "You can't edit this comment."
            else -> "You can't edit this ${terminology.singular}."
        }
        val unchanged = draft == null || draft == original
        val invalid = field == PullRequestEditField.TITLE && value.trim().isEmpty()

        _uiState.value = PullRequestEditUiState(
            target = target,
            field = field,
            detail = pr,
            original = original,
            value = value,
            allowed = allowed,
            readOnlyReason = readOnlyReason,
            unchanged = unchanged,
            invalid = invalid,
            busy = busy,
            loadError = loadError,
            saveError = saveError,
            terminology = terminology,
        )
    }
}
