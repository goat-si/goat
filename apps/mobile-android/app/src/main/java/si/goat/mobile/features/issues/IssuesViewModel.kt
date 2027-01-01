package si.goat.mobile.features.issues

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.designsystem.components.UnsentText
import si.goat.mobile.features.devtools.CoreValueResult

private const val SEARCH_DELAY_MS = 250L

data class IssuesUiState(
    val stateFilter: IssueState = IssueState.OPEN,
    val query: String = "",
    val assignedToMe: Boolean = false,
    val items: List<IssueListItem> = emptyList(),
    val isLoading: Boolean = false,
    val isLoadingMore: Boolean = false,
    val hasMore: Boolean = false,
    val nextPage: Int? = null,
    val nextOffset: Int? = null,
    val errorMessage: String? = null,
    val selectedDetail: IssueDetail? = null,
    val isLoadingDetail: Boolean = false,
    val detailErrorMessage: String? = null,
    val comments: List<IssueComment> = emptyList(),
    val commentsPage: Int? = null,
    val hasOlderComments: Boolean = false,
    val isLoadingComments: Boolean = false,
    /** False until the computer has answered, so that an empty list does not pass for an issue without comments. */
    val hasLoadedComments: Boolean = false,
    val capabilities: IssueWriteResult.Capabilities? = null,
    val isSubmittingWrite: Boolean = false,
    val bannerMessage: String? = null,
    /** Set while the edit sheet of the open issue is shown. */
    val editor: IssueEditorState? = null,
    /** The pickers of the new issue form, once the computer said the account may use them. */
    val newIssue: NewIssueMetadata? = null,
)

/**
 * ViewModel driving Forge Issues list, detail, comments, creation, comment posting, and open/close mutations.
 */
