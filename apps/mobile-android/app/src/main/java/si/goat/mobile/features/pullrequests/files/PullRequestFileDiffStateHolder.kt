package si.goat.mobile.features.pullrequests.files

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.pullrequests.data.ChangeRequestTerminology
import si.goat.mobile.features.pullrequests.data.PullRequestDiffInput
import si.goat.mobile.features.pullrequests.data.PullRequestFileViewedChange
import si.goat.mobile.features.pullrequests.data.PullRequestPermissions
import si.goat.mobile.features.pullrequests.data.PullRequestReviewDraftStore
import si.goat.mobile.features.pullrequests.data.PullRequestTarget

/**
 * State holder for `PullRequestFile` (PullRequestRouteScreen.tsx:823-1334).
 */
class PullRequestFileDiffStateHolder(
    private val target: PullRequestTarget,
    initialPath: String,
    private val commit: String?,
    private val replacingDraftId: String? = null,
    focusLine: Int? = null,
    private val coreClient: GoatCoreClient,
    private val drafts: PullRequestReviewDraftStore,
    private val preferences: PullRequestFileFilterPreferences = PullRequestFileFilterPreferences.Shared,
    private val scope: CoroutineScope,
) {
    private val scopeKey = "${target.environmentId}:${target.projectId}:${target.repository}:${target.number}:${commit.orEmpty()}"
    private val _uiState = MutableStateFlow(
        PullRequestFileDiffUiState(
            target = target,
            commit = commit,
            requestedPath = initialPath,
            focusLine = focusLine,
            hideTestFiles = preferences.hideTestFiles.value,
            wordWrap = preferences.codeWordBreak.value,
            pendingDraftComments = drafts.draft(target).comments,
        ),
    )
    val uiState: StateFlow<PullRequestFileDiffUiState> = _uiState.asStateFlow()

    private var pages: List<PullRequestDiffPage> = emptyList()
    private var withheldLoads: Map<String, WithheldFileLoad> = emptyMap()
    private var activeCursor: String? = null
    private var attemptedAutoCursors: MutableSet<String> = mutableSetOf()
    private var viewedVersions: MutableMap<String, Int> = mutableMapOf()
    private var loadGeneration = 0

    init {
        scope.launch {
            preferences.hideTestFiles.collect { hide ->
                _uiState.update { recomputeDerived(it.copy(hideTestFiles = hide)) }
            }
        }
        scope.launch {
            preferences.codeWordBreak.collect { wrap ->
                _uiState.update { it.copy(wordWrap = wrap) }
            }
        }
        scope.launch {
            drafts.state.collect {
                val comments = drafts.draft(target).comments
                _uiState.update { recomputeDerived(it.copy(pendingDraftComments = comments)) }
            }
        }
    }

    fun load() {
        val gen = ++loadGeneration
        pages = emptyList()
        withheldLoads = emptyMap()
        activeCursor = null
        attemptedAutoCursors.clear()
        _uiState.update {
            it.copy(
                isLoadingDetail = true,
                isLoadingDiff = true,
                isLoadingMore = false,
                diffError = null,
                diffUnavailableMessage = null,
            )
        }
        scope.launch {
            val env = when (val envs = coreClient.loadPullRequestEnvironments()) {
                is CoreValueResult.Success -> envs.value.firstOrNull { it.id == target.environmentId }
                is CoreValueResult.Failure -> null
            }
            if (gen != loadGeneration) return@launch
            _uiState.update { recomputeDerived(it.copy(environment = env)) }

            val detail = (coreClient.loadPullRequestDetail(target.ref) as? CoreValueResult.Success)?.value
            if (gen != loadGeneration) return@launch

            val unavailable = if (detail?.capabilities?.diff == false) {
                "Changed files aren't available on this host."
            } else {
                null
            }
            _uiState.update { current ->
                val lockedHead = current.diffHeadSha ?: detail?.headSha
                recomputeDerived(
                    current.copy(
                        detail = detail,
                        terminology = ChangeRequestTerminology.forProvider(detail?.provider),
                        diffHeadSha = lockedHead,
                        isLoadingDetail = false,
                        diffUnavailableMessage = unavailable,
                        isLoadingDiff = unavailable == null,
                    ),
                )
            }
            if (unavailable != null) return@launch

            launch { fetchActivity(gen) }
            if (commit == null && detail?.capabilities?.viewedFiles == true) {
                launch { refreshViewedFiles(gen) }
            }
            fetchDiffPage(cursor = null, generation = gen)
        }
    }

    fun refreshDetail() {
        val gen = loadGeneration
        scope.launch {
            val detail = (coreClient.loadPullRequestDetail(target.ref) as? CoreValueResult.Success)?.value
            if (gen != loadGeneration || detail == null) return@launch
            _uiState.update { current ->
                val lockedHead = current.diffHeadSha ?: detail.headSha
                recomputeDerived(
                    current.copy(
                        detail = detail,
                        terminology = ChangeRequestTerminology.forProvider(detail.provider),
                        diffHeadSha = lockedHead,
                    ),
                )
            }
        }
    }

    fun reloadChanges() {
        val latestHead = _uiState.value.detail?.headSha
        _uiState.update {
            it.copy(
                diffHeadSha = latestHead,
                selectedRowId = null,
                collapsedFileIds = emptySet(),
            )
        }
        load()
    }

    fun pullToRefresh() {
        _uiState.update { it.copy(isRefreshing = true) }
        val gen = ++loadGeneration
        pages = emptyList()
        withheldLoads = emptyMap()
        activeCursor = null
        attemptedAutoCursors.clear()
        scope.launch {
            val detail = (coreClient.loadPullRequestDetail(target.ref) as? CoreValueResult.Success)?.value
            if (gen != loadGeneration) return@launch
            if (detail != null) {
                _uiState.update { current ->
                    recomputeDerived(
                        current.copy(
                            detail = detail,
                            terminology = ChangeRequestTerminology.forProvider(detail.provider),
                            diffHeadSha = detail.headSha,
                        ),
                    )
                }
            }
            launch { fetchActivity(gen) }
            fetchDiffPage(cursor = null, generation = gen)
            if (gen == loadGeneration) {
                _uiState.update { it.copy(isRefreshing = false) }
            }
        }
    }

    fun loadMore() {
        val current = _uiState.value
        val next = current.nextCursor ?: return
        if (current.isLoadingDiff || current.isLoadingMore) return
        val gen = loadGeneration
        activeCursor = next
        _uiState.update { it.copy(isLoadingMore = true, diffError = null) }
        scope.launch { fetchDiffPage(cursor = next, generation = gen) }
    }

    fun retry() {
        val gen = loadGeneration
        val cursor = activeCursor ?: _uiState.value.nextCursor
        if (pages.isEmpty()) {
            load()
            return
        }
        _uiState.update { it.copy(isLoadingMore = true, diffError = null) }
        scope.launch { fetchDiffPage(cursor = cursor, generation = gen) }
    }

    fun selectRow(rowId: String?) {
        _uiState.update { it.copy(selectedRowId = rowId) }
    }

    fun selectedLineCommentRequest(rowId: String? = _uiState.value.selectedRowId): InlineCommentRequest? {
        val state = _uiState.value
        val headSha = state.diffHeadSha ?: return null
        if (!state.canCommentOnDiff) return null
        val row = state.rows.firstOrNull { it.id == rowId } as? PullRequestDiffRow.Line ?: return null
        val file = state.files.firstOrNull { it.id == row.fileId } ?: return null
        val position = reviewPosition(row) ?: return null
        return InlineCommentRequest(
            path = file.path,
            oldPath = file.previousPath,
            position = position,
            headSha = headSha,
            code = row.line.content,
            draftId = state.replacingDraftId,
        )
    }

    fun jumpToPath(path: String) {
        _uiState.update { current ->
            val file = current.files.firstOrNull { it.path == path }
            val nextCollapsed = if (file != null) current.collapsedFileIds - file.id else current.collapsedFileIds
            recomputeDerived(
                current.copy(
                    requestedPath = path,
                    selectedRowId = null,
                    collapsedFileIds = nextCollapsed,
                ),
            )
        }
    }

    fun setVisibleFileId(fileId: String?) {
        _uiState.update { it.copy(visibleFileId = fileId) }
    }

    fun toggleFileCollapsed(fileId: String) {
        _uiState.update { current ->
            val next = current.collapsedFileIds.toMutableSet()
            if (!next.remove(fileId)) next.add(fileId)
            current.copy(collapsedFileIds = next)
        }
    }

    fun toggleWordWrap() = preferences.toggleCodeWordBreak()

    fun toggleHideTestFiles() {
        val currentVisiblePath = _uiState.value.visibleFile?.path ?: _uiState.value.requestedPath
        _uiState.update { it.copy(requestedPath = currentVisiblePath, selectedRowId = null) }
        preferences.toggleHideTestFiles()
    }

    fun showAllFiles() = preferences.showAllFiles()

    fun toggleViewedFile(fileId: String) {
        val state = _uiState.value
        val file = state.files.firstOrNull { it.id == fileId } ?: return
        if (!state.canToggleFileViewedControl) return

        val wasViewed = state.isFileViewed(file.path)
        val nextCollapsed = if (wasViewed) {
            state.collapsedFileIds - file.id
        } else {
            state.collapsedFileIds + file.id
        }

        if (commit != null) {
            val nextViewed = state.commitViewedPaths.toMutableSet()
            if (!nextViewed.remove(file.path)) nextViewed.add(file.path)
            _uiState.update { it.copy(commitViewedPaths = nextViewed, collapsedFileIds = nextCollapsed) }
            return
        }

        val nextViewed = !wasViewed
        val version = (viewedVersions[file.path] ?: 0) + 1
        viewedVersions[file.path] = version
        _uiState.update {
            it.copy(
                collapsedFileIds = nextCollapsed,
                viewedOverlay = it.viewedOverlay + (file.path to nextViewed),
                viewedError = null,
            )
        }
        val gen = loadGeneration
        scope.launch {
            val res = coreClient.setPullRequestFilesViewed(
                target.ref,
                listOf(PullRequestFileViewedChange(path = file.path, viewed = nextViewed)),
            )
            if (gen != loadGeneration) return@launch
            when (res) {
                is CoreValueResult.Failure -> {
                    if (viewedVersions[file.path] == version) {
                        val msg = res.message.ifBlank { "Could not update viewed files." }
                        _uiState.update { current ->
                            recomputeDerived(
                                current.copy(
                                    viewedOverlay = current.viewedOverlay - file.path,
                                    viewedError = msg,
                                ),
                            )
                        }
                    }
                }
                is CoreValueResult.Success -> {
                    refreshViewedFiles(gen, clearOverlayPath = file.path, expectedVersion = version)
                }
            }
        }
    }

    fun loadWithheldFile(path: String) {
        if (_uiState.value.staleDiff || withheldLoads[path] is WithheldFileLoad.Loading) return
        val gen = loadGeneration
        withheldLoads = withheldLoads + (path to WithheldFileLoad.Loading)
        rebuildParsed()
        scope.launch {
            val res = coreClient.loadPullRequestDiff(
                PullRequestDiffInput(ref = target.ref, commit = commit, path = path),
            )
            if (gen != loadGeneration) return@launch
            withheldLoads = withheldLoads + (
                path to when (res) {
                    is CoreValueResult.Success -> WithheldFileLoad.Loaded(res.value)
                    is CoreValueResult.Failure -> WithheldFileLoad.Error
                }
                )
            rebuildParsed()
        }
    }

    private suspend fun fetchActivity(generation: Int) {
        val activity = (coreClient.loadPullRequestActivity(target.ref) as? CoreValueResult.Success)?.value ?: return
        if (generation != loadGeneration) return
        _uiState.update { recomputeDerived(it.copy(activity = activity)) }
    }

    private suspend fun fetchDiffPage(cursor: String?, generation: Int) {
        val res = coreClient.loadPullRequestDiff(
            PullRequestDiffInput(ref = target.ref, cursor = cursor, commit = commit),
        )
        if (generation != loadGeneration) return
        when (res) {
            is CoreValueResult.Success -> {
                pages = retainPullRequestDiffPage(pages, cursor, res.value)
                activeCursor = null
                val nextCursor = pages.lastOrNull()?.result?.nextCursor
                val combined = combinePullRequestDiffPages(pages, scopeKey, _uiState.value.terminology)
                val withWithheld = withWithheldFiles(
                    combined,
                    withheldLoads,
                    canLoad = !_uiState.value.staleDiff,
                    scope = scopeKey,
                )
                _uiState.update { current ->
                    recomputeDerived(
                        current.copy(
                            rawParsed = withWithheld,
                            isLoadingDiff = false,
                            isLoadingMore = false,
                            diffError = null,
                            nextCursor = nextCursor,
                        ),
                    )
                }
                val updated = _uiState.value
                if (updated.targetFile == null && nextCursor != null && attemptedAutoCursors.add(nextCursor)) {
                    loadMore()
                }
            }
            is CoreValueResult.Failure -> {
                _uiState.update { current ->
                    current.copy(
                        isLoadingDiff = false,
                        isLoadingMore = false,
                        diffError = res.message,
                    )
                }
            }
        }
    }

    private suspend fun refreshViewedFiles(
        generation: Int,
        clearOverlayPath: String? = null,
        expectedVersion: Int? = null,
    ) {
        val res = coreClient.loadPullRequestFilesViewed(target.ref)
        if (generation != loadGeneration) return
        when (res) {
            is CoreValueResult.Success -> {
                val map = res.value.files.associate { it.path to it.state }
                _uiState.update { current ->
                    val nextOverlay = if (clearOverlayPath != null && viewedVersions[clearOverlayPath] == expectedVersion) {
                        current.viewedOverlay - clearOverlayPath
                    } else {
                        current.viewedOverlay
                    }
                    recomputeDerived(
                        current.copy(
                            serverViewed = map,
                            viewedOverlay = nextOverlay,
                            viewedLoaded = true,
                        ),
                    )
                }
            }
            is CoreValueResult.Failure -> {
                _uiState.update { recomputeDerived(it.copy(viewedError = res.message)) }
            }
        }
    }

    private fun rebuildParsed() {
        val current = _uiState.value
        val combined = combinePullRequestDiffPages(pages, scopeKey, current.terminology)
        val withWithheld = withWithheldFiles(combined, withheldLoads, canLoad = !current.staleDiff, scope = scopeKey)
        val refetching = withheldLoads.values.any { it is WithheldFileLoad.Loading }
        _uiState.update { recomputeDerived(it.copy(rawParsed = withWithheld, withheldRefetching = refetching)) }
    }

    private fun recomputeDerived(state: PullRequestFileDiffUiState): PullRequestFileDiffUiState {
        val stale = commit == null &&
            state.diffHeadSha != null &&
            state.detail?.headSha != null &&
            state.diffHeadSha != state.detail.headSha

        val includePath = state.requestedPath.takeIf { it.isNotEmpty() && state.focusLine != null }
        val filtered = filterPullRequestTestFiles(state.rawParsed, state.hideTestFiles, includePath)
        val hidden = if (state.rawParsed is PullRequestParsedDiff.Files && filtered is PullRequestParsedDiff.Files) {
            state.rawParsed.fileCount - filtered.fileCount
        } else {
            0
        }

        val baseRows = buildPullRequestDiffRows(filtered)
        val filteredFiles = (filtered as? PullRequestParsedDiff.Files)?.files.orEmpty()
        val annotated = annotatePullRequestDiff(
            rows = baseRows,
            files = filteredFiles,
            threads = if (stale || commit != null) emptyList() else state.activity?.reviewThreads.orEmpty(),
            drafts = if (commit != null) emptyList() else state.pendingDraftComments,
            headSha = state.diffHeadSha,
        )

        val permissions = PullRequestPermissions.of(state.environment, state.detail)
        val advertisedViewed = commit == null && state.detail?.capabilities?.viewedFiles == true
        val viewedSupported = advertisedViewed && !isUnsupportedViewedMethod(state.viewedError)
        val viewedAllowed = state.environment?.connected == true && state.environment.canWriteSourceControl
        val resolvedReplacingDraftId = PullRequestReviewDraftStore.replacingDraftId(
            draft = drafts.draft(target),
            headSha = state.diffHeadSha,
            id = replacingDraftId,
        )

        return state.copy(
            staleDiff = stale,
            parsed = filtered,
            hiddenTestFileCount = hidden,
            rows = annotated,
            permissions = permissions,
            viewedSupported = viewedSupported,
            canToggleViewed = viewedSupported && viewedAllowed && state.viewedLoaded,
            viewedError = if (viewedSupported) state.viewedError else null,
            replacingDraftId = resolvedReplacingDraftId,
        )
    }
}
