package si.goat.mobile.features.media.studio

import java.util.Locale
import java.util.TreeMap
import si.goat.mobile.core.ffi.Wave3DirectMediaUniFfi
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaLibraryItem

/** Exact UniFFI mirrors for `crates/goat2-client-ffi/src/domains_parity_ffi/{media_studio,media_studio_types}.rs`. */
const val MAX_MEDIA_PROMPT_CHARS: Int = 8_192
const val DEFAULT_PREVIEW_CACHE_MAX_BYTES: Long = 64L * 1024L * 1024L
const val DEFAULT_PREVIEW_CACHE_MAX_ENTRIES: Int = 128
private const val DEFAULT_DRAIN_BATCH_BYTES: Long = 64L * 1024L
private const val MAX_PENDING_CHANGES: Int = 2_048

enum class FfiMediaJobStatus {
    QUEUED, RUNNING, COMPLETED, FAILED, CANCELLED;
    fun isTerminal(): Boolean = this == COMPLETED || this == FAILED || this == CANCELLED
}

enum class FfiMediaAssetKind { IMAGE, VIDEO, AUDIO }
enum class FfiMediaAssetSource { GENERATED, UPLOADED }

sealed interface FfiMediaExportState {
    data object Idle : FfiMediaExportState
    data class Exporting(val destination: String) : FfiMediaExportState
    data class Exported(val destination: String) : FfiMediaExportState
    data class Failed(val reason: String) : FfiMediaExportState
}

data class FfiMediaAsset(
    val assetId: String,
    val environmentId: String,
    val kind: FfiMediaAssetKind,
    val source: FfiMediaAssetSource,
    val modelId: String?,
    val aspectRatio: String,
    val mimeType: String,
    val width: Int,
    val height: Int,
    val byteSize: Long,
    val prompt: String?,
    val createdAtMs: Long,
    val jobId: String?,
    val exportState: FfiMediaExportState = FfiMediaExportState.Idle,
)

data class FfiMediaGenerationJob(
    val jobId: String,
    val environmentId: String,
    val provider: String,
    val modelId: String,
    val kind: FfiMediaAssetKind,
    val aspectRatio: String,
    val prompt: String,
    val status: FfiMediaJobStatus,
    val progressPercent: Int,
    val errorMessage: String?,
    val outputAssetId: String?,
    val createdAtMs: Long,
    val updatedAtMs: Long,
)

data class FfiMediaRpcRequestSpec(
    val environmentId: String,
    val method: String,
    val paramsJson: String,
    val timeoutMs: Long? = null,
)

data class FfiEnqueuedMediaJob(val job: FfiMediaGenerationJob, val request: FfiMediaRpcRequestSpec)

data class FfiMediaPreviewCacheEntry(
    val assetId: String,
    val localPath: String,
    val byteSize: Long,
    val mimeType: String,
    val lastAccessedMs: Long,
    val pinned: Boolean,
)

data class FfiMediaPreviewCacheStats(
    val entryCount: Long,
    val totalBytes: Long,
    val maxBytes: Long,
    val maxEntries: Long,
)

data class FfiMediaGalleryFilter(
    val kind: FfiMediaAssetKind? = null,
    val source: FfiMediaAssetSource? = null,
    val query: String = "",
)

data class FfiMediaDeletePlan(
    val assetId: String,
    val request: FfiMediaRpcRequestSpec,
    val evictedLocalPath: String?,
)

sealed interface FfiMediaStudioChange {
    data class AssetUpserted(val assetId: String, val source: FfiMediaAssetSource) : FfiMediaStudioChange
    data class AssetDeleted(val assetId: String) : FfiMediaStudioChange
    data class JobUpdated(val jobId: String, val status: FfiMediaJobStatus, val progressPercent: Int) : FfiMediaStudioChange
    data class PreviewCacheUpdated(val entryCount: Long, val totalBytes: Long, val evictedCount: Long) : FfiMediaStudioChange
    data class ExportUpdated(val assetId: String, val state: FfiMediaExportState) : FfiMediaStudioChange
    data class FilterUpdated(val matchedCount: Long) : FfiMediaStudioChange
}

