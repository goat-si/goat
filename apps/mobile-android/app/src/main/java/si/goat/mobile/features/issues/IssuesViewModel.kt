package si.goat.mobile.features.issues

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.devtools.CoreValueResult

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
    val capabilities: IssueWriteResult.Capabilities? = null,
    val isSubmittingWrite: Boolean = false,
    val bannerMessage: String? = null,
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
                        items = res.value.items,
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
                    val existingNums = state.items.mapTo(HashSet()) { it.number }
                    val merged = state.items + res.value.items.filter { existingNums.add(it.number) }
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
                            comments = commentsRes.value.items,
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

    fun postComment(body: String, onSuccess: () -> Unit = {}) {
        val detail = _uiState.value.selectedDetail ?: return
        val trimmed = body.trim()
        if (trimmed.isEmpty() || _uiState.value.isSubmittingWrite) return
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
            when (val res = hostCalls.writeIssue(environmentId, cwd, detail.ref, IssueWriteInput.Comment(trimmed), accountId, threadId)) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isSubmittingWrite = false, bannerMessage = res.message)
                }
                is CoreValueResult.Success -> {
                    _uiState.update { it.copy(isSubmittingWrite = false) }
                    IssuesRefreshSignals.bump()
                    onSuccess()
                    openIssue(detail.ref)
                }
            }
        }
    }

    fun toggleIssueState() {
        val detail = _uiState.value.selectedDetail ?: return
        if (_uiState.value.isSubmittingWrite) return
        val targetState = if (detail.state == IssueState.OPEN) IssueState.CLOSED else IssueState.OPEN
        val reason = if (targetState == IssueState.CLOSED) IssueStateReason.COMPLETED else IssueStateReason.REOPENED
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
        val listed = _uiState.value.items.firstOrNull()
        val known = when {
            defaultRepository.isNotBlank() -> (listed?.host?.ifBlank { null } ?: defaultHost) to defaultRepository
            listed != null -> listed.host.ifBlank { defaultHost } to listed.repository
            else -> null
        }
        if (known == null && repositoryLookup == null) {
            _uiState.update { it.copy(bannerMessage = IssuesStrings.repositoryUnavailable()) }
            return
        }
        _uiState.update { it.copy(isSubmittingWrite = true, bannerMessage = null) }
        activeScope.launch {
            val repository = known ?: repositoryLookup?.invoke()
            if (repository == null || repository.second.isBlank()) {
                _uiState.update { it.copy(isSubmittingWrite = false, bannerMessage = IssuesStrings.repositoryUnavailable()) }
                return@launch
            }
            val placeholderRef = IssueRef(host = repository.first, repository = repository.second, number = 1)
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
            val res = hostCalls.writeIssue(
                environmentId, cwd, placeholderRef, IssueWriteInput.Create(cleanTitle, body), accountId, threadId,
            )
            when (res) {
                is CoreValueResult.Failure -> _uiState.update {
                    it.copy(isSubmittingWrite = false, bannerMessage = res.message)
                }
                is CoreValueResult.Success -> {
                    _uiState.update { it.copy(isSubmittingWrite = false) }
                    IssuesRefreshSignals.bump()
                    (res.value as? IssueWriteResult.Created)?.let { onCreated(it, repository) }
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
