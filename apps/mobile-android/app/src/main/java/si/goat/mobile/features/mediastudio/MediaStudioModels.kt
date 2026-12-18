package si.goat.mobile.features.mediastudio

import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.util.Locale

/** Maximum prompt length matching `goat2-client-core::domains::media_studio::MAX_MEDIA_PROMPT_CHARS`. */
const val MAX_MEDIA_PROMPT_CHARS: Int = 8_192

/** Default bounded local preview cache byte budget (`64 MiB`). */
const val DEFAULT_PREVIEW_CACHE_MAX_BYTES: Long = 67_108_864L

/** Default bounded local preview cache entry cap (`128`). */
const val DEFAULT_PREVIEW_CACHE_MAX_ENTRIES: Int = 128

/** Lifecycle state of a media generation job (mirrors Rust `MediaJobStatus` & iOS `MediaJobStatus`). */
enum class MediaJobStatus(val rawValue: String, val label: String) {
    QUEUED("queued", "Queued"),
    RUNNING("running", "Running"),
    COMPLETED("completed", "Completed"),
    FAILED("failed", "Failed"),
    CANCELLED("cancelled", "Cancelled"),
    ;

    val isTerminal: Boolean
        get() = this == COMPLETED || this == FAILED || this == CANCELLED

    /** Monotonic transition rule matching `goat2_client_core::domains::media_studio::validation::is_valid_job_transition`. */
    fun canTransition(to: MediaJobStatus): Boolean = when (this) {
        QUEUED -> to == RUNNING || to == FAILED || to == CANCELLED
        RUNNING -> to == RUNNING || to == COMPLETED || to == FAILED || to == CANCELLED
        COMPLETED, FAILED, CANCELLED -> false
    }
}

/** Kind of media artifact stored in the Media Studio gallery. */
enum class MediaAssetKind(val rawValue: String, val label: String) {
    IMAGE("image", "Image"),
    VIDEO("video", "Video"),
    AUDIO("audio", "Audio"),
}

/** Origin of a gallery asset. */
enum class MediaAssetSource(val rawValue: String, val label: String) {
    GENERATED("generated", "Generated"),
    UPLOADED("uploaded", "Uploaded"),
}

/** Export action progress state for an asset. */
sealed class MediaExportState {
    data object Idle : MediaExportState()
    data class Exporting(val destination: String) : MediaExportState()
    data class Exported(val destination: String) : MediaExportState()
    data class Failed(val reason: String) : MediaExportState()

    val badgeLabel: String?
        get() = when (this) {
            Idle -> null
            is Exporting -> "Exporting"
            is Exported -> "Exported"
            is Failed -> "Export failed"
        }
}

/** Typed error surface matching Rust `MediaStudioDomainError` and iOS `MediaStudioDomainError`. */
sealed class MediaStudioDomainError(override val message: String) : Exception(message) {
    data class JobNotFound(val jobId: String) :
        MediaStudioDomainError("Media job '$jobId' was not found.")

    data class AssetNotFound(val assetId: String) :
        MediaStudioDomainError("Media asset '$assetId' was not found.")

    data class InvalidTransition(
        val jobId: String,
        val from: MediaJobStatus,
        val to: MediaJobStatus,
    ) : MediaStudioDomainError(
        "Invalid transition for job '$jobId': ${from.rawValue} -> ${to.rawValue}.",
    )

    data class InvalidProgress(val percent: Int) :
        MediaStudioDomainError(
            "Invalid progress percent $percent (must be 0...100 and non-decreasing).",
        )

    data class InvalidPrompt(val reason: String) :
        MediaStudioDomainError("Invalid media prompt: $reason")

    data class InvalidAspectRatio(val aspect: String) :
        MediaStudioDomainError(
            "Invalid aspect ratio '$aspect' (expected W:H with values in 1...64).",
        )

    data class CacheBudgetExceeded(val entryBytes: Long, val maxBytes: Long) :
        MediaStudioDomainError("Preview cache budget exceeded ($entryBytes > $maxBytes bytes).")

    data class InvalidCachePath(val path: String, val reason: String) :
        MediaStudioDomainError("Invalid preview cache path '$path': $reason")