data class FfiMediaStudioChangeBatch(
    val fromRevision: Long,
    val revision: Long,
    val changes: List<FfiMediaStudioChange>,
    val hasMore: Boolean,
)

/** Zero-reflection, R8-safe contract matching `expo.modules.goatpenrs.core.MediaStudioStoreHandle`. */
interface RustMediaStudioStoreBinding {
    fun upsertAsset(asset: FfiMediaAsset): Result<Unit>
    fun setFilter(filter: FfiMediaGalleryFilter): Result<Unit>
    fun filteredAssets(): Result<List<FfiMediaAsset>>
    fun enqueueGenerationJob(
        provider: String,
        modelId: String,
        kind: FfiMediaAssetKind,
        aspectRatio: String,
        prompt: String,
        nowMs: Long,
    ): Result<FfiEnqueuedMediaJob>
    fun updateJobProgress(
        jobId: String,
        nextStatus: FfiMediaJobStatus,
        progressPercent: Int,
        outputAssetId: String?,
        errorMessage: String?,
        nowMs: Long,
    ): Result<FfiMediaGenerationJob>
    fun activeJobs(): Result<List<FfiMediaGenerationJob>>
    fun putPreviewCache(entry: FfiMediaPreviewCacheEntry): Result<List<String>>
    fun touchPreviewCache(assetId: String, nowMs: Long): Result<Boolean>
    fun previewCacheStats(): Result<FfiMediaPreviewCacheStats>
    fun buildExportRequest(assetId: String, destination: String): Result<FfiMediaRpcRequestSpec>
    fun completeExport(assetId: String, exportedDestination: String?, errorReason: String?): Result<Unit>
    fun buildDeleteAssetPlan(assetId: String): Result<FfiMediaDeletePlan>
    fun drainChanges(byteBudget: Long): Result<FfiMediaStudioChangeBatch>
}

/**
 * R8-safe Media Studio adapter backed directly by Rust `MediaStudioStoreHandle` via compile-time
 * `Wave3DirectMediaUniFfi` (zero reflection; falls back to `LocalMediaStudioStoreBinding` only on
 * headless CI/JVM hosts without native `.so`).
 */
class RustMediaStudioStoreAdapter private constructor(
    val environmentId: String,
    private val binding: RustMediaStudioStoreBinding,
) : RustMediaStudioStoreBinding by binding, AutoCloseable {

    override fun close() {
        runCatching { (binding as? AutoCloseable)?.close() }
    }

    fun upsertLibraryItem(item: MediaLibraryItem): Result<Unit> = upsertAsset(
        FfiMediaAsset(
            assetId = item.id,
            environmentId = environmentId,
            kind = if (item.kind == MediaKind.VIDEO) FfiMediaAssetKind.VIDEO else FfiMediaAssetKind.IMAGE,
            source = FfiMediaAssetSource.GENERATED,
            modelId = item.model.takeIf { it.isNotBlank() },
            aspectRatio = normalizeAspectRatioForRust(item.aspectRatio),
            mimeType = item.mimeType.ifBlank { if (item.kind == MediaKind.VIDEO) "video/mp4" else "image/png" },
            width = (item.width ?: 0).coerceAtLeast(0),
            height = (item.height ?: 0).coerceAtLeast(0),
            byteSize = 0L,
            prompt = item.prompt.takeIf { it.isNotBlank() },
            createdAtMs = item.createdAtMs.coerceAtLeast(0L),
            jobId = null,
            exportState = FfiMediaExportState.Idle,
        ),
    )

    companion object {
        @Volatile
        var factory: (String, Long, Int) -> RustMediaStudioStoreBinding = { envId, maxBytes, maxEntries ->
            Wave3DirectMediaUniFfi.createMediaStudioStore(envId, maxBytes, maxEntries)
                ?: LocalMediaStudioStoreBinding(envId, maxBytes, maxEntries)
        }

        fun create(
            environmentId: String,
            maxCacheBytes: Long = DEFAULT_PREVIEW_CACHE_MAX_BYTES,
            maxCacheEntries: Int = DEFAULT_PREVIEW_CACHE_MAX_ENTRIES,
        ): RustMediaStudioStoreAdapter = RustMediaStudioStoreAdapter(
            environmentId = environmentId,
            binding = factory(environmentId, maxCacheBytes, maxCacheEntries),
        )

        internal fun normalizeAspectRatioForRust(raw: String?): String {
            val trimmed = raw?.trim().orEmpty()
            return if (isValidRustAspectRatio(trimmed)) trimmed else "1:1"
        }
    }
}

