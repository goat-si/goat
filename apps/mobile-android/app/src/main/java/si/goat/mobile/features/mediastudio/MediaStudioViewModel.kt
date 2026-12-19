package si.goat.mobile.features.mediastudio

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import java.util.Locale
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Lifecycle-aware StateFlow ViewModel for the GOAT 2 Native Android Media Studio surface.
 * Cancels superseded in-flight search/filter loads and binds delete confirmations to immutable
 * asset IDs with match verification so stale dialogs can never delete the wrong asset.
 */
class MediaStudioViewModel(
    val client: MediaStudioClient,
    private val nowProvider: () -> Long = { System.currentTimeMillis() },
    private val externalScope: CoroutineScope? = null,
) : ViewModel() {
    private val _uiState = MutableStateFlow(MediaStudioUiState())
    val uiState: StateFlow<MediaStudioUiState> = _uiState.asStateFlow()

    private val workScope: CoroutineScope
        get() = externalScope ?: viewModelScope

    private val loadRequestSeq = AtomicLong(0L)
    private var activeLoadJob: Job? = null
    private val loadJobLock = Any()

    val activeJobs: List<MediaGenerationJob>
        get() = _uiState.value.activeJobs

    val filteredAssets: List<MediaAsset>
        get() = _uiState.value.filteredAssets

    val isEmptyAfterLoad: Boolean
        get() = _uiState.value.isEmptyAfterLoad

    // ViewModelScope launchers for UI events (survive configuration changes & cancel stale loads)

    fun launchLoad(): Job = replaceActiveLoadJob { load() }

    fun launchSetSearchQuery(query: String): Job {
        _uiState.update { it.copy(filter = it.filter.copy(query = query)) }
        return replaceActiveLoadJob { load() }
    }

    fun launchSetKindFilter(kind: MediaAssetKind?): Job {
        _uiState.update { it.copy(filter = it.filter.copy(kind = kind)) }
        return replaceActiveLoadJob { load() }
    }

    fun launchSetSourceFilter(source: MediaAssetSource?): Job {
        _uiState.update { it.copy(filter = it.filter.copy(source = source)) }
        return replaceActiveLoadJob { load() }
    }

    fun launchClearFilters(): Job {
        _uiState.update { it.copy(filter = MediaGalleryFilter()) }
        return replaceActiveLoadJob { load() }
    }

    fun launchEnqueueGeneration(): Job = workScope.launch { enqueueGeneration() }

    fun launchCancelJob(jobId: String): Job = workScope.launch { cancelJob(jobId) }

    fun launchExportAsset(assetId: String, destination: String = "Photos Library"): Job =
        workScope.launch { exportAsset(assetId, destination) }

    fun launchConfirmDeleteAsset(expectedAssetId: String): Job =
        workScope.launch { confirmDeleteAsset(expectedAssetId = expectedAssetId) }

    suspend fun load() {
        val requestId = loadRequestSeq.incrementAndGet()
        val requestedFilter = _uiState.value.filter
        _uiState.update { state ->
            val nextLoad = if (state.loadState is MediaStudioLoadState.Loaded) {
                state.loadState
            } else {
                MediaStudioLoadState.Loading
            }
            state.copy(loadState = nextLoad, lastError = null)
        }
        try {
            val snapshot = client.loadSnapshot(requestedFilter)
            if (loadRequestSeq.get() != requestId) return
            _uiState.update { state ->
                val openId = state.selectedAssetForPreview?.assetId
                val updatedPreview = if (openId != null) {
                    snapshot.assets.firstOrNull { it.assetId == openId }
                } else {
                    null
                }
                val currentDelete = state.deleteConfirmation
                val nextDelete = if (
                    currentDelete is MediaDeleteConfirmationState.Pending &&
                    state.filter.isDefault &&
                    snapshot.assets.none { it.assetId == currentDelete.asset.assetId }
                ) {
                    MediaDeleteConfirmationState.None
                } else {
                    currentDelete
                }
                state.copy(
                    assets = snapshot.assets,
                    jobs = snapshot.jobs,
                    cacheStats = snapshot.cacheStats,
                    selectedAssetForPreview = updatedPreview,
                    deleteConfirmation = nextDelete,
                    loadState = MediaStudioLoadState.Loaded,
                )
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: MediaStudioDomainError) {
            if (loadRequestSeq.get() != requestId) return
            handleDomainError(error, updateLoadState = true)
        } catch (error: Exception) {
            if (loadRequestSeq.get() != requestId) return
            _uiState.update {
                it.copy(
                    loadState = MediaStudioLoadState.Failed(
                        error.message ?: "Could not load Media Studio",
                    ),
                )
            }
        }
    }

    suspend fun applyFilter(nextFilter: MediaGalleryFilter? = null) {
        if (nextFilter != null) {
            _uiState.update { it.copy(filter = nextFilter) }
        }
        load()
    }

    suspend fun setKindFilter(kind: MediaAssetKind?) {
        _uiState.update { it.copy(filter = it.filter.copy(kind = kind)) }
        load()
    }

    suspend fun setSourceFilter(source: MediaAssetSource?) {
        _uiState.update { it.copy(filter = it.filter.copy(source = source)) }
        load()
    }

    suspend fun setSearchQuery(query: String) {
        _uiState.update { it.copy(filter = it.filter.copy(query = query)) }
        load()
    }

    suspend fun clearFilters() {
        _uiState.update { it.copy(filter = MediaGalleryFilter()) }
        load()
    }

    fun openPreview(asset: MediaAsset) {
        _uiState.update { state ->
            val currentDelete = state.deleteConfirmation
            val nextDeleteState = when (currentDelete) {
                is MediaDeleteConfirmationState.Deleted -> MediaDeleteConfirmationState.None
                is MediaDeleteConfirmationState.Pending ->
                    if (currentDelete.asset.assetId == asset.assetId) {
                        currentDelete
                    } else {
                        MediaDeleteConfirmationState.None
                    }
                is MediaDeleteConfirmationState.Deleting,
                MediaDeleteConfirmationState.None,
                -> currentDelete
            }
            state.copy(
                selectedAssetForPreview = asset,
                deleteConfirmation = nextDeleteState,
            )
        }
    }

    fun closePreview() {
        _uiState.update { state ->
            val nextDeleteState = if (state.deleteConfirmation is MediaDeleteConfirmationState.Pending) {
                MediaDeleteConfirmationState.None
            } else {
                state.deleteConfirmation
            }
            state.copy(
                selectedAssetForPreview = null,
                deleteConfirmation = nextDeleteState,
            )
        }
    }

    fun openGenerateSheet() {
        _uiState.update {
            it.copy(generationErrorMessage = null, isGenerateSheetPresented = true)
        }
    }

    fun closeGenerateSheet() {
        _uiState.update {
            it.copy(isGenerateSheetPresented = false, generationErrorMessage = null)
        }
    }

    fun updateGenerationDraft(draft: MediaGenerationDraft) {
        _uiState.update { it.copy(generationDraft = draft) }
    }

    fun updateGenerationDraft(transform: (MediaGenerationDraft) -> MediaGenerationDraft) {
        _uiState.update { it.copy(generationDraft = transform(it.generationDraft)) }
    }

    suspend fun enqueueGeneration(): MediaGenerationJob? {
        if (_uiState.value.isSubmittingJob) return null
        _uiState.update {
            it.copy(generationErrorMessage = null, lastError = null, isSubmittingJob = true)
        }
        return try {
            val draft = _uiState.value.generationDraft
            val job = client.enqueueGenerationJob(
                provider = draft.provider,
                modelId = draft.modelId,
                kind = draft.kind,
                aspectRatio = draft.aspectRatio,
                prompt = draft.prompt,
                nowMs = nowProvider(),
            )
            invalidatePendingLoads()
            _uiState.update { state ->
                state.copy(
                    jobs = upsertSortedJob(state.jobs, job),
                    generationDraft = state.generationDraft.copy(prompt = ""),
                    isGenerateSheetPresented = false,
                    isSubmittingJob = false,
                    actionBanner = MediaStudioActionBanner(
                        message = "Queued ${job.kind.label.lowercase(Locale.ROOT)} generation (${job.aspectRatio}).",
                        tone = MediaStudioActionBanner.Tone.SUCCESS,
                    ),
                )
            }
            job
        } catch (ce: CancellationException) {
            _uiState.update { it.copy(isSubmittingJob = false) }
            throw ce
        } catch (error: MediaStudioDomainError) {
            _uiState.update {
                it.copy(isSubmittingJob = false, generationErrorMessage = error.message)
            }
            handleDomainError(error, updateLoadState = error is MediaStudioDomainError.Offline)
            null
        } catch (error: Exception) {
            val msg = error.message ?: "Could not enqueue media generation"
            _uiState.update {
                it.copy(
                    isSubmittingJob = false,
                    generationErrorMessage = msg,
                    actionBanner = MediaStudioActionBanner(msg, MediaStudioActionBanner.Tone.DANGER),
                )
            }
            null
        }
    }

    suspend fun updateJobProgress(
        jobId: String,
        nextStatus: MediaJobStatus,
        progressPercent: Int,
        outputAssetId: String? = null,
        errorMessage: String? = null,
    ): MediaGenerationJob? {
        _uiState.update { it.copy(lastError = null) }
        return try {
            val updated = client.updateJobProgress(
                jobId = jobId,
                nextStatus = nextStatus,
                progressPercent = progressPercent,
                outputAssetId = outputAssetId,
                errorMessage = errorMessage,
                nowMs = nowProvider(),
            )
            _uiState.update { state ->
                val banner = when (updated.status) {
                    MediaJobStatus.COMPLETED -> MediaStudioActionBanner(
                        message = "Generation job ${updated.jobId} completed.",
                        tone = MediaStudioActionBanner.Tone.SUCCESS,
                    )
                    MediaJobStatus.FAILED -> MediaStudioActionBanner(
                        message = updated.errorMessage ?: "Generation job ${updated.jobId} failed.",
                        tone = MediaStudioActionBanner.Tone.DANGER,
                    )
                    MediaJobStatus.CANCELLED -> MediaStudioActionBanner(
                        message = "Cancelled job ${updated.jobId}.",
                        tone = MediaStudioActionBanner.Tone.NEUTRAL,
                    )
                    MediaJobStatus.QUEUED, MediaJobStatus.RUNNING -> state.actionBanner
                }
                state.copy(
                    jobs = upsertSortedJob(state.jobs, updated),
                    actionBanner = banner,
                )
            }
            updated
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: MediaStudioDomainError) {
            handleDomainError(error, updateLoadState = error is MediaStudioDomainError.Offline)
            null
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    actionBanner = MediaStudioActionBanner(
                        message = error.message ?: "Failed to update job progress",
                        tone = MediaStudioActionBanner.Tone.DANGER,
                    ),
                )
            }
            null
        }
    }

    suspend fun cancelJob(jobId: String): MediaGenerationJob? {
        val currentProgress = _uiState.value.jobs.firstOrNull { it.jobId == jobId }?.progressPercent ?: 0
        return updateJobProgress(
            jobId = jobId,
            nextStatus = MediaJobStatus.CANCELLED,
            progressPercent = currentProgress,
            outputAssetId = null,
            errorMessage = null,
        )
    }

    suspend fun exportAsset(
        assetId: String,
        destination: String = "Photos Library",
    ): MediaAsset? {
        _uiState.update { it.copy(lastError = null) }
        val trimmedDestination = destination.trim()
        if (trimmedDestination.isNotEmpty()) {
            updateLocalAssetExportState(assetId, MediaExportState.Exporting(trimmedDestination))
        }
        return try {
            val updated = client.exportAsset(assetId = assetId, destination = destination)
            invalidatePendingLoads()
            _uiState.update { state ->
                val banner = when (val exportState = updated.exportState) {
                    is MediaExportState.Exported -> MediaStudioActionBanner(
                        message = "Exported to ${exportState.destination}.",
                        tone = MediaStudioActionBanner.Tone.SUCCESS,
                    )
                    is MediaExportState.Failed -> MediaStudioActionBanner(
                        message = "Export failed: ${exportState.reason}",
                        tone = MediaStudioActionBanner.Tone.DANGER,
                    )
                    is MediaExportState.Exporting -> MediaStudioActionBanner(
                        message = "Exporting to ${exportState.destination}...",
                        tone = MediaStudioActionBanner.Tone.NEUTRAL,
                    )
                    MediaExportState.Idle -> state.actionBanner
                }
                state.copy(
                    assets = state.assets.map { if (it.assetId == updated.assetId) updated else it },
                    selectedAssetForPreview = if (state.selectedAssetForPreview?.assetId == updated.assetId) {
                        updated
                    } else {
                        state.selectedAssetForPreview
                    },
                    actionBanner = banner,
                )
            }
            updated
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: MediaStudioDomainError) {
            updateLocalAssetExportState(assetId, MediaExportState.Failed(error.message))
            handleDomainError(error, updateLoadState = error is MediaStudioDomainError.Offline)
            null
        } catch (error: Exception) {
            val msg = error.message ?: "Export failed"
            updateLocalAssetExportState(assetId, MediaExportState.Failed(msg))
            _uiState.update {
                it.copy(
                    actionBanner = MediaStudioActionBanner(msg, MediaStudioActionBanner.Tone.DANGER),
                )
            }
            null
        }
    }

    fun requestDeleteConfirmation(asset: MediaAsset) {
        _uiState.update { state ->
            if (state.deleteConfirmation is MediaDeleteConfirmationState.Deleting) {
                state
            } else {
                state.copy(deleteConfirmation = MediaDeleteConfirmationState.Pending(asset))
            }
        }
    }

    fun cancelDeleteConfirmation() {
        _uiState.update { state ->
            if (state.deleteConfirmation is MediaDeleteConfirmationState.Pending) {
                state.copy(deleteConfirmation = MediaDeleteConfirmationState.None)
            } else {
                state
            }
        }
    }

    /**
     * Atomically verifies that the pending delete confirmation matches [expectedAssetId] (when supplied)
     * using an explicit compare-and-set loop before transitioning to [MediaDeleteConfirmationState.Deleting]
     * and issuing the delete RPC. Invalidates outstanding loads on commit so stale snapshots cannot restore
     * the deleted asset.
     */
    suspend fun confirmDeleteAsset(expectedAssetId: String? = null): MediaDeletePlan? {
        val targetAssetId = claimPendingDeleteAtomically(expectedAssetId) ?: return null

        return try {
            val plan = client.deleteAsset(targetAssetId)
            // Invalidate pending loads & remove deleted asset immediately so a fallible cache-stats
            // lookup can NEVER leave a deleted asset visible or allow stale loads to restore it.
            invalidatePendingLoads()
            val stats = try {
                client.previewCacheStats()
            } catch (ce: CancellationException) {
                throw ce
            } catch (_: Exception) {
                _uiState.value.cacheStats
            }
            val suffix = if (plan.evictedLocalPath != null) {
                " and cleared local preview cache."
            } else {
                "."
            }
            _uiState.update { state ->
                state.copy(
                    assets = state.assets.filterNot { it.assetId == targetAssetId },
                    selectedAssetForPreview = if (state.selectedAssetForPreview?.assetId == targetAssetId) {
                        null
                    } else {
                        state.selectedAssetForPreview
                    },
                    cacheStats = stats,
                    lastDeletePlan = plan,
                    deleteConfirmation = MediaDeleteConfirmationState.Deleted(plan),
                    actionBanner = MediaStudioActionBanner(
                        message = "Deleted asset $targetAssetId$suffix",
                        tone = MediaStudioActionBanner.Tone.NEUTRAL,
                    ),
                )
            }
            plan
        } catch (ce: CancellationException) {
            _uiState.update { it.copy(deleteConfirmation = MediaDeleteConfirmationState.None) }
            throw ce
        } catch (error: MediaStudioDomainError) {
            _uiState.update { it.copy(deleteConfirmation = MediaDeleteConfirmationState.None) }
            handleDomainError(error, updateLoadState = error is MediaStudioDomainError.Offline)
            null
        } catch (error: Exception) {
            _uiState.update {
                it.copy(
                    deleteConfirmation = MediaDeleteConfirmationState.None,
                    actionBanner = MediaStudioActionBanner(
                        message = error.message ?: "Could not delete asset",
                        tone = MediaStudioActionBanner.Tone.DANGER,
                    ),
                )
            }
            null
        }
    }

    private fun claimPendingDeleteAtomically(expectedAssetId: String?): String? {
        while (true) {
            val current = _uiState.value
            val pending = (current.deleteConfirmation as? MediaDeleteConfirmationState.Pending)?.asset
                ?: return null
            if (expectedAssetId != null && pending.assetId != expectedAssetId) {
                val cleared = current.copy(deleteConfirmation = MediaDeleteConfirmationState.None)
                if (_uiState.compareAndSet(current, cleared)) {
                    return null
                }
                continue
            }
            val claimed = current.copy(
                lastError = null,
                deleteConfirmation = MediaDeleteConfirmationState.Deleting(pending.assetId),
            )
            if (_uiState.compareAndSet(current, claimed)) {
                return pending.assetId
            }
        }
    }

    private fun invalidatePendingLoads() {
        // Only invalidate when already Loaded so a concurrent mutation never strands an initial load in Loading.
        if (_uiState.value.loadState !is MediaStudioLoadState.Loaded) return
        loadRequestSeq.incrementAndGet()
        synchronized(loadJobLock) {
            activeLoadJob?.cancel()
            activeLoadJob = null
        }
    }

    fun dismissBanner() {
        _uiState.update { it.copy(actionBanner = null) }
    }

    private fun replaceActiveLoadJob(block: suspend () -> Unit): Job {
        val nextJob = workScope.launch { block() }
        synchronized(loadJobLock) {
            activeLoadJob?.cancel()
            activeLoadJob = nextJob
        }
        return nextJob
    }

    private fun upsertSortedJob(
        current: List<MediaGenerationJob>,
        job: MediaGenerationJob,
    ): List<MediaGenerationJob> {
        val next = current.filterNot { it.jobId == job.jobId } + job
        return next.sortedWith(
            compareBy<MediaGenerationJob> { it.createdAtMs }
                .thenBy { it.jobId },
        )
    }

    private fun updateLocalAssetExportState(assetId: String, exportState: MediaExportState) {
        _uiState.update { state ->
            state.copy(
                assets = state.assets.map { asset ->
                    if (asset.assetId == assetId) asset.copy(exportState = exportState) else asset
                },
                selectedAssetForPreview = state.selectedAssetForPreview?.let { preview ->
                    if (preview.assetId == assetId) preview.copy(exportState = exportState) else preview
                },
            )
        }
    }

    private fun handleDomainError(error: MediaStudioDomainError, updateLoadState: Boolean) {
        _uiState.update { state ->
            if (error is MediaStudioDomainError.Offline) {
                state.copy(
                    lastError = error,
                    loadState = if (updateLoadState) MediaStudioLoadState.Offline(error.reason) else state.loadState,
                    actionBanner = MediaStudioActionBanner(
                        message = error.reason,
                        tone = MediaStudioActionBanner.Tone.WARNING,
                    ),
                )
            } else {
                state.copy(
                    lastError = error,
                    loadState = if (updateLoadState) MediaStudioLoadState.Failed(error.message) else state.loadState,
                    actionBanner = MediaStudioActionBanner(
                        message = error.message,
                        tone = MediaStudioActionBanner.Tone.DANGER,
                    ),
                )
            }
        }
    }

    companion object {
        fun factory(
            client: MediaStudioClient,
            nowProvider: () -> Long = { System.currentTimeMillis() },
        ): ViewModelProvider.Factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(MediaStudioViewModel::class.java)) {
                    "Unsupported ViewModel class: ${modelClass.name}"
                }
                return MediaStudioViewModel(client = client, nowProvider = nowProvider) as T
            }
        }
    }
}
