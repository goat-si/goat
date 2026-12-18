package si.goat.mobile.features.mediastudio

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.util.Locale

/**
 * StateFlow ViewModel for the GOAT 2 Native Android Media Studio surface,
 * mirroring iOS `MediaStudioViewModel` 1:1.
 */
class MediaStudioViewModel(
    val client: MediaStudioClient,
    private val nowProvider: () -> Long = { System.currentTimeMillis() },
) {
    private val _uiState = MutableStateFlow(MediaStudioUiState())
    val uiState: StateFlow<MediaStudioUiState> = _uiState.asStateFlow()

    val activeJobs: List<MediaGenerationJob>
        get() = _uiState.value.activeJobs

    val filteredAssets: List<MediaAsset>
        get() = _uiState.value.filteredAssets

    val isEmptyAfterLoad: Boolean
        get() = _uiState.value.isEmptyAfterLoad

    suspend fun load() {
        _uiState.update { it.copy(loadState = MediaStudioLoadState.Loading, lastError = null) }
        try {
            val currentFilter = _uiState.value.filter
            val snapshot = client.loadSnapshot(currentFilter)
            _uiState.update { state ->
                val openId = state.selectedAssetForPreview?.assetId
                val updatedPreview = if (openId != null) {
                    snapshot.assets.firstOrNull { it.assetId == openId }
                } else {
                    null
                }
                state.copy(
                    assets = snapshot.assets,
                    jobs = snapshot.jobs,
                    cacheStats = snapshot.cacheStats,
                    selectedAssetForPreview = updatedPreview,
                    loadState = MediaStudioLoadState.Loaded,
                )
            }
        } catch (ce: CancellationException) {
            throw ce
        } catch (error: MediaStudioDomainError) {
            handleDomainError(error, updateLoadState = true)
        } catch (error: Exception) {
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
            val nextDeleteState = if (state.deleteConfirmation is MediaDeleteConfirmationState.Deleted) {
                MediaDeleteConfirmationState.None
            } else {
                state.deleteConfirmation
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
        _uiState.update { it.copy(deleteConfirmation = MediaDeleteConfirmationState.Pending(asset)) }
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

    suspend fun confirmDeleteAsset(): MediaDeletePlan? {
        val pending = _uiState.value.deleteConfirmation.pendingAsset ?: return null
        _uiState.update {
            it.copy(
                lastError = null,
                deleteConfirmation = MediaDeleteConfirmationState.Deleting(pending.assetId),
            )
        }
        return try {
            val plan = client.deleteAsset(pending.assetId)
            val stats = client.previewCacheStats()
            val suffix = if (plan.evictedLocalPath != null) {
                " and cleared local preview cache."
            } else {
                "."
            }
            _uiState.update { state ->
                state.copy(
                    assets = state.assets.filterNot { it.assetId == pending.assetId },
                    selectedAssetForPreview = if (state.selectedAssetForPreview?.assetId == pending.assetId) {
                        null
                    } else {
                        state.selectedAssetForPreview
                    },
                    cacheStats = stats,
                    lastDeletePlan = plan,
                    deleteConfirmation = MediaDeleteConfirmationState.Deleted(plan),
                    actionBanner = MediaStudioActionBanner(
                        message = "Deleted asset ${pending.assetId}$suffix",
                        tone = MediaStudioActionBanner.Tone.NEUTRAL,
                    ),
                )
            }
            plan
        } catch (ce: CancellationException) {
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

    fun dismissBanner() {
        _uiState.update { it.copy(actionBanner = null) }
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
}