private fun isValidRustAspectRatio(aspect: String): Boolean {
    val idx = aspect.indexOf(':')
    if (idx <= 0 || idx != aspect.lastIndexOf(':')) return false
    val w = aspect.substring(0, idx).toIntOrNull() ?: return false
    val h = aspect.substring(idx + 1).toIntOrNull() ?: return false
    return w in 1..64 && h in 1..64
}

private fun validateRustPrompt(prompt: String) {
    val trimmed = prompt.trim()
    require(trimmed.isNotEmpty()) { "prompt cannot be empty" }
    require(trimmed.codePointCount(0, trimmed.length) <= MAX_MEDIA_PROMPT_CHARS) {
        "prompt exceeds $MAX_MEDIA_PROMPT_CHARS chars"
    }
}

private fun validateRustCachePath(path: String) {
    require(path.isNotEmpty() && path.trim() == path && !path.contains('\u0000')) {
        "cache path cannot be empty, have outer whitespace, or contain NUL"
    }
    val hasDrive = path.length >= 2 && path[0].code in 0x41..0x7A && path[0].isLetter() && path[1] == ':'
    require(!path.startsWith('/') && !path.contains('\\') && !hasDrive) {
        "cache path must be a relative POSIX path inside the preview cache root"
    }
    require(path.split('/').none { it.isEmpty() || it == "." || it == ".." }) {
        "cache path cannot contain empty, '.', or '..' segments"
    }
}

private fun isValidJobTransition(from: FfiMediaJobStatus, to: FfiMediaJobStatus): Boolean = when (from) {
    FfiMediaJobStatus.QUEUED -> to == FfiMediaJobStatus.RUNNING || to == FfiMediaJobStatus.FAILED || to == FfiMediaJobStatus.CANCELLED
    FfiMediaJobStatus.RUNNING -> to == FfiMediaJobStatus.RUNNING || to == FfiMediaJobStatus.COMPLETED ||
        to == FfiMediaJobStatus.FAILED || to == FfiMediaJobStatus.CANCELLED
    FfiMediaJobStatus.COMPLETED, FfiMediaJobStatus.FAILED, FfiMediaJobStatus.CANCELLED -> false
}