class IssuesViewModel(
    private val hostCalls: IssuesHostCalls,
    private val environmentId: String,
    private val cwd: String,
    private val defaultHost: String = "github.com",
    private val defaultRepository: String = "",
    private val threadId: String? = null,
    private val scope: CoroutineScope? = null,
    /** Host and repository when neither the project nor a listed issue names them. */
    private val repositoryLookup: (suspend () -> Pair<String, String>?)? = null,
) : ViewModel() {

    private val activeScope: CoroutineScope get() = scope ?: viewModelScope
    private val _uiState = MutableStateFlow(IssuesUiState())
    val uiState: StateFlow<IssuesUiState> = _uiState.asStateFlow()

    private var listGeneration = 0L
    private var detailGeneration = 0L
    private var candidatesJob: Job? = null
    private var seenWrites = IssuesRefreshSignals.writes.value
    private val capabilitiesByRef = LinkedHashMap<IssueRef, IssueWriteResult.Capabilities>()

    fun updateQuery(query: String) {
        _uiState.update { it.copy(query = query) }
    }

    fun selectStateFilter(state: IssueState) {
        if (_uiState.value.stateFilter == state) return
        _uiState.update { it.copy(stateFilter = state) }
        loadIssues()
    }

    fun toggleAssignedToMe() {
        _uiState.update { it.copy(assignedToMe = !it.assignedToMe) }
        loadIssues()
    }

    fun dismissBanner() {
        _uiState.update { it.copy(bannerMessage = null) }
    }

    fun closeDetail() {
        detailGeneration += 1L
        _uiState.update {
            it.copy(
                selectedDetail = null,
                editor = null,
                isLoadingDetail = false,
                detailErrorMessage = null,
                comments = emptyList(),
                commentsPage = null,
                hasOlderComments = false,
            )
        }
    }

    fun loadIssues() {
        val gen = ++listGeneration
        val snapshot = _uiState.value
        _uiState.update { it.copy(isLoading = true, errorMessage = null) }
        activeScope.launch {
            val res = hostCalls.searchIssues(
                environmentId = environmentId,
                cwd = cwd,
                input = IssueSearchInput(
                    state = snapshot.stateFilter,
                    query = snapshot.query,
                    assignedToMe = snapshot.assignedToMe,
                    page = 1,
                ),
                threadId = threadId,
            )
            if (gen != listGeneration) return@launch
            when (res) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isLoading = false, errorMessage = res.message)
                }
                is CoreValueResult.Success -> _uiState.update {
                    it.copy(
                        isLoading = false,
                        errorMessage = null,
                        items = res.value.items.distinctBy { item -> item.repository to item.number },
                        hasMore = res.value.hasMore,
                        nextPage = res.value.nextPage,
                        nextOffset = res.value.nextOffset,
                    )
                }
            }
        }
    }

    /** Reads the list again when [writes] says an issue changed since it was last read. */
    fun reloadAfterWrite(writes: Long) {
        if (writes == seenWrites) return
        seenWrites = writes
        loadIssues()
    }

    fun loadMoreIssues() {
        val current = _uiState.value
        val nextPage = current.nextPage ?: return
        if (current.isLoading || current.isLoadingMore || !current.hasMore) return
        val gen = listGeneration
        _uiState.update { it.copy(isLoadingMore = true) }
        activeScope.launch {
            val res = hostCalls.searchIssues(
                environmentId = environmentId,
                cwd = cwd,
                input = IssueSearchInput(
                    state = current.stateFilter,
                    query = current.query,
                    assignedToMe = current.assignedToMe,
                    page = nextPage,
                    offset = current.nextOffset,
                ),
                threadId = threadId,
            )
            if (gen != listGeneration) return@launch
            when (res) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isLoadingMore = false, bannerMessage = res.message)
                }
                is CoreValueResult.Success -> _uiState.update { state ->
                    val merged = (state.items + res.value.items).distinctBy { it.repository to it.number }
                    state.copy(
                        isLoadingMore = false,
                        items = merged,
                        hasMore = res.value.hasMore,
                        nextPage = res.value.nextPage,
                        nextOffset = res.value.nextOffset,
                    )
                }
            }
        }
    }

    fun openIssue(ref: IssueRef) {
        val gen = ++detailGeneration
        _uiState.update {
            it.copy(
                isLoadingDetail = true,
                detailErrorMessage = null,
                capabilities = capabilitiesByRef[ref],
                comments = emptyList(),
                hasLoadedComments = false,
                commentsPage = null,
                hasOlderComments = false,
            )
        }
        activeScope.launch {
            val detailRes = hostCalls.getIssue(environmentId, cwd, ref, threadId)
            if (gen != detailGeneration) return@launch
            when (detailRes) {
                is CoreValueResult.Failure -> {
                    _uiState.update { it.copy(isLoadingDetail = false, detailErrorMessage = detailRes.message) }
                    return@launch
                }
                is CoreValueResult.Success -> {
                    _uiState.update { it.copy(isLoadingDetail = false, selectedDetail = detailRes.value) }
                }
            }
            when (val commentsRes = hostCalls.listIssueComments(environmentId, cwd, ref, page = 0, threadId = threadId)) {
                is CoreValueResult.Success -> if (gen == detailGeneration) {
                    _uiState.update {
                        it.copy(
                            comments = commentsRes.value.items.distinctBy { comment -> comment.id },
                            hasLoadedComments = true,
                            commentsPage = commentsRes.value.page,
                            hasOlderComments = commentsRes.value.hasOlder,
                        )
                    }
                }
                is CoreValueResult.Failure -> if (gen == detailGeneration) {
                    _uiState.update { it.copy(bannerMessage = commentsRes.message) }
                }
            }
            val capsRes = ensureCapabilities(ref)
            if (gen == detailGeneration && capsRes is CoreValueResult.Success) {
                _uiState.update { it.copy(capabilities = capsRes.value) }
            }
        }
    }

    fun loadOlderComments() {
        val current = _uiState.value
        val detail = current.selectedDetail ?: return
        val currentPage = current.commentsPage ?: return
        if (!current.hasOlderComments || currentPage <= 1 || current.isLoadingComments) return
        val gen = detailGeneration
        _uiState.update { it.copy(isLoadingComments = true) }
        activeScope.launch {
            val res = hostCalls.listIssueComments(environmentId, cwd, detail.ref, page = currentPage - 1, threadId = threadId)
            if (gen != detailGeneration) return@launch
            when (res) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isLoadingComments = false, bannerMessage = res.message)
                }
                is CoreValueResult.Success -> _uiState.update { state ->
                    val existingIds = state.comments.mapTo(HashSet()) { it.id }
                    val older = res.value.items.filter { existingIds.add(it.id) }
                    state.copy(
                        isLoadingComments = false,
                        comments = older + state.comments,
                        commentsPage = res.value.page ?: (currentPage - 1),
                        hasOlderComments = res.value.hasOlder,
                    )
                }
            }
        }
    }

    internal fun postComment(comment: UnsentText) {
        val detail = _uiState.value.selectedDetail ?: return
        if (comment.text.isBlank() || comment.isSending || _uiState.value.isSubmittingWrite) return
        _uiState.update { it.copy(isSubmittingWrite = true, bannerMessage = null) }
        activeScope.launch {
            val isPosted = try {
                comment.send { text ->
                    val account = when (val capabilities = ensureCapabilities(detail.ref)) {
                        is CoreValueResult.Failure -> capabilities
                        is CoreValueResult.Success -> capabilities.value.accountId.takeIf { it.isNotBlank() }?.let { CoreValueResult.Success(it) }
                            ?: CoreValueResult.Failure(IssuesStrings.writeAccountUnavailable())
                    }
                    val result = when (account) {
                        is CoreValueResult.Failure -> account
                        is CoreValueResult.Success ->
                            hostCalls.writeIssue(environmentId, cwd, detail.ref, IssueWriteInput.Comment(text.trim()), account.value, threadId)
                    }
                    _uiState.update { it.copy(bannerMessage = (result as? CoreValueResult.Failure)?.message) }
                    result is CoreValueResult.Success
                }
            } finally {
                _uiState.update { it.copy(isSubmittingWrite = false) }
            }
            if (isPosted) {
                IssuesRefreshSignals.bump()
                openIssue(detail.ref)
            }
        }
    }

    /** Edits the open issue. Its description is locked when only a part of it was loaded. */
    fun openEditor() {
        val state = _uiState.value
        val detail = state.selectedDetail ?: return
        val caps = state.capabilities ?: return
        if (!caps.update || state.isSubmittingWrite) return
        _uiState.update { it.copy(editor = IssueEditorState.of(detail, caps.metadata), bannerMessage = null) }
        if (caps.metadata) searchCandidates("")
    }

    fun closeEditor() {
        candidatesJob?.cancel()
        _uiState.update { it.copy(editor = null) }
    }

    internal fun updateEditor(edit: IssueEditorState.() -> IssueEditorState) = _uiState.update { it.copy(editor = it.editor?.edit()) }

    /** Labels and people whose name has [query]; the newest search wins. */
    fun searchCandidates(query: String) {
        val state = _uiState.value
        val ref = state.editor?.original?.ref ?: return
        val accountId = state.capabilities?.accountId?.takeIf { it.isNotBlank() } ?: return
        val clean = query.take(IssueEditorState.MAX_QUERY)
        updateEditor { copy(query = clean, isLoadingOptions = true) }
        candidatesJob?.cancel()
        candidatesJob = activeScope.launch {
            if (clean.isNotEmpty()) delay(SEARCH_DELAY_MS)
            val answer = hostCalls.writeIssue(environmentId, cwd, ref, IssueWriteInput.Candidates(clean.trim().ifEmpty { null }), accountId, threadId)
            when (answer) {
                is CoreValueResult.Failure -> updateEditor { copy(isLoadingOptions = false, error = answer.message) }
                is CoreValueResult.Success -> {
                    val found = answer.value as? IssueWriteResult.Candidates
                    updateEditor {
                        copy(
                            isLoadingOptions = false,
                            labelOptions = found?.labels.orEmpty(),
                            assigneeOptions = found?.assignees.orEmpty(),
                            optionsTruncated = found?.truncated == true,
                        )
                    }
                }
            }
        }
    }

    /** Saves only what changed. A refused save keeps the sheet and its text. */
    fun saveEditor() {
        val state = _uiState.value
        val editor = state.editor?.takeIf { it.canSave } ?: return
        val change = editor.change ?: return
        val accountId = state.capabilities?.accountId?.takeIf { it.isNotBlank() } ?: return
        if (state.isSubmittingWrite) return
        _uiState.update { it.copy(isSubmittingWrite = true, editor = editor.copy(error = null)) }
        activeScope.launch {
            val ref = editor.original.ref
            when (val res = hostCalls.writeIssue(environmentId, cwd, ref, change, accountId, threadId)) {
                is CoreValueResult.Failure -> _uiState.update {
                    // The sheet may have been closed while the answer was on its way.
                    if (it.editor == null) it.copy(isSubmittingWrite = false, bannerMessage = res.message)
                    else it.copy(isSubmittingWrite = false, editor = it.editor.copy(error = res.message))
                }
                is CoreValueResult.Success -> {
                    candidatesJob?.cancel()
                    _uiState.update { state ->
                        val shown = state.selectedDetail
                        state.copy(isSubmittingWrite = false, editor = null, selectedDetail = if (shown?.ref == ref) shown.with(change) else shown)
                    }
                    IssuesRefreshSignals.bump()
                    openIssue(ref)
                }
            }
        }
    }

    fun toggleIssueState() {
        val open = (_uiState.value.selectedDetail ?: return).state == IssueState.OPEN
        changeIssueState(if (open) IssueStateReason.COMPLETED else IssueStateReason.REOPENED)
    }

    /** Closes the open issue as [reason], or reopens it with [IssueStateReason.REOPENED]. */
    fun changeIssueState(reason: IssueStateReason) {
        val detail = _uiState.value.selectedDetail ?: return
        if (_uiState.value.isSubmittingWrite) return
        val targetState = if (reason == IssueStateReason.REOPENED) IssueState.OPEN else IssueState.CLOSED
        _uiState.update { it.copy(isSubmittingWrite = true, bannerMessage = null) }
        activeScope.launch {
            val accountId = when (val capsRes = ensureCapabilities(detail.ref)) {
                is CoreValueResult.Failure -> {
                    _uiState.update { it.copy(isSubmittingWrite = false, bannerMessage = capsRes.message) }
                    return@launch
                }
                is CoreValueResult.Success -> capsRes.value.accountId.takeIf { it.isNotBlank() } ?: run {
                    _uiState.update { it.copy(isSubmittingWrite = false, bannerMessage = IssuesStrings.writeAccountUnavailable()) }
                    return@launch
                }
            }
            val res = hostCalls.writeIssue(
                environmentId, cwd, detail.ref, IssueWriteInput.State(targetState, reason), accountId, threadId,
            )
            when (res) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isSubmittingWrite = false, bannerMessage = res.message)
                }
                is CoreValueResult.Success -> {
                    _uiState.update { it.copy(isSubmittingWrite = false) }
                    IssuesRefreshSignals.bump()
                    openIssue(detail.ref)
                }
            }
        }
    }

    fun createIssue(
        title: String,
        body: String,
        onCreated: (IssueWriteResult.Created, repository: Pair<String, String>) -> Unit = { _, _ -> },
    ) {
        val cleanTitle = title.trim()
        if (cleanTitle.isEmpty() || _uiState.value.isSubmittingWrite) return
        if (knownRepository() == null && repositoryLookup == null) {
            _uiState.update { it.copy(bannerMessage = IssuesStrings.repositoryUnavailable()) }
            return
        }
        _uiState.update { it.copy(isSubmittingWrite = true, bannerMessage = null) }
        activeScope.launch {
            val repository = newIssueRepository()
            if (repository == null) {
                _uiState.update { it.copy(isSubmittingWrite = false, bannerMessage = IssuesStrings.repositoryUnavailable()) }
                return@launch
            }
            val placeholderRef = newIssueRef(repository)
            val accountId = when (val capsRes = ensureCapabilities(placeholderRef)) {
                is CoreValueResult.Failure -> {
                    _uiState.update { it.copy(isSubmittingWrite = false, bannerMessage = capsRes.message) }
                    return@launch
                }
                is CoreValueResult.Success -> capsRes.value.accountId.takeIf { it.isNotBlank() } ?: run {
                    _uiState.update { it.copy(isSubmittingWrite = false, bannerMessage = IssuesStrings.writeAccountUnavailable()) }
                    return@launch
                }
            }
            val metadata = _uiState.value.newIssue
            val input = IssueWriteInput.Create(
                title = cleanTitle,
                body = body,
                labels = metadata?.labels?.takeIf { it.isNotEmpty() },
                assignees = metadata?.assignees?.takeIf { it.isNotEmpty() },
            )
            val res = hostCalls.writeIssue(environmentId, cwd, placeholderRef, input, accountId, threadId)
            when (res) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isSubmittingWrite = false, bannerMessage = res.message)
                }
                is CoreValueResult.Success -> {
                    _uiState.update { it.copy(isSubmittingWrite = false, newIssue = it.newIssue?.copy(labels = emptyList(), assignees = emptyList())) }
                    IssuesRefreshSignals.bump()
                    (res.value as? IssueWriteResult.Created)?.let { onCreated(it, repository) }
                }
            }
        }
    }

    private fun knownRepository(): Pair<String, String>? {
        val listed = _uiState.value.items.firstOrNull()
        return when {
            defaultRepository.isNotBlank() -> (listed?.host?.ifBlank { null } ?: defaultHost) to defaultRepository
            listed != null -> listed.host.ifBlank { defaultHost } to listed.repository
            else -> null
        }
    }

    private suspend fun newIssueRepository(): Pair<String, String>? =
        (knownRepository() ?: repositoryLookup?.invoke())?.takeIf { it.second.isNotBlank() }

    /** Writes name an issue; for one that does not exist yet only the repository counts. */
    private fun newIssueRef(repository: Pair<String, String>) = IssueRef(host = repository.first, repository = repository.second, number = 1)

    /** Offers labels and people for the new issue. Without the permission, or when the computer cannot say, the form stays as it is. */
    fun prepareNewIssue() {
        if (_uiState.value.newIssue != null) return
        activeScope.launch {
            val repository = newIssueRepository() ?: return@launch
            val caps = (ensureCapabilities(newIssueRef(repository)) as? CoreValueResult.Success)?.value ?: return@launch
            if (!caps.metadata || caps.accountId.isBlank()) return@launch
            _uiState.update { it.copy(newIssue = it.newIssue ?: NewIssueMetadata()) }
            searchNewIssueCandidates("")
        }
    }

    internal fun updateNewIssue(edit: NewIssueMetadata.() -> NewIssueMetadata) = _uiState.update { it.copy(newIssue = it.newIssue?.edit()) }

    /** Labels and people for the new issue whose name has [query]; the newest search wins. */
    fun searchNewIssueCandidates(query: String) {
        if (_uiState.value.newIssue == null) return
        val clean = query.take(IssueEditorState.MAX_QUERY)
        updateNewIssue { copy(query = clean, isLoadingOptions = true, error = null) }
        candidatesJob?.cancel()
        candidatesJob = activeScope.launch {
            if (clean.isNotEmpty()) delay(SEARCH_DELAY_MS)
            val ref = newIssueRepository()?.let(::newIssueRef) ?: return@launch
            val accountId = (ensureCapabilities(ref) as? CoreValueResult.Success)?.value?.accountId ?: return@launch
            val answer = hostCalls.writeIssue(environmentId, cwd, ref, IssueWriteInput.Candidates(clean.trim().ifEmpty { null }), accountId, threadId)
            when (answer) {
                is CoreValueResult.Failure -> updateNewIssue { copy(isLoadingOptions = false, error = answer.message) }
                is CoreValueResult.Success -> {
                    val found = answer.value as? IssueWriteResult.Candidates
                    updateNewIssue {
                        copy(
                            isLoadingOptions = false,
                            labelOptions = found?.labels.orEmpty(),
                            assigneeOptions = found?.assignees.orEmpty(),
                            optionsTruncated = found?.truncated == true,
                        )
                    }
                }
            }
        }
    }

    private suspend fun ensureCapabilities(ref: IssueRef): CoreValueResult<IssueWriteResult.Capabilities> {
        capabilitiesByRef[ref]?.let { return CoreValueResult.Success(it) }
        return when (val res = hostCalls.writeIssue(environmentId, cwd, ref, IssueWriteInput.Capabilities, null, threadId)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val caps = res.value as? IssueWriteResult.Capabilities
                    ?: return CoreValueResult.Failure(IssuesStrings.writeAccountUnavailable(), isUnavailable = false)
                capabilitiesByRef[ref] = caps
                if (_uiState.value.selectedDetail?.ref == ref) {
                    _uiState.update { it.copy(capabilities = caps) }
                }
                CoreValueResult.Success(caps)
            }
        }
    }
}
