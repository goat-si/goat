package si.goat.mobile.features.bots.chat

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import si.goat.mobile.features.settings.M4CResult
import java.util.concurrent.atomic.AtomicLong

/**
 * Generation-fenced controller for Bot Home Files loading & preview (`S2-P1-8`) so
 * `GoatBotFullViewModel.kt` stays well under the 800-line native ratchet ceiling.
 */
internal class GoatBotFilesController(
    private val service: GoatBotFullService,
    private val scope: CoroutineScope,
    private val readState: () -> GoatBotFullUiState,
    private val editState: ((GoatBotFullUiState) -> GoatBotFullUiState) -> Unit,
) {
    private val filesGeneration = AtomicLong(0L)
    private val previewGeneration = AtomicLong(0L)

    fun loadBotFiles(force: Boolean = false) {
        val current = readState()
        if (!force && current.botFilesPhase == GoatBotFilesLoadPhase.LOADING) return
        if (!force && current.botFilesPhase == GoatBotFilesLoadPhase.LOADED && current.botFiles.isNotEmpty()) return
        val gen = filesGeneration.incrementAndGet()
        editState {
            it.copy(
                botFilesPhase = GoatBotFilesLoadPhase.LOADING,
                botFilesError = null,
            )
        }
        scope.launch {
            try {
                when (val res = service.loadBotFiles()) {
                    is M4CResult.Failure -> {
                        if (gen != filesGeneration.get()) return@launch
                        editState {
                            it.copy(
                                botFilesPhase = GoatBotFilesLoadPhase.FAILED,
                                botFilesError = res.error.message,
                            )
                        }
                    }
                    is M4CResult.Success -> {
                        if (gen != filesGeneration.get()) return@launch
                        editState {
                            it.copy(
                                botFilesPhase = GoatBotFilesLoadPhase.LOADED,
                                botFiles = res.value.files,
                                botFilesTruncated = res.value.truncated,
                                botFilesSupported = res.value.supported,
                                botFilesError = null,
                            )
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (err: Throwable) {
                if (gen != filesGeneration.get()) return@launch
                editState {
                    it.copy(
                        botFilesPhase = GoatBotFilesLoadPhase.FAILED,
                        botFilesError = err.message ?: "Couldn't load files.",
                    )
                }
            }
        }
    }

    fun updateSearchQuery(query: String) {
        editState {
            it.copy(
                botFilesSearchQuery = query,
                botFilesVisibleLimit = GoatBotFilesFormatting.PAGE_SIZE,
            )
        }
    }

    fun selectFilter(filter: GoatBotFilesFilter) {
        editState {
            it.copy(
                botFilesFilter = filter,
                botFilesVisibleLimit = GoatBotFilesFormatting.PAGE_SIZE,
            )
        }
    }

    fun showMore() {
        editState {
            it.copy(botFilesVisibleLimit = it.botFilesVisibleLimit + GoatBotFilesFormatting.PAGE_SIZE)
        }
    }

    fun openPreview(file: GoatBotLibraryFile) {
        val gen = previewGeneration.incrementAndGet()
        editState {
            it.copy(
                presentedFilePreview = GoatBotPresentedFilePreview(
                    file = file,
                    isLoading = true,
                ),
            )
        }
        scope.launch {
            try {
                when (val res = service.readBotFilePreview(file)) {
                    is M4CResult.Failure -> {
                        if (gen != previewGeneration.get()) return@launch
                        editState {
                            it.copy(
                                presentedFilePreview = GoatBotPresentedFilePreview(
                                    file = file,
                                    isLoading = false,
                                    errorMessage = res.error.message,
                                ),
                            )
                        }
                    }
                    is M4CResult.Success -> {
                        if (gen != previewGeneration.get()) return@launch
                        editState {
                            it.copy(
                                presentedFilePreview = GoatBotPresentedFilePreview(
                                    file = file,
                                    isLoading = false,
                                    preview = res.value,
                                ),
                            )
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (err: Throwable) {
                if (gen != previewGeneration.get()) return@launch
                editState {
                    it.copy(
                        presentedFilePreview = GoatBotPresentedFilePreview(
                            file = file,
                            isLoading = false,
                            errorMessage = err.message ?: "Couldn't load file preview.",
                        ),
                    )
                }
            }
        }
    }

    fun retryPreview() {
        readState().presentedFilePreview?.file?.let(::openPreview)
    }

    fun closePreview() {
        previewGeneration.incrementAndGet()
        editState { it.copy(presentedFilePreview = null) }
    }

    fun resetOnSheetClose() {
        previewGeneration.incrementAndGet()
        editState { it.copy(presentedFilePreview = null) }
    }
}

/**
 * Generation-fenced controller for Bot Home task search and task peek extracted from
 * [GoatBotFullViewModel] so every production Kotlin file stays strictly under 800 lines.
 */
internal class GoatBotHomeTaskController(
    private val service: GoatBotFullService,
    private val scope: CoroutineScope,
    private val readState: () -> GoatBotFullUiState,
    private val editState: ((GoatBotFullUiState) -> GoatBotFullUiState) -> Unit,
) {
    private val searchGeneration = AtomicLong(0L)
    private val peekGeneration = AtomicLong(0L)

    fun updateTaskSearchQuery(text: String) {
        val tooLong = GoatBotHomeWorkLogic.isTaskSearchTooLong(text)
        val normalized = GoatBotHomeWorkLogic.normalizedSearchQuery(text)
        val generation = searchGeneration.incrementAndGet()
        if (normalized == null) {
            editState { it.copy(taskSearch = GoatBotTaskSearchUiState(query = text, tooLong = tooLong)) }
            return
        }
        editState { it.copy(taskSearch = GoatBotTaskSearchUiState(query = text, loading = true)) }
        scope.launch {
            val result = service.searchBotTasks(normalized)
            if (generation != searchGeneration.get()) return@launch
            editState { state ->
                when (result) {
                    is M4CResult.Failure -> state.copy(taskSearch = state.taskSearch.copy(loading = false, failed = true))
                    is M4CResult.Success -> state.copy(taskSearch = state.taskSearch.copy(loading = false, failed = false, result = result.value))
                }
            }
        }
    }

    fun retryTaskSearch() = updateTaskSearchQuery(readState().taskSearch.query)

    fun openTaskPeek(taskId: String, fromSearch: GoatBotTaskSearchHit? = null) {
        val snap = readState().snapshot ?: return
        if (!GoatBotHomeWorkLogic.isWorkListEnabled(snap)) return
        val local = snap.workTasks.firstOrNull { it.taskId == taskId }
        val fallback = local?.let { GoatBotTaskPeek(it.taskId, it.activityPreview, it.threads) }
        val generation = peekGeneration.incrementAndGet()
        editState { it.copy(peekTaskId = taskId, peekSearchHit = fromSearch, peekLoading = true, peekFailed = false, peekData = fallback) }
        scope.launch {
            val loaded = service.loadTaskPeek(taskId)
            if (generation != peekGeneration.get()) return@launch
            editState { state ->
                when (loaded) {
                    is M4CResult.Success -> state.copy(peekLoading = false, peekFailed = false, peekData = loaded.value ?: state.peekData)
                    is M4CResult.Failure -> state.copy(peekLoading = false, peekFailed = true)
                }
            }
        }
    }

    fun closeTaskPeek() {
        peekGeneration.incrementAndGet()
        editState { it.copy(peekTaskId = null, peekSearchHit = null, peekLoading = false, peekFailed = false, peekData = null) }
    }

    fun resetOnSheetClose() {
        searchGeneration.incrementAndGet()
        peekGeneration.incrementAndGet()
    }
}

/**
 * Pull-to-refresh (`S2-P1-13`) and older-history pagination controller extracted from
 * [GoatBotFullViewModel].
 */
internal class GoatBotHistoryRefreshController(
    private val service: GoatBotFullService,
    private val scope: CoroutineScope,
    private val loadGeneration: AtomicLong,
    private val snapshotEpoch: AtomicLong,
    private val readState: () -> GoatBotFullUiState,
    private val editState: ((GoatBotFullUiState) -> GoatBotFullUiState) -> Unit,
    private val replaceLoadJob: (kotlinx.coroutines.Job) -> Unit,
    private val ensureLiveUpdates: () -> Unit,
) {
    fun pullRefresh() {
        if (readState().isRefreshing) return
        val generation = loadGeneration.incrementAndGet()
        editState { it.copy(isRefreshing = true, actionErrorMessage = null) }
        val job = scope.launch {
            try {
                when (val result = service.refreshSnapshot()) {
                    is M4CResult.Failure -> if (generation == loadGeneration.get()) {
                        editState { s ->
                            if (s.snapshot != null) s.copy(actionErrorMessage = result.error.message)
                            else s.copy(loadState = GoatBotLoadState.Failed(result.error.message))
                        }
                    }
                    is M4CResult.Success -> if (generation == loadGeneration.get()) {
                        snapshotEpoch.incrementAndGet()
                        editState { it.copy(loadState = GoatBotLoadState.Loaded(result.value)) }
                        ensureLiveUpdates()
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } finally {
                editState { it.copy(isRefreshing = false) }
            }
        }
        replaceLoadJob(job)
    }

    fun loadOlderHistory() {
        val state = readState()
        val snap = state.snapshot ?: return
        if (state.isLoadingOlderHistory || !snap.hasMoreHistory) return
        editState { it.copy(isLoadingOlderHistory = true) }
        val generation = loadGeneration.get()
        scope.launch {
            try {
                when (val result = service.loadOlderHistory()) {
                    is M4CResult.Failure -> if (generation == loadGeneration.get()) {
                        editState { it.copy(actionErrorMessage = result.error.message) }
                    }
                    is M4CResult.Success -> if (generation == loadGeneration.get()) {
                        snapshotEpoch.incrementAndGet()
                        editState { it.copy(loadState = GoatBotLoadState.Loaded(result.value)) }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (err: Throwable) {
                if (generation == loadGeneration.get()) {
                    editState { it.copy(actionErrorMessage = err.message ?: "Could not load earlier messages.") }
                }
            } finally {
                editState { it.copy(isLoadingOlderHistory = false) }
            }
        }
    }
}