    data class InvalidExportDestination(val reason: String) :
        MediaStudioDomainError("Invalid export destination: $reason")

    data class EnvironmentMismatch(val expected: String, val actual: String) :
        MediaStudioDomainError("Asset environment '$actual' does not match '$expected'.")

    data class Offline(val reason: String) : MediaStudioDomainError(reason)
}

/** One generated or uploaded asset tracked in the Media Studio gallery. */
data class MediaAsset(
    val assetId: String,
    val environmentId: String,
    val kind: MediaAssetKind,
    val source: MediaAssetSource,
    val modelId: String?,
    val aspectRatio: String,
    val mimeType: String,
    val width: Int,
    val height: Int,
    val byteSize: Long,
    val prompt: String?,
    val createdAtMs: Long,
    val jobId: String?,
    val exportState: MediaExportState = MediaExportState.Idle,
) {
    val id: String get() = assetId

    val formattedResolution: String
        get() = if (width <= 0 || height <= 0) kind.label else "${width}×${height}"

    companion object {
        val previewCatalog: List<MediaAsset>
            get() = DEFAULT_PREVIEW_MEDIA_ASSETS
    }
}

/** Active or historical media generation job with aspect/model metadata and progress tracking. */
data class MediaGenerationJob(
    val jobId: String,
    val environmentId: String,
    val provider: String,
    val modelId: String,
    val kind: MediaAssetKind,
    val aspectRatio: String,
    val prompt: String,
    val status: MediaJobStatus,
    val progressPercent: Int,
    val errorMessage: String? = null,
    val outputAssetId: String? = null,
    val createdAtMs: Long,
    val updatedAtMs: Long,
) {
    val id: String get() = jobId

    companion object {
        val previewJobs: List<MediaGenerationJob>
            get() = DEFAULT_PREVIEW_MEDIA_JOBS
    }
}

/** Entry tracked in the bounded local preview cache manifest. */
data class MediaPreviewCacheEntry(
    val assetId: String,
    val localPath: String,
    val byteSize: Long,
    val mimeType: String,
    val lastAccessedMs: Long,
    val pinned: Boolean = false,
) {
    val id: String get() = assetId
}

/** Aggregate occupancy stats for the local preview cache manifest. */
data class MediaPreviewCacheStats(
    val entryCount: Long = 0L,
    val totalBytes: Long = 0L,
    val maxBytes: Long = DEFAULT_PREVIEW_CACHE_MAX_BYTES,
    val maxEntries: Long = DEFAULT_PREVIEW_CACHE_MAX_ENTRIES.toLong(),
)

/** Deterministic filter for browsing the Media Studio gallery. */
data class MediaGalleryFilter(
    val kind: MediaAssetKind? = null,
    val source: MediaAssetSource? = null,
    val query: String = "",
) {
    val isDefault: Boolean
        get() = kind == null && source == null && query.trim().isEmpty()

    fun matches(asset: MediaAsset): Boolean {
        if (kind != null && asset.kind != kind) return false
        if (source != null && asset.source != source) return false
        val needle = query.trim().lowercase(Locale.ROOT)
        if (needle.isEmpty()) return true
        if (asset.prompt?.lowercase(Locale.ROOT)?.contains(needle) == true) return true
        if (asset.modelId?.lowercase(Locale.ROOT)?.contains(needle) == true) return true
        return asset.assetId.lowercase(Locale.ROOT).contains(needle)
    }
}

/** Combined RPC plan and optional evicted local preview cache path for deleting an asset. */
data class MediaDeletePlan(
    val assetId: String,
    val evictedLocalPath: String? = null,
    val rpcMethod: String = "media.asset.delete",
)

/** Snapshot returned by [MediaStudioClient.loadSnapshot]. */
data class MediaStudioSnapshot(
    val assets: List<MediaAsset>,
    val jobs: List<MediaGenerationJob>,
    val cacheStats: MediaPreviewCacheStats,
)

/** Async client contract for the Media Studio domain (implemented by UniFFI bridge or Preview client). */
interface MediaStudioClient {
    suspend fun loadSnapshot(filter: MediaGalleryFilter): MediaStudioSnapshot

