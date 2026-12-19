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
import si.goat.mobile.features.pullrequests.data.PullRequestChangeBreakdown
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestDiffInput
import si.goat.mobile.features.pullrequests.data.PullRequestEnvironment
import si.goat.mobile.features.pullrequests.data.PullRequestFileViewedChange
import si.goat.mobile.features.pullrequests.data.PullRequestFileViewedState
import si.goat.mobile.features.pullrequests.data.PullRequestTarget

private val UNSUPPORTED_VIEWED_REGEX =
    Regex("""Method "pullRequests\.(?:filesViewed|setFilesViewed)" is not supported by this host""")

internal fun isUnsupportedViewedMethod(message: String?): Boolean =
    message != null && UNSUPPORTED_VIEWED_REGEX.containsMatchIn(message)

/**
 * UI state for `PullRequestFilesSheet` and the overview's changed-files section.
 * Ports `useChangedFiles`, `usePullRequestFilesViewed`, `usePullRequestDiff`, and `usePullRequestFileFilter`
 * (PullRequestFiles.tsx:61-125, usePullRequestFilesViewed.ts:1-123, usePullRequestDiff.ts:108-250).
 */
data class PullRequestFilesUiState(
    val target: PullRequestTarget,
    val commit: String? = null,
    val environment: PullRequestEnvironment? = null,
    val detail: PullRequestDetail? = null,
    val breakdown: PullRequestChangeBreakdown? = null,
    val terminology: ChangeRequestTerminology = ChangeRequestTerminology.UNKNOWN,
    val rawParsed: PullRequestParsedDiff = PullRequestParsedDiff.Empty,
    val parsed: PullRequestParsedDiff = PullRequestParsedDiff.Empty,
    val hideTestFiles: Boolean = false,
    val hiddenTestFileCount: Int = 0,
    val isLoading: Boolean = true,
    val isLoadingMore: Boolean = false,
    val error: String? = null,
    val isUnavailableError: Boolean = false,
    val unavailableMessage: String? = null,
    val nextCursor: String? = null,
    val viewedSupported: Boolean = false,
    val canToggleViewed: Boolean = false,
    val serverViewed: Map<String, PullRequestFileViewedState> = emptyMap(),
    val viewedOverlay: Map<String, Boolean> = emptyMap(),
    val viewedLoaded: Boolean = false,
    val viewedError: String? = null,
    val viewedTruncated: Boolean = false,
    val collapsedDirectories: Set<String> = emptySet(),
) {
    fun isViewed(path: String): Boolean {
        if (!viewedSupported) return false
        return viewedOverlay[path] ?: (serverViewed[path] == PullRequestFileViewedState.VIEWED)
    }

    val sheetItems: List<PullRequestFileSheetItem>
        get() = when (val current = parsed) {
            is PullRequestParsedDiff.Files -> groupByDirectory(current.files, collapsedDirectories)
            else -> emptyList()
        }

    val loadingRowCount: Int
        get() = minOf((if (commit == null) detail?.changedFiles else null) ?: 4, 6)

    val subtitle: String
        get() = "#${target.number} · ${commit?.take(7) ?: target.repository}"

    /** describeFiles (PullRequestFiles.tsx:96-124). */
    val summaryDescription: String?
        get() {
            val files = parsed as? PullRequestParsedDiff.Files ?: return null
            val fileCountLabel = when {
                files.fileCount == 1 && hiddenTestFileCount > 0 -> "1 visible file"
                files.fileCount == 1 -> "1 changed file"
                hiddenTestFileCount > 0 -> "${files.fileCount} visible files"
                else -> "${files.fileCount} changed files"
            }
            val viewedLabel = if (viewedSupported) {
                val count = files.files.count { isViewed(it.path) }
                "$count viewed"
            } else {
                null
            }
            val hiddenTestsLabel = when {
                !hideTestFiles -> "Test files included"
                hiddenTestFileCount == 1 -> "1 test file hidden"
                else -> "$hiddenTestFileCount test files hidden"
            }
            return listOfNotNull(fileCountLabel, viewedLabel, hiddenTestsLabel).joinToString(" · ")
        }
}

