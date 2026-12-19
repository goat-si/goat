package si.goat.mobile.features.diffviewer

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.DiffHunkItem
import si.goat.mobile.core.DiffScope
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PrReviewCommentItem

class DiffViewerViewModel(
    private val threadId: String? = null,
    initialScope: DiffScope = DiffScope.WORKING_TREE,
    initialFilePath: String? = null,
    coreClient: GoatCoreClient,
    private val scope: CoroutineScope? = null,
) : ViewModel() {

    @Volatile
    private var activeClient: GoatCoreClient = coreClient

    private val activeScope: CoroutineScope
        get() = scope ?: viewModelScope

    private val _uiState = MutableStateFlow(
        DiffViewerUiState(
            selectedScope = initialScope,
            selectedFilePath = initialFilePath,
        ),
    )
    val uiState: StateFlow<DiffViewerUiState> = _uiState.asStateFlow()

    private var snapshotGeneration = 0L
    private var fileGeneration = 0L

    internal fun attachClient(client: GoatCoreClient) {
        activeClient = client
    }

    fun load() {
        val gen = ++snapshotGeneration
        val currentScope = _uiState.value.selectedScope
        _uiState.update { it.copy(snapshotState = DiffViewerLoadState.Loading, actionBannerMessage = null) }
        activeScope.launch {
            when (val result = activeClient.loadDiffSnapshot(threadId, currentScope)) {
                is CoreValueResult.Failure -> {
                    if (gen != snapshotGeneration) return@launch
                    _uiState.update {
                        it.copy(
                            snapshotState = DiffViewerLoadState.Failed(result.message),
                            fileState = DiffFileLoadState.Idle,
                        )
                    }
                }
                is CoreValueResult.Success -> {
                    if (gen != snapshotGeneration) return@launch
                    val snap = result.value
                    _uiState.update { it.copy(snapshotState = DiffViewerLoadState.Loaded(snap)) }
                    val existing = _uiState.value.selectedFilePath
                    val targetPath = when {
                        existing != null && snap.files.any { it.path == existing } -> existing
                        snap.files.isNotEmpty() -> snap.files.first().path
                        else -> null
                    }
                    if (targetPath != null) {
                        loadFile(targetPath)
                    } else {
                        ++fileGeneration
                        _uiState.update {
                            it.copy(
                                selectedFilePath = null,
                                fileState = DiffFileLoadState.Idle,
                                reviewComments = emptyList(),
                            )
                        }
                    }
                }
            }
        }
    }

    fun selectScope(nextScope: DiffScope) {
        if (_uiState.value.selectedScope == nextScope && _uiState.value.snapshot != null) return
        ++fileGeneration
        _uiState.update {
            it.copy(
                selectedScope = nextScope,
                selectedFilePath = null,
                collapsedHunkIds = emptySet(),
            )
        }
        load()
    }

    fun loadFile(path: String) {
        val gen = ++fileGeneration
        val currentScope = _uiState.value.selectedScope
        _uiState.update {
            it.copy(
                selectedFilePath = path,
                collapsedHunkIds = emptySet(),
                fileState = DiffFileLoadState.Loading,
            )
        }
        activeScope.launch {
            val fileResult = activeClient.loadDiffFile(threadId, currentScope, path)
            val commentsResult = activeClient.loadDiffReviewComments(threadId, path)
            if (gen != fileGeneration) return@launch
            when (fileResult) {
                is CoreValueResult.Failure -> {
                    _uiState.update {
                        it.copy(
                            fileState = DiffFileLoadState.Failed(fileResult.message),
                            reviewComments = emptyList(),
                        )
                    }
                }
                is CoreValueResult.Success -> {
                    val comments = (commentsResult as? CoreValueResult.Success)?.value ?: emptyList()
                    _uiState.update {
                        it.copy(
                            fileState = DiffFileLoadState.Loaded(fileResult.value),
                            reviewComments = comments,
                        )
                    }
                }
            }
        }
    }

    fun toggleReviewed(path: String) {
        val currentScope = _uiState.value.selectedScope
        val gen = snapshotGeneration
        activeScope.launch {
            when (val toggled = activeClient.toggleDiffFileReviewed(threadId, currentScope, path)) {
                is CoreValueResult.Failure -> {
                    if (gen != snapshotGeneration || _uiState.value.selectedScope != currentScope) return@launch
                    _uiState.update { it.copy(actionBannerMessage = toggled.message) }
                }
                is CoreValueResult.Success -> {
                    val snapRes = activeClient.loadDiffSnapshot(threadId, currentScope)
                    val fileRes = if (_uiState.value.selectedFilePath == path) {
                        activeClient.loadDiffFile(threadId, currentScope, path)
                    } else {
                        null
                    }
                    if (gen != snapshotGeneration || _uiState.value.selectedScope != currentScope) return@launch
                    _uiState.update { current ->
                        val updatedFileState = if (current.selectedFilePath == path) {
                            (fileRes as? CoreValueResult.Success)?.let { DiffFileLoadState.Loaded(it.value) }
                                ?: current.fileState
                        } else {
                            current.fileState
                        }
                        current.copy(
                            snapshotState = (snapRes as? CoreValueResult.Success)
                                ?.let { DiffViewerLoadState.Loaded(it.value) }
                                ?: current.snapshotState,
                            fileState = updatedFileState,
                            actionBannerMessage = if (toggled.value) {
                                "Marked ${shortFileName(path)} reviewed."
                            } else {
                                "Marked ${shortFileName(path)} unreviewed."
                            },
                        )
                    }
                }
            }
        }
    }

    fun updateSearchQuery(query: String) {
        _uiState.update { it.copy(searchQuery = query) }
    }

    fun selectReviewFilter(filter: DiffReviewFilter) {
        _uiState.update { it.copy(reviewFilter = filter) }
    }

    fun resetFilters() {
        _uiState.update { it.copy(searchQuery = "", reviewFilter = DiffReviewFilter.ALL) }
    }

    fun dismissActionBanner() {
        _uiState.update { it.copy(actionBannerMessage = null) }
    }

    fun toggleHunkExpanded(hunkId: String) {
        _uiState.update { current ->
            val next = if (hunkId in current.collapsedHunkIds) {
                current.collapsedHunkIds - hunkId
            } else {
                current.collapsedHunkIds + hunkId
            }
            current.copy(collapsedHunkIds = next)
        }
    }

    fun setAllHunksExpanded(expanded: Boolean) {
        val hunks = _uiState.value.selectedFileDetail?.hunks ?: return
        _uiState.update {
            it.copy(collapsedHunkIds = if (expanded) emptySet() else hunks.mapTo(mutableSetOf()) { h -> h.id })
        }
    }

    fun copySelectedFileDiff(): String? {
        val detail = _uiState.value.selectedFileDetail ?: return null
        val formatted = DiffClipboardFormatter.formatFile(detail)
        _uiState.update {
            it.copy(
                lastCopiedText = formatted,
                actionBannerMessage = "Copied diff for ${shortFileName(detail.summary.path)}.",
            )
        }
        return formatted
    }

    fun copyHunk(hunk: DiffHunkItem): String {
        val formatted = DiffClipboardFormatter.formatHunk(hunk)
        _uiState.update {
            it.copy(
                lastCopiedText = formatted,
                actionBannerMessage = "Copied hunk ${hunk.oldStart}→${hunk.newStart}.",
            )
        }
        return formatted
    }

    fun commentsFor(hunk: DiffHunkItem): List<PrReviewCommentItem> {
        return _uiState.value.reviewComments.filter { comment ->
            val line = comment.line ?: return@filter false
            val matchesNew = hunk.newCount > 0 && line in hunk.newStart..(hunk.newStart + hunk.newCount - 1)
            val matchesOld = hunk.oldCount > 0 && line in hunk.oldStart..(hunk.oldStart + hunk.oldCount - 1)
            matchesNew || matchesOld
        }
    }

    private fun shortFileName(path: String): String = path.substringAfterLast('/')

    companion object {
        fun factory(
            threadId: String?,
            initialScope: DiffScope = DiffScope.WORKING_TREE,
            coreClient: GoatCoreClient,
        ): ViewModelProvider.Factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(DiffViewerViewModel::class.java)) {
                    "Unsupported ViewModel class: ${modelClass.name}"
                }
                return DiffViewerViewModel(
                    threadId = threadId,
                    initialScope = initialScope,
                    coreClient = coreClient,
                ) as T
            }
        }
    }
}
