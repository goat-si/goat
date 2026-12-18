package si.goat.mobile.features.filesbrowser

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
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
) {
    companion object {
        const val DEFAULT_PAGE_LINES = 200
        const val MAX_PREVIEW_WINDOW_LINES = 200
    }

    private val _uiState = MutableStateFlow(FilesBrowserUiState())
    val uiState: StateFlow<FilesBrowserUiState> = _uiState.asStateFlow()

    private var treeGeneration = 0L
    private var previewGeneration = 0L
    private var searchGeneration = 0L

    fun load() {
        val gen = ++treeGeneration
        val dirPath = _uiState.value.currentDirectoryPath
        _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loading, actionErrorMessage = null) }
        scope.launch {
            when (val res = coreClient.loadFilesSnapshot(threadId, dirPath)) {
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
        val dirPath = _uiState.value.currentDirectoryPath
        _uiState.update { it.copy(actionErrorMessage = null) }
        scope.launch {
            when (val res = coreClient.invalidateFilePath(threadId, dirPath)) {
                is CoreValueResult.Failure -> {
                    if (gen != treeGeneration) return@launch
                    _uiState.update { it.copy(actionErrorMessage = res.message) }
                }
                is CoreValueResult.Success -> {
                    if (gen != treeGeneration) return@launch
                    _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loaded(res.value)) }
                    _uiState.value.selectedFilePath?.let { openFilePreview(it) }
                }
            }
        }
    }

    fun navigateToDirectory(dirPath: String) {
        WorkspacePathValidator.validateRelativePath(dirPath, allowEmpty = true)?.let { error ->
            _uiState.update { it.copy(actionErrorMessage = error) }
            return
        }
        _uiState.update { it.copy(actionErrorMessage = null) }
        if (dirPath.isEmpty()) {
            _uiState.update {
                it.copy(
                    currentDirectoryPath = "",
                    selectedFilePath = null,
                    previewState = FilePreviewLoadState.Idle,
                )
            }
            load()
            return
        }
        scope.launch {
            when (val res = coreClient.setDirectoryExpanded(threadId, dirPath, expanded = true)) {
                is CoreValueResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.message) }
                is CoreValueResult.Success -> _uiState.update {
                    it.copy(
                        currentDirectoryPath = dirPath,
                        selectedFilePath = null,
                        previewState = FilePreviewLoadState.Idle,
                        treeState = FilesBrowserLoadState.Loaded(res.value),
                    )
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
        _uiState.update { it.copy(actionErrorMessage = null) }
        scope.launch {
            when (val res = coreClient.setDirectoryExpanded(threadId, entry.path, expanded = !entry.expanded)) {
                is CoreValueResult.Failure -> _uiState.update { it.copy(actionErrorMessage = res.message) }
                is CoreValueResult.Success -> _uiState.update { it.copy(treeState = FilesBrowserLoadState.Loaded(res.value)) }
            }
        }
    }

    fun openFilePreview(path: String, startLine: Int = 1, endLine: Int = DEFAULT_PAGE_LINES) {
        WorkspacePathValidator.validateRelativePath(path, allowEmpty = false)?.let { error ->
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
        _uiState.update {
            it.copy(
                selectedFilePath = path,
                previewState = FilePreviewLoadState.Loading,
                actionErrorMessage = null,
            )
        }
        scope.launch {
            when (val res = coreClient.loadFilePreview(threadId, path, startLine = clampedStart, endLine = clampedEnd)) {
                is CoreValueResult.Failure -> {
                    if (gen != previewGeneration) return@launch
                    _uiState.update { it.copy(previewState = FilePreviewLoadState.Failed(res.message)) }
                }
                is CoreValueResult.Success -> {
                    if (gen != previewGeneration) return@launch
                    _uiState.update { it.copy(previewState = FilePreviewLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    fun closePreview() {
        _uiState.update { it.copy(selectedFilePath = null, previewState = FilePreviewLoadState.Idle) }
    }

    fun updateSearchQuery(query: String) {
        val trimmed = query.trim()
        if (trimmed.isEmpty()) {
            _uiState.update { it.copy(searchQuery = query, searchResults = emptyList(), isSearching = false) }
            return
        }
        val gen = ++searchGeneration
        _uiState.update { it.copy(searchQuery = query, isSearching = true, actionErrorMessage = null) }
        scope.launch {
            when (val res = coreClient.searchFiles(threadId, trimmed, limit = 40)) {
                is CoreValueResult.Failure -> {
                    if (gen != searchGeneration) return@launch
                    _uiState.update { it.copy(isSearching = false, actionErrorMessage = res.message) }
                }
                is CoreValueResult.Success -> {
                    if (gen != searchGeneration) return@launch
                    _uiState.update { it.copy(searchResults = res.value, isSearching = false) }
                }
            }
        }
    }
}
