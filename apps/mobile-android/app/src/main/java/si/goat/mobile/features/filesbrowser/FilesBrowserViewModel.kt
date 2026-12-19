package si.goat.mobile.features.filesbrowser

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
import si.goat.mobile.core.FileEntryKind
import si.goat.mobile.core.FileTreeEntryItem
import si.goat.mobile.core.GoatCoreClient

class FilesBrowserViewModel(
    private val threadId: String? = null,
    coreClient: GoatCoreClient,
    private val scope: CoroutineScope? = null,
) : ViewModel() {

    @Volatile
    private var activeClient: GoatCoreClient = coreClient

    private val activeScope: CoroutineScope
        get() = scope ?: viewModelScope

    private val _uiState = MutableStateFlow(FilesBrowserUiState())
    val uiState: StateFlow<FilesBrowserUiState> = _uiState.asStateFlow()

    private var treeGeneration = 0L
    private var previewGeneration = 0L
    private var searchGeneration = 0L
    private var requestedPreviewStartLine = 1
    private var requestedPreviewEndLine = DEFAULT_PAGE_LINES

    internal fun attachClient(client: GoatCoreClient) {
        activeClient = client
    }

    fun load() {
        val gen = ++treeGeneration
        val dirPath = _uiState.value.currentDirectoryPath
        _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loading, actionErrorMessage = null) }
        activeScope.launch {
            when (val res = activeClient.loadFilesSnapshot(threadId, dirPath)) {
                is CoreValueResult.Failure -> {
                    if (gen != treeGeneration) return@launch
                    _uiState.update { it.copy(treeState = FilesBrowserLoadState.Failed(res.message)) }
                }
                is CoreValueResult.Success -> {
                    if (gen != treeGeneration) return@launch
                    _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    fun refresh() {
        val gen = ++treeGeneration
        val observedPreviewGen = previewGeneration
        val capturedPreviewPath = _uiState.value.selectedFilePath
        val capturedStartLine = requestedPreviewStartLine
        val capturedEndLine = requestedPreviewEndLine
        val dirPath = _uiState.value.currentDirectoryPath
        _uiState.update { it.copy(actionErrorMessage = null) }
        activeScope.launch {
            when (val res = activeClient.invalidateFilePath(threadId, dirPath)) {
                is CoreValueResult.Failure -> {
                    if (gen != treeGeneration) return@launch
                    applyTreeFailureIfLoading(res.message)
                }
                is CoreValueResult.Success -> {
                    if (gen != treeGeneration) return@launch
                    _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loaded(res.value)) }
                    // Refresh preview ONLY if the user did not paginate, switch, or close preview while refreshing.
                    if (capturedPreviewPath != null &&
                        observedPreviewGen == previewGeneration &&
                        _uiState.value.selectedFilePath == capturedPreviewPath
                    ) {
                        openFilePreview(
                            path = capturedPreviewPath,
                            startLine = capturedStartLine,
                            endLine = capturedEndLine,
                            scrollToPreview = false,
                        )
                    }
                }
            }
        }
    }

    fun navigateToDirectory(dirPath: String) {
        WorkspacePathValidator.validateRelativePath(dirPath, allowEmpty = true)?.let { error ->
            _uiState.update { it.copy(actionErrorMessage = error) }
            return
        }
        // Atomically invalidate and clear any in-flight or open preview so failed nav never strands Loading.
        val navPreviewGen = ++previewGeneration
        requestedPreviewStartLine = 1
        requestedPreviewEndLine = DEFAULT_PAGE_LINES
        _uiState.update {
            it.copy(
                selectedFilePath = null,
                previewState = FilePreviewLoadState.Idle,
                actionErrorMessage = null,
            )
        }
        if (dirPath.isEmpty()) {
            _uiState.update { it.copy(currentDirectoryPath = "") }
            load()
            return
        }
        val gen = ++treeGeneration
        activeScope.launch {
            when (val res = activeClient.setDirectoryExpanded(threadId, dirPath, expanded = true)) {
                is CoreValueResult.Failure -> {
                    if (gen != treeGeneration) return@launch
                    applyTreeFailureIfLoading(res.message)
                }
                is CoreValueResult.Success -> {
                    if (gen != treeGeneration) return@launch
                    _uiState.update { current ->
                        // Preserve any newer preview opened by the user while directory navigation was in flight.
                        val preserveNewerPreview = navPreviewGen != previewGeneration
                        current.copy(
                            currentDirectoryPath = dirPath,
                            selectedFilePath = if (preserveNewerPreview) current.selectedFilePath else null,
                            previewState = if (preserveNewerPreview) current.previewState else FilePreviewLoadState.Idle,
                            treeState = FilesBrowserLoadState.Loaded(res.value),
                        )
                    }
                }
            }
        }
    }

    fun toggleDirectory(entry: FileTreeEntryItem) {
        if (entry.kind != FileEntryKind.DIRECTORY) return
        WorkspacePathValidator.validateRelativePath(entry.path, allowEmpty = false)?.let { error ->
            _uiState.update { it.copy(actionErrorMessage = error) }
            return
        }
        val gen = ++treeGeneration
        _uiState.update { it.copy(actionErrorMessage = null) }
        activeScope.launch {
            when (val res = activeClient.setDirectoryExpanded(threadId, entry.path, expanded = !entry.expanded)) {
                is CoreValueResult.Failure -> {
                    if (gen != treeGeneration) return@launch
                    applyTreeFailureIfLoading(res.message)
                }
                is CoreValueResult.Success -> {
                    if (gen != treeGeneration) return@launch
                    _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    fun openFilePreview(
        path: String,
        startLine: Int = 1,
        endLine: Int = DEFAULT_PAGE_LINES,
        scrollToPreview: Boolean = true,
    ) {
        WorkspacePathValidator.validateRelativePath(path, allowEmpty = false)?.let { error ->
            ++previewGeneration
            _uiState.update {
                it.copy(
                    previewState = FilePreviewLoadState.Failed(error),
                    actionErrorMessage = error,
                )
            }
            return
        }
        val gen = ++previewGeneration
        val clampedStart = maxOf(1, startLine)
        val clampedEnd = minOf(maxOf(clampedStart, endLine), clampedStart + MAX_PREVIEW_WINDOW_LINES - 1)
        requestedPreviewStartLine = clampedStart
        requestedPreviewEndLine = clampedEnd
        _uiState.update {
            it.copy(
                selectedFilePath = path,
                previewState = FilePreviewLoadState.Loading,
                pendingScrollToPreview = scrollToPreview,
                actionErrorMessage = null,
            )
        }
        activeScope.launch {
            when (val res = activeClient.loadFilePreview(threadId, path, startLine = clampedStart, endLine = clampedEnd)) {
                is CoreValueResult.Failure -> {
                    if (gen != previewGeneration) return@launch
                    _uiState.update {
                        it.copy(
                            selectedFilePath = path,
                            previewState = FilePreviewLoadState.Failed(res.message),
                        )
                    }
                }
                is CoreValueResult.Success -> {
                    if (gen != previewGeneration) return@launch
                    _uiState.update {
                        it.copy(
                            selectedFilePath = path,
                            previewState = FilePreviewLoadState.Loaded(res.value),
                        )
                    }
                }
            }
        }
    }

    /** Retries the active preview using its previously requested line window rather than resetting to page 1. */
    fun retryFilePreview() {
        val path = _uiState.value.selectedFilePath ?: return
        openFilePreview(
            path = path,
            startLine = requestedPreviewStartLine,
            endLine = requestedPreviewEndLine,
            scrollToPreview = false,
        )
    }

    fun consumeScrollToPreview() {
        _uiState.update { it.copy(pendingScrollToPreview = false) }
    }

    private fun applyTreeFailureIfLoading(message: String) {
        _uiState.update { current ->
            val nextTreeState = if (current.treeState is FilesBrowserLoadState.Loading ||
                current.treeState is FilesBrowserLoadState.Idle
            ) {
                FilesBrowserLoadState.Failed(message)
            } else {
                current.treeState
            }
            current.copy(
                treeState = nextTreeState,
                actionErrorMessage = message,
            )
        }
    }

    fun loadPreviousPreviewPage() {
        val loaded = (_uiState.value.previewState as? FilePreviewLoadState.Loaded)?.result ?: return
        val slice = loaded.slice ?: return
        if (slice.startLine <= 1) return
        val prevStart = maxOf(1, slice.startLine - MAX_PREVIEW_WINDOW_LINES)
        val prevEnd = prevStart + MAX_PREVIEW_WINDOW_LINES - 1
        openFilePreview(loaded.meta.path, startLine = prevStart, endLine = prevEnd)
    }

    fun loadNextPreviewPage() {
        val loaded = (_uiState.value.previewState as? FilePreviewLoadState.Loaded)?.result ?: return
        val slice = loaded.slice ?: return
        if (!slice.hasMore) return
        val nextStart = slice.endLine + 1
        val nextEnd = nextStart + MAX_PREVIEW_WINDOW_LINES - 1
        openFilePreview(loaded.meta.path, startLine = nextStart, endLine = nextEnd)
    }

    fun closePreview() {
        ++previewGeneration
        requestedPreviewStartLine = 1
        requestedPreviewEndLine = DEFAULT_PAGE_LINES
        _uiState.update { it.copy(selectedFilePath = null, previewState = FilePreviewLoadState.Idle) }
    }

    fun dismissError() {
        _uiState.update { it.copy(actionErrorMessage = null) }
    }

    fun updateSearchQuery(query: String) {
        val trimmed = query.trim()
        val gen = ++searchGeneration
        if (trimmed.isEmpty()) {
            _uiState.update { it.copy(searchQuery = query, searchResults = emptyList(), isSearching = false) }
            return
        }
        _uiState.update {
            it.copy(
                searchQuery = query,
                searchResults = emptyList(),
                isSearching = true,
                actionErrorMessage = null,
            )
        }
        activeScope.launch {
            when (val res = activeClient.searchFiles(threadId, trimmed, limit = 40)) {
                is CoreValueResult.Failure -> {
                    if (gen != searchGeneration) return@launch
                    _uiState.update {
                        it.copy(
                            searchResults = emptyList(),
                            isSearching = false,
                            actionErrorMessage = res.message,
                        )
                    }
                }
                is CoreValueResult.Success -> {
                    if (gen != searchGeneration) return@launch
                    _uiState.update { it.copy(searchResults = res.value, isSearching = false) }
                }
            }
        }
    }

    companion object {
        const val DEFAULT_PAGE_LINES = 200
        const val MAX_PREVIEW_WINDOW_LINES = 200

        fun factory(
            threadId: String?,
            coreClient: GoatCoreClient,
        ): ViewModelProvider.Factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(FilesBrowserViewModel::class.java)) {
                    "Unsupported ViewModel class: ${modelClass.name}"
                }
                return FilesBrowserViewModel(threadId = threadId, coreClient = coreClient) as T
            }
        }
    }
}