    suspend fun enqueueGenerationJob(
        provider: String,
        modelId: String,
        kind: MediaAssetKind,
        aspectRatio: String,
        prompt: String,
        nowMs: Long,
    ): MediaGenerationJob

    suspend fun updateJobProgress(
        jobId: String,
        nextStatus: MediaJobStatus,
        progressPercent: Int,
        outputAssetId: String?,
        errorMessage: String?,
        nowMs: Long,
    ): MediaGenerationJob

    suspend fun exportAsset(assetId: String, destination: String): MediaAsset

    suspend fun deleteAsset(assetId: String): MediaDeletePlan

    suspend fun previewCacheStats(): MediaPreviewCacheStats
}

/** Deterministic Mutex-safe in-memory client mirroring `MediaStudioStore` invariants for previews and tests. */
class PreviewMediaStudioClient(
    assets: List<MediaAsset> = MediaAsset.previewCatalog,
    jobs: List<MediaGenerationJob> = MediaGenerationJob.previewJobs,
    isOffline: Boolean = false,
) : MediaStudioClient {
    private val mutex = Mutex()
    private val environmentId: String =
        assets.firstOrNull()?.environmentId ?: jobs.firstOrNull()?.environmentId ?: "env-mac-studio"
    private val assetsById: MutableMap<String, MediaAsset> =
        assets.associateBy { it.assetId }.toMutableMap()
    private val jobsById: MutableMap<String, MediaGenerationJob> =
        jobs.associateBy { it.jobId }.toMutableMap()
    private val previewCache: MutableMap<String, MediaPreviewCacheEntry> = LinkedHashMap()
    private var previewCacheBytes: Long = 0L
    private val maxCacheBytes: Long = DEFAULT_PREVIEW_CACHE_MAX_BYTES
    private val maxCacheEntries: Int = DEFAULT_PREVIEW_CACHE_MAX_ENTRIES
    private var nextJobSeq: Long = 0L
    private var isOffline: Boolean = isOffline
    private var forcedExportFailureReason: String? = null

    init {
        var totalBytes = 0L
        for (asset in assets) {
            val thumbBytes = minOf(asset.byteSize, 262_144L)
            if (totalBytes + thumbBytes <= maxCacheBytes && previewCache.size < maxCacheEntries) {
                previewCache[asset.assetId] = MediaPreviewCacheEntry(
                    assetId = asset.assetId,
                    localPath = "previews/${asset.assetId}.thumb",
                    byteSize = thumbBytes,
                    mimeType = asset.mimeType,
                    lastAccessedMs = asset.createdAtMs,
                )
                totalBytes += thumbBytes
            }
        }
        previewCacheBytes = totalBytes
    }

    suspend fun setOffline(offline: Boolean) = mutex.withLock {
        isOffline = offline
    }

    suspend fun setForcedExportFailure(reason: String?) = mutex.withLock {
        forcedExportFailureReason = reason
    }

    override suspend fun loadSnapshot(filter: MediaGalleryFilter): MediaStudioSnapshot =
        mutex.withLock {
            requireOnline()
            val filteredAssets = assetsById.values
                .filter { filter.matches(it) }
                .sortedWith(
                    compareByDescending<MediaAsset> { it.createdAtMs }
                        .thenBy { it.assetId },
                )
            val sortedJobs = jobsById.values.sortedWith(
                compareBy<MediaGenerationJob> { it.createdAtMs }
                    .thenBy { it.jobId },
            )
            MediaStudioSnapshot(
                assets = filteredAssets,
                jobs = sortedJobs,
                cacheStats = currentCacheStats(),
            )
        }

    override suspend fun enqueueGenerationJob(
        provider: String,
        modelId: String,
        kind: MediaAssetKind,
        aspectRatio: String,
        prompt: String,
        nowMs: Long,
    ): MediaGenerationJob = mutex.withLock {
        requireOnline()
        MediaStudioValidation.validatePrompt(prompt)
        MediaStudioValidation.validateAspectRatio(aspectRatio)
        val trimmedProvider = provider.trim()
        val trimmedModel = modelId.trim()
        if (trimmedProvider.isEmpty() || trimmedModel.isEmpty()) {
            throw MediaStudioDomainError.InvalidPrompt("provider and model_id must be non-empty")
        }
        nextJobSeq += 1L
        val jobId = String.format(Locale.US, "mjob_%06d", nextJobSeq)
        val job = MediaGenerationJob(
            jobId = jobId,
            environmentId = environmentId,
            provider = trimmedProvider,
            modelId = trimmedModel,
            kind = kind,
            aspectRatio = aspectRatio,
            prompt = prompt.trim(),
            status = MediaJobStatus.QUEUED,
            progressPercent = 0,
            createdAtMs = nowMs,
            updatedAtMs = nowMs,
        )
        jobsById[jobId] = job
        job
    }

    override suspend fun updateJobProgress(
        jobId: String,
        nextStatus: MediaJobStatus,
        progressPercent: Int,
        outputAssetId: String?,
        errorMessage: String?,
        nowMs: Long,
    ): MediaGenerationJob = mutex.withLock {
        requireOnline()
        if (progressPercent !in 0..100) {
            throw MediaStudioDomainError.InvalidProgress(progressPercent)
        }
        val existing = jobsById[jobId] ?: throw MediaStudioDomainError.JobNotFound(jobId)
        if (!existing.status.canTransition(nextStatus)) {
            throw MediaStudioDomainError.InvalidTransition(jobId, existing.status, nextStatus)
        }
        if (nextStatus == MediaJobStatus.RUNNING && progressPercent < existing.progressPercent) {
            throw MediaStudioDomainError.InvalidProgress(progressPercent)
        }
        val effectiveProgress = when (nextStatus) {
            MediaJobStatus.COMPLETED -> 100
            MediaJobStatus.QUEUED -> 0
            else -> progressPercent
        }
        val updated = existing.copy(
            status = nextStatus,
            progressPercent = effectiveProgress,
            outputAssetId = outputAssetId ?: existing.outputAssetId,
            errorMessage = errorMessage ?: existing.errorMessage,
            updatedAtMs = nowMs,
        )
        jobsById[jobId] = updated
        updated
    }

    override suspend fun exportAsset(assetId: String, destination: String): MediaAsset =
        mutex.withLock {
            requireOnline()
            val trimmedDest = destination.trim()
            if (trimmedDest.isEmpty() || trimmedDest.contains('\u0000')) {
                throw MediaStudioDomainError.InvalidExportDestination(
                    "destination cannot be empty or contain NUL",
                )
            }
            val existing = assetsById[assetId] ?: throw MediaStudioDomainError.AssetNotFound(assetId)
            val failureReason = forcedExportFailureReason
            val nextState = if (failureReason != null) {
                MediaExportState.Failed(failureReason)
            } else {
                MediaExportState.Exported(trimmedDest)
            }
            val updated = existing.copy(exportState = nextState)
            assetsById[assetId] = updated
            updated
        }

    override suspend fun deleteAsset(assetId: String): MediaDeletePlan = mutex.withLock {
        requireOnline()
        assetsById.remove(assetId) ?: throw MediaStudioDomainError.AssetNotFound(assetId)
        var evictedPath: String? = null
        val removed = previewCache.remove(assetId)
        if (removed != null) {
            previewCacheBytes = (previewCacheBytes - removed.byteSize).coerceAtLeast(0L)
            if (previewCache.values.none { it.localPath == removed.localPath }) {
                evictedPath = removed.localPath
            }
        }
        MediaDeletePlan(
            assetId = assetId,
            evictedLocalPath = evictedPath,
            rpcMethod = "media.asset.delete",
        )
    }

    override suspend fun previewCacheStats(): MediaPreviewCacheStats = mutex.withLock {
        requireOnline()
        currentCacheStats()
    }

    private fun requireOnline() {
        if (isOffline) {
            throw MediaStudioDomainError.Offline(
                "Host is offline. Reconnect to browse, generate, export, or delete media.",
            )
        }
    }

    private fun currentCacheStats(): MediaPreviewCacheStats = MediaPreviewCacheStats(
        entryCount = previewCache.size.toLong(),
        totalBytes = previewCacheBytes,
        maxBytes = maxCacheBytes,
        maxEntries = maxCacheEntries.toLong(),
    )
}