/** Exact deterministic in-process mirror of `crates/goat2-client-core/src/domains/media_studio/store.rs`. */
private class LocalMediaStudioStoreBinding(
    private val environmentId: String,
    maxCacheBytes: Long,
    maxCacheEntries: Int,
) : RustMediaStudioStoreBinding {
    private val lock = Any()
    private val maxBytes = maxCacheBytes.coerceAtLeast(1L)
    private val maxEntries = maxCacheEntries.coerceAtLeast(1)
    private val assets = TreeMap<String, FfiMediaAsset>()
    private val jobs = TreeMap<String, FfiMediaGenerationJob>()
    private val previewCache = TreeMap<String, FfiMediaPreviewCacheEntry>()
    private var previewBytes = 0L
    private var filter = FfiMediaGalleryFilter()
    private var nextJobSeq = 0L
    private val changes = ArrayDeque<Pair<Long, FfiMediaStudioChange>>()
    private var revision = 0L
    private var deliveredRevision = 0L

    override fun upsertAsset(asset: FfiMediaAsset): Result<Unit> = synchronized(lock) {
        runCatching {
            require(asset.environmentId == environmentId) {
                "Environment mismatch: expected $environmentId, got ${asset.environmentId}"
            }
            require(isValidRustAspectRatio(asset.aspectRatio)) { "Invalid aspect ratio: ${asset.aspectRatio}" }
            assets[asset.assetId] = asset
            pushChange(FfiMediaStudioChange.AssetUpserted(asset.assetId, asset.source))
        }
    }

    override fun setFilter(filter: FfiMediaGalleryFilter): Result<Unit> = synchronized(lock) {
        this.filter = filter
        pushChange(FfiMediaStudioChange.FilterUpdated(filteredLocked().size.toLong()))
        Result.success(Unit)
    }

    override fun filteredAssets(): Result<List<FfiMediaAsset>> = synchronized(lock) { Result.success(filteredLocked()) }

    private fun filteredLocked(): List<FfiMediaAsset> {
        val q = filter.query.trim().lowercase(Locale.US)
        return assets.values.filter { a ->
            (filter.kind == null || a.kind == filter.kind) &&
                (filter.source == null || a.source == filter.source) &&
                (q.isEmpty() ||
                    a.prompt?.lowercase(Locale.US)?.contains(q) == true ||
                    a.modelId?.lowercase(Locale.US)?.contains(q) == true ||
                    a.assetId.lowercase(Locale.US).contains(q))
        }.sortedWith(compareByDescending<FfiMediaAsset> { it.createdAtMs }.thenBy { it.assetId })
    }

    override fun enqueueGenerationJob(
        provider: String,
        modelId: String,
        kind: FfiMediaAssetKind,
        aspectRatio: String,
        prompt: String,
        nowMs: Long,
    ): Result<FfiEnqueuedMediaJob> = synchronized(lock) {
        runCatching {
            validateRustPrompt(prompt)
            require(isValidRustAspectRatio(aspectRatio)) { "Invalid aspect ratio: $aspectRatio" }
            val cleanProvider = provider.trim()
            val cleanModel = modelId.trim()
            require(cleanProvider.isNotEmpty() && cleanModel.isNotEmpty()) { "provider and model_id must be non-empty" }
            nextJobSeq += 1L
            val jobId = String.format(Locale.US, "mjob_%06d", nextJobSeq)
            val cleanPrompt = prompt.trim()
            val job = FfiMediaGenerationJob(
                jobId = jobId, environmentId = environmentId, provider = cleanProvider, modelId = cleanModel,
                kind = kind, aspectRatio = aspectRatio, prompt = cleanPrompt, status = FfiMediaJobStatus.QUEUED,
                progressPercent = 0, errorMessage = null, outputAssetId = null, createdAtMs = nowMs, updatedAtMs = nowMs,
            )
            val request = rpc(
                "media.generate",
                """{"aspectRatio":${jsonQuote(aspectRatio)},"jobId":${jsonQuote(jobId)},"kind":${jsonQuote(kind.name.lowercase(Locale.US))},"model":${jsonQuote(cleanModel)},"prompt":${jsonQuote(cleanPrompt)},"provider":${jsonQuote(cleanProvider)}}""",
            )
            jobs[jobId] = job
            pushChange(FfiMediaStudioChange.JobUpdated(jobId, FfiMediaJobStatus.QUEUED, 0))
            FfiEnqueuedMediaJob(job, request)
        }
    }

    override fun updateJobProgress(
        jobId: String,
        nextStatus: FfiMediaJobStatus,
        progressPercent: Int,
        outputAssetId: String?,
        errorMessage: String?,
        nowMs: Long,
    ): Result<FfiMediaGenerationJob> = synchronized(lock) {
        runCatching {
            require(progressPercent in 0..100) { "Invalid progress: $progressPercent" }
            val cur = jobs[jobId] ?: throw NoSuchElementException("Job not found: $jobId")
            require(isValidJobTransition(cur.status, nextStatus)) { "Invalid transition ${cur.status} -> $nextStatus" }
            require(nextStatus != FfiMediaJobStatus.RUNNING || progressPercent >= cur.progressPercent) {
                "Progress regression: $progressPercent < ${cur.progressPercent}"
            }
            val nextPct = when (nextStatus) {
                FfiMediaJobStatus.COMPLETED -> 100
                FfiMediaJobStatus.QUEUED -> 0
                else -> progressPercent
            }
            val updated = cur.copy(
                status = nextStatus,
                progressPercent = nextPct,
                outputAssetId = outputAssetId ?: cur.outputAssetId,
                errorMessage = errorMessage ?: cur.errorMessage,
                updatedAtMs = nowMs,
            )
            jobs[jobId] = updated
            pushChange(FfiMediaStudioChange.JobUpdated(jobId, updated.status, updated.progressPercent))
            updated
        }
    }

    override fun activeJobs(): Result<List<FfiMediaGenerationJob>> = synchronized(lock) {
        Result.success(
            jobs.values.filter { !it.status.isTerminal() }
                .sortedWith(compareBy<FfiMediaGenerationJob> { it.createdAtMs }.thenBy { it.jobId }),
        )
    }

    override fun putPreviewCache(entry: FfiMediaPreviewCacheEntry): Result<List<String>> = synchronized(lock) {
        runCatching {
            validateRustCachePath(entry.localPath)
            require(entry.byteSize in 0L..maxBytes) { "Entry exceeds cache budget: ${entry.byteSize} > $maxBytes" }
            val replaced = previewCache[entry.assetId]
            var plannedBytes = (previewBytes - (replaced?.byteSize ?: 0L)).coerceAtLeast(0L)
            var plannedCount = previewCache.size - if (replaced != null) 1 else 0
            val candidates = previewCache.entries
                .filter { (id, item) -> id != entry.assetId && !item.pinned }
                .sortedWith(compareBy<Map.Entry<String, FfiMediaPreviewCacheEntry>> { it.value.lastAccessedMs }.thenBy { it.key })
            val toEvict = ArrayList<String>()
            for ((candId, cand) in candidates) {
                if (plannedBytes + entry.byteSize <= maxBytes && plannedCount < maxEntries) break
                plannedBytes = (plannedBytes - cand.byteSize).coerceAtLeast(0L)
                plannedCount -= 1
                toEvict += candId
            }
            require(plannedBytes + entry.byteSize <= maxBytes && plannedCount < maxEntries) {
                "Cache budget exceeded by pinned entries"
            }
            val candidatePaths = ArrayList<String>(toEvict.size + 1)
            for (evictId in toEvict) {
                previewCache.remove(evictId)?.let { removed ->
                    previewBytes = (previewBytes - removed.byteSize).coerceAtLeast(0L)
                    candidatePaths += removed.localPath
                }
            }
            previewCache.put(entry.assetId, entry)?.let { old ->
                previewBytes = (previewBytes - old.byteSize).coerceAtLeast(0L)
                if (old.localPath != entry.localPath) candidatePaths += old.localPath
            }
            previewBytes += entry.byteSize
            val evictedPaths = ArrayList<String>()
            for (path in candidatePaths) {
                if (previewCache.values.none { it.localPath == path } && path !in evictedPaths) evictedPaths += path
            }
            pushChange(FfiMediaStudioChange.PreviewCacheUpdated(previewCache.size.toLong(), previewBytes, evictedPaths.size.toLong()))
            evictedPaths
        }
    }

    override fun touchPreviewCache(assetId: String, nowMs: Long): Result<Boolean> = synchronized(lock) {
        val cur = previewCache[assetId] ?: return@synchronized Result.success(false)
        previewCache[assetId] = cur.copy(lastAccessedMs = nowMs)
        Result.success(true)
    }

    override fun previewCacheStats(): Result<FfiMediaPreviewCacheStats> = synchronized(lock) {
        Result.success(FfiMediaPreviewCacheStats(previewCache.size.toLong(), previewBytes, maxBytes, maxEntries.toLong()))
    }

    override fun buildExportRequest(assetId: String, destination: String): Result<FfiMediaRpcRequestSpec> = synchronized(lock) {
        runCatching {
            val dest = destination.trim()
            require(dest.isNotEmpty() && !dest.contains('\u0000')) { "destination cannot be empty or contain NUL" }
            val cur = assets[assetId] ?: throw NoSuchElementException("Asset not found: $assetId")
            val nextState = FfiMediaExportState.Exporting(dest)
            assets[assetId] = cur.copy(exportState = nextState)
            pushChange(FfiMediaStudioChange.ExportUpdated(assetId, nextState))
            rpc("media.asset.export", """{"assetId":${jsonQuote(assetId)},"destination":${jsonQuote(dest)}}""")
        }
    }

    override fun completeExport(assetId: String, exportedDestination: String?, errorReason: String?): Result<Unit> = synchronized(lock) {
        runCatching {
            val cur = assets[assetId] ?: throw NoSuchElementException("Asset not found: $assetId")
            val nextState = when {
                exportedDestination != null && errorReason == null -> FfiMediaExportState.Exported(exportedDestination)
                errorReason != null -> FfiMediaExportState.Failed(errorReason)
                else -> FfiMediaExportState.Failed("export failed")
            }
            assets[assetId] = cur.copy(exportState = nextState)
            pushChange(FfiMediaStudioChange.ExportUpdated(assetId, nextState))
        }
    }

    override fun buildDeleteAssetPlan(assetId: String): Result<FfiMediaDeletePlan> = synchronized(lock) {
        runCatching {
            if (assets.remove(assetId) == null) throw NoSuchElementException("Asset not found: $assetId")
            val evictedPath = previewCache.remove(assetId)?.let { removed ->
                previewBytes = (previewBytes - removed.byteSize).coerceAtLeast(0L)
                removed.localPath.takeIf { path -> previewCache.values.none { it.localPath == path } }
            }
            val request = rpc("media.asset.delete", """{"assetId":${jsonQuote(assetId)}}""")
            pushChange(FfiMediaStudioChange.AssetDeleted(assetId))
            if (evictedPath != null) {
                pushChange(FfiMediaStudioChange.PreviewCacheUpdated(previewCache.size.toLong(), previewBytes, 1L))
            }
            FfiMediaDeletePlan(assetId, request, evictedPath)
        }
    }

    override fun drainChanges(byteBudget: Long): Result<FfiMediaStudioChangeBatch> = synchronized(lock) {
        val budget = if (byteBudget <= 0L) DEFAULT_DRAIN_BATCH_BYTES else byteBudget
        val from = deliveredRevision
        val drained = ArrayList<FfiMediaStudioChange>()
        var used = 0L
        while (changes.isNotEmpty()) {
            val (rev, change) = changes.first()
            val cost = 96L
            if (drained.isNotEmpty() && used + cost > budget) break
            changes.removeFirst()
            used += cost
            deliveredRevision = rev
            drained += change
        }
        Result.success(FfiMediaStudioChangeBatch(from, deliveredRevision, drained, changes.isNotEmpty()))
    }

    private fun rpc(method: String, paramsJson: String) = FfiMediaRpcRequestSpec(environmentId, method, paramsJson)

    private fun jsonQuote(value: String): String = buildString(value.length + 2) {
        append('"')
        for (ch in value) {
            when (ch) {
                '"' -> append("\\\"")
                '\\' -> append("\\\\")
                '\b' -> append("\\b")
                '\u000C' -> append("\\f")
                '\n' -> append("\\n")
                '\r' -> append("\\r")
                '\t' -> append("\\t")
                else -> if (ch.code < 0x20) append(String.format(Locale.US, "\\u%04x", ch.code)) else append(ch)
            }
        }
        append('"')
    }

    private fun pushChange(change: FfiMediaStudioChange) {
        revision += 1L
        if (changes.size >= MAX_PENDING_CHANGES) changes.removeFirst()
        changes.addLast(revision to change)
    }
}