class PullRequestFilesStateHolder(
    private val target: PullRequestTarget,
    private val commit: String?,
    private val coreClient: GoatCoreClient,
    private val preferences: PullRequestFileFilterPreferences = PullRequestFileFilterPreferences.Shared,
    private val scope: CoroutineScope,
    private val includeBreakdown: Boolean = false,
) {
    private val scopeKey = "${target.environmentId}:${target.projectId}:${target.repository}:${target.number}:${commit.orEmpty()}"
    private val _uiState = MutableStateFlow(
        PullRequestFilesUiState(
            target = target,
            commit = commit,
            hideTestFiles = preferences.hideTestFiles.value,
        ),
    )
    val uiState: StateFlow<PullRequestFilesUiState> = _uiState.asStateFlow()

    private var pages: List<PullRequestDiffPage> = emptyList()
    private var withheldLoads: Map<String, WithheldFileLoad> = emptyMap()
    private var activeCursor: String? = null
    private var viewedVersions: MutableMap<String, Int> = mutableMapOf()
    private var loadGeneration = 0

    init {
        scope.launch {
            preferences.hideTestFiles.collect { hide ->
                _uiState.update { current -> recomputeFiltered(current.copy(hideTestFiles = hide)) }
            }
        }
    }

    fun load() {
        val gen = ++loadGeneration
        pages = emptyList()
        withheldLoads = emptyMap()
        activeCursor = null
        _uiState.update {
            it.copy(
                isLoading = true,
                isLoadingMore = false,
                error = null,
                isUnavailableError = false,
                unavailableMessage = null,
            )
        }
        scope.launch {
            val env = when (val envs = coreClient.loadPullRequestEnvironments()) {
                is CoreValueResult.Success -> envs.value.firstOrNull { it.id == target.environmentId }
                is CoreValueResult.Failure -> null
            }
            if (gen != loadGeneration) return@launch
            _uiState.update { it.copy(environment = env) }

            val detail = when (val detailRes = coreClient.loadPullRequestDetail(target.ref)) {
                is CoreValueResult.Success -> detailRes.value
                is CoreValueResult.Failure -> null
            }
            if (gen != loadGeneration) return@launch

            val terminology = ChangeRequestTerminology.forProvider(detail?.provider)
            val unavailable = if (detail?.capabilities?.diff == false) {
                "Changed files aren't available on this host."
            } else {
                null
            }
            _uiState.update {
                recomputeViewedFlags(
                    it.copy(
                        detail = detail,
                        terminology = terminology,
                        unavailableMessage = unavailable,
                        isLoading = unavailable == null,
                    ),
                )
            }
            if (unavailable != null) return@launch

            // Fetch first diff page.
            fetchDiffPage(cursor = null, generation = gen)

            // Fetch viewed files and breakdown for PR diffs (not single commits).
            if (commit == null && detail != null) {
                if (detail.capabilities.viewedFiles) {
                    launch { refreshViewedFiles(gen) }
                }
                if (includeBreakdown) {
                    launch {
                        val breakdown = (coreClient.loadPullRequestChangeBreakdown(target.ref) as? CoreValueResult.Success)?.value
                        if (gen == loadGeneration) {
                            _uiState.update { it.copy(breakdown = breakdown) }
                        }
                    }
                }
            }
        }
    }

    fun refresh() = load()

    private var loadedGeneration: Int? = null

    /** Loads once per [generation] (the detail's refresh count), so recomposition and rotation do not reload. */
    fun loadFor(generation: Int) {
        if (loadedGeneration == generation) return
        loadedGeneration = generation
        load()
    }

    fun loadMore() {
        val current = _uiState.value
        val next = current.nextCursor ?: return
        if (current.isLoading || current.isLoadingMore) return
        val gen = loadGeneration
        activeCursor = next
        _uiState.update { it.copy(isLoadingMore = true, error = null) }
        scope.launch { fetchDiffPage(cursor = next, generation = gen) }
    }

    fun retry() {
        val gen = loadGeneration
        val cursor = activeCursor ?: _uiState.value.nextCursor
        if (pages.isEmpty()) {
            load()
            return
        }
        _uiState.update { it.copy(isLoadingMore = true, error = null) }
        scope.launch { fetchDiffPage(cursor = cursor, generation = gen) }
    }

    fun toggleHideTestFiles() = preferences.toggleHideTestFiles()

    fun showAllFiles() = preferences.showAllFiles()

    fun toggleDirectory(directory: String) {
        _uiState.update { current ->
            val next = current.collapsedDirectories.toMutableSet()
            if (!next.remove(directory)) next.add(directory)
            current.copy(collapsedDirectories = next)
        }
    }

    fun toggleViewed(path: String) {
        val state = _uiState.value
        if (!state.canToggleViewed) return
        val nextViewed = !state.isViewed(path)
        val version = (viewedVersions[path] ?: 0) + 1
        viewedVersions[path] = version

        _uiState.update {
            it.copy(
                viewedOverlay = it.viewedOverlay + (path to nextViewed),
                viewedError = null,
            )
        }
        val gen = loadGeneration
        scope.launch {
            val result = coreClient.setPullRequestFilesViewed(
                target.ref,
                listOf(PullRequestFileViewedChange(path = path, viewed = nextViewed)),
            )
            if (gen != loadGeneration) return@launch
            when (result) {
                is CoreValueResult.Failure -> {
                    if (viewedVersions[path] == version) {
                        val msg = result.message.ifBlank { "Could not update viewed files." }
                        _uiState.update { current ->
                            recomputeViewedFlags(
                                current.copy(
                                    viewedOverlay = current.viewedOverlay - path,
                                    viewedError = msg,
                                ),
                            )
                        }
                    }
                }
                is CoreValueResult.Success -> {
                    refreshViewedFiles(gen, clearOverlayPath = path, expectedVersion = version)
                }
            }
        }
    }

    fun loadWithheldFile(path: String) {
        if (withheldLoads[path] is WithheldFileLoad.Loading) return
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
                val withWithheld = withWithheldFiles(combined, withheldLoads, canLoad = true, scope = scopeKey)
                _uiState.update { current ->
                    recomputeFiltered(
                        current.copy(
                            rawParsed = withWithheld,
                            isLoading = false,
                            isLoadingMore = false,
                            error = null,
                            isUnavailableError = false,
                            nextCursor = nextCursor,
                        ),
                    )
                }
            }
            is CoreValueResult.Failure -> {
                _uiState.update { current ->
                    current.copy(
                        isLoading = false,
                        isLoadingMore = false,
                        error = res.message,
                        isUnavailableError = res.isUnavailable,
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
                    recomputeViewedFlags(
                        current.copy(
                            serverViewed = map,
                            viewedOverlay = nextOverlay,
                            viewedLoaded = true,
                            viewedTruncated = res.value.truncated,
                        ),
                    )
                }
            }
            is CoreValueResult.Failure -> {
                _uiState.update { current ->
                    recomputeViewedFlags(current.copy(viewedError = res.message))
                }
            }
        }
    }

    private fun rebuildParsed() {
        val current = _uiState.value
        val combined = combinePullRequestDiffPages(pages, scopeKey, current.terminology)
        val withWithheld = withWithheldFiles(combined, withheldLoads, canLoad = true, scope = scopeKey)
        _uiState.update { recomputeFiltered(it.copy(rawParsed = withWithheld)) }
    }

    private fun recomputeFiltered(state: PullRequestFilesUiState): PullRequestFilesUiState {
        val filtered = filterPullRequestTestFiles(state.rawParsed, state.hideTestFiles)
        val hidden = if (state.rawParsed is PullRequestParsedDiff.Files && filtered is PullRequestParsedDiff.Files) {
            state.rawParsed.fileCount - filtered.fileCount
        } else {
            0
        }
        return state.copy(parsed = filtered, hiddenTestFileCount = hidden)
    }

    private fun recomputeViewedFlags(state: PullRequestFilesUiState): PullRequestFilesUiState {
        val advertised = commit == null && state.detail?.capabilities?.viewedFiles == true
        val supported = advertised && !isUnsupportedViewedMethod(state.viewedError)
        val allowed = state.environment?.connected == true && state.environment.canWriteSourceControl
        return state.copy(
            viewedSupported = supported,
            canToggleViewed = supported && allowed && state.viewedLoaded,
            viewedError = if (supported) state.viewedError else null,
        )
    }
}
