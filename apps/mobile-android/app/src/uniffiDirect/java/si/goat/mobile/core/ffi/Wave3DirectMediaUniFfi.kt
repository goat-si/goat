package si.goat.mobile.core.ffi

import android.os.Build
import expo.modules.goatpenrs.core.FfiMediaAsset as NativeMediaAsset
import expo.modules.goatpenrs.core.FfiMediaAssetKind as NativeMediaAssetKind
import expo.modules.goatpenrs.core.FfiMediaAssetSource as NativeMediaAssetSource
import expo.modules.goatpenrs.core.FfiMediaExportState as NativeMediaExportState
import expo.modules.goatpenrs.core.FfiMediaGalleryFilter as NativeMediaGalleryFilter
import expo.modules.goatpenrs.core.FfiMediaGenerationJob as NativeMediaGenerationJob
import expo.modules.goatpenrs.core.FfiMediaJobStatus as NativeMediaJobStatus
import expo.modules.goatpenrs.core.FfiMediaPreviewCacheEntry as NativeMediaPreviewCacheEntry
import expo.modules.goatpenrs.core.FfiMediaStudioChange as NativeMediaStudioChange
import expo.modules.goatpenrs.core.FfiRpcRequestSpec
import expo.modules.goatpenrs.core.MediaStudioStoreHandle
import expo.modules.goatpenrs.core.PenMediaCacheException
import expo.modules.goatpenrs.core.PenMediaCacheKind as NativePenMediaCacheKind
import expo.modules.goatpenrs.core.PenMediaDiskCache as NativePenMediaDiskCache
import expo.modules.goatpenrs.core.PenMediaDiskCacheConfig as NativePenMediaDiskCacheConfig
import expo.modules.goatpenrs.core.PenMediaDiskCacheEntry as NativePenMediaDiskCacheEntry
import expo.modules.goatpenrs.core.PenMediaDiskCacheStats as NativePenMediaDiskCacheStats
import si.goat.mobile.features.media.studio.FfiEnqueuedMediaJob
import si.goat.mobile.features.media.studio.FfiMediaAsset
import si.goat.mobile.features.media.studio.FfiMediaAssetKind
import si.goat.mobile.features.media.studio.FfiMediaAssetSource
import si.goat.mobile.features.media.studio.FfiMediaDeletePlan
import si.goat.mobile.features.media.studio.FfiMediaExportState
import si.goat.mobile.features.media.studio.FfiMediaGalleryFilter
import si.goat.mobile.features.media.studio.FfiMediaGenerationJob
import si.goat.mobile.features.media.studio.FfiMediaJobStatus
import si.goat.mobile.features.media.studio.FfiMediaPreviewCacheEntry
import si.goat.mobile.features.media.studio.FfiMediaPreviewCacheStats
import si.goat.mobile.features.media.studio.FfiMediaRpcRequestSpec
import si.goat.mobile.features.media.studio.FfiMediaStudioChange
import si.goat.mobile.features.media.studio.FfiMediaStudioChangeBatch
import si.goat.mobile.features.media.studio.PenMediaCacheKind
import si.goat.mobile.features.media.studio.PenMediaDiskCacheBackend
import si.goat.mobile.features.media.studio.PenMediaDiskCacheConfig
import si.goat.mobile.features.media.studio.PenMediaDiskCacheEntry
import si.goat.mobile.features.media.studio.PenMediaDiskCacheReservation
import si.goat.mobile.features.media.studio.PenMediaDiskCacheStats
import si.goat.mobile.features.media.studio.RustMediaStudioStoreBinding

/**
 * Direct compile-time UniFFI bindings (zero reflection, 100% R8-safe) for Wave-3 Media Studio
 * (`MediaStudioStoreHandle`) and Pen HTTP media disk cache (`PenMediaDiskCache`).
 */
internal object Wave3DirectMediaUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    fun createMediaStudioStore(
        environmentId: String,
        maxCacheBytes: Long,
        maxCacheEntries: Int,
    ): RustMediaStudioStoreBinding? = try {
        val handle = MediaStudioStoreHandle.withCacheLimits(
            environmentId = environmentId,
            maxCacheBytes = maxCacheBytes.coerceAtLeast(1L).toULong(),
            maxCacheEntries = maxCacheEntries.coerceAtLeast(1).toUInt(),
        )
        DirectMediaStudioStoreBinding(handle)
    } catch (_: LinkageError) {
        null
    }

    fun openPenMediaDiskCache(config: PenMediaDiskCacheConfig): PenMediaDiskCacheBackend? {
        if (Build.FINGERPRINT.equals("robolectric", ignoreCase = true)) return null
        return try {
            val nativeCfg = NativePenMediaDiskCacheConfig(
                mediaCacheDir = config.mediaCacheDir,
                maxImages = config.maxImages.coerceAtLeast(1).toUInt(),
                maxImageBytes = config.maxImageBytes.coerceAtLeast(1L).toULong(),
                maxVideos = config.maxVideos.coerceAtLeast(1).toUInt(),
                maxVideoBytes = config.maxVideoBytes.coerceAtLeast(1L).toULong(),
                ttlMs = config.ttlMs.coerceAtLeast(1L).toULong(),
            )
            DirectPenMediaDiskCacheBackend(NativePenMediaDiskCache(nativeCfg))
        } catch (_: LinkageError) {
            null
        } catch (_: PenMediaCacheException) {
            null
        }
    }
}

private class DirectMediaStudioStoreBinding(
    private val handle: MediaStudioStoreHandle,
) : RustMediaStudioStoreBinding, AutoCloseable {

    private fun FfiMediaAssetKind.toNative() = NativeMediaAssetKind.valueOf(name)
    private fun NativeMediaAssetKind.toDomain() = FfiMediaAssetKind.valueOf(name)
    private fun FfiMediaAssetSource.toNative() = NativeMediaAssetSource.valueOf(name)
    private fun NativeMediaAssetSource.toDomain() = FfiMediaAssetSource.valueOf(name)
    private fun FfiMediaJobStatus.toNative() = NativeMediaJobStatus.valueOf(name)
    private fun NativeMediaJobStatus.toDomain() = FfiMediaJobStatus.valueOf(name)

    private fun FfiMediaExportState.toNative(): NativeMediaExportState = when (this) {
        FfiMediaExportState.Idle -> NativeMediaExportState.Idle
        is FfiMediaExportState.Exporting -> NativeMediaExportState.Exporting(destination)
        is FfiMediaExportState.Exported -> NativeMediaExportState.Exported(destination)
        is FfiMediaExportState.Failed -> NativeMediaExportState.Failed(reason)
    }

    private fun NativeMediaExportState.toDomain(): FfiMediaExportState = when (this) {
        is NativeMediaExportState.Idle -> FfiMediaExportState.Idle
        is NativeMediaExportState.Exporting -> FfiMediaExportState.Exporting(destination)
        is NativeMediaExportState.Exported -> FfiMediaExportState.Exported(destination)
        is NativeMediaExportState.Failed -> FfiMediaExportState.Failed(reason)
    }

    private fun FfiRpcRequestSpec.toDomain() = FfiMediaRpcRequestSpec(
        environmentId = environmentId,
        method = method,
        paramsJson = paramsJson,
        timeoutMs = timeoutMs?.toLong(),
    )

    private fun NativeMediaAsset.toDomain() = FfiMediaAsset(
        assetId = assetId,
        environmentId = environmentId,
        kind = kind.toDomain(),
        source = source.toDomain(),
        modelId = modelId,
        aspectRatio = aspectRatio,
        mimeType = mimeType,
        width = width.toInt(),
        height = height.toInt(),
        byteSize = byteSize.toLong(),
        prompt = prompt,
        createdAtMs = createdAtMs.toLong(),
        jobId = jobId,
        exportState = exportState.toDomain(),
    )

    private fun NativeMediaGenerationJob.toDomain() = FfiMediaGenerationJob(
        jobId = jobId,
        environmentId = environmentId,
        provider = provider,
        modelId = modelId,
        kind = kind.toDomain(),
        aspectRatio = aspectRatio,
        prompt = prompt,
        status = status.toDomain(),
        progressPercent = progressPercent.toInt(),
        errorMessage = errorMessage,
        outputAssetId = outputAssetId,
        createdAtMs = createdAtMs.toLong(),
        updatedAtMs = updatedAtMs.toLong(),
    )

    override fun upsertAsset(asset: FfiMediaAsset): Result<Unit> = runCatching {
        require(asset.width >= 0 && asset.height >= 0 && asset.byteSize >= 0L && asset.createdAtMs >= 0L) {
            "Asset numeric dimensions/sizes/timestamps must be non-negative"
        }
        handle.upsertAsset(
            NativeMediaAsset(
                assetId = asset.assetId,
                environmentId = asset.environmentId,
                kind = asset.kind.toNative(),
                source = asset.source.toNative(),
                modelId = asset.modelId,
                aspectRatio = asset.aspectRatio,
                mimeType = asset.mimeType,
                width = asset.width.toUInt(),
                height = asset.height.toUInt(),
                byteSize = asset.byteSize.toULong(),
                prompt = asset.prompt,
                createdAtMs = asset.createdAtMs.toULong(),
                jobId = asset.jobId,
                exportState = asset.exportState.toNative(),
            ),
        )
    }

    override fun setFilter(filter: FfiMediaGalleryFilter): Result<Unit> = runCatching {
        handle.setFilter(
            NativeMediaGalleryFilter(
                kind = filter.kind?.toNative(),
                source = filter.source?.toNative(),
                query = filter.query,
            ),
        )
    }

    override fun filteredAssets(): Result<List<FfiMediaAsset>> =
        runCatching { handle.filteredAssets().map { it.toDomain() } }

    override fun enqueueGenerationJob(
        provider: String,
        modelId: String,
        kind: FfiMediaAssetKind,
        aspectRatio: String,
        prompt: String,
        nowMs: Long,
    ): Result<FfiEnqueuedMediaJob> = runCatching {
        val enq = handle.enqueueGenerationJob(
            provider = provider,
            modelId = modelId,
            kind = kind.toNative(),
            aspectRatio = aspectRatio,
            prompt = prompt,
            nowMs = nowMs.coerceAtLeast(0L).toULong(),
        )
        FfiEnqueuedMediaJob(enq.job.toDomain(), enq.request.toDomain())
    }

    override fun updateJobProgress(
        jobId: String,
        nextStatus: FfiMediaJobStatus,
        progressPercent: Int,
        outputAssetId: String?,
        errorMessage: String?,
        nowMs: Long,
    ): Result<FfiMediaGenerationJob> = runCatching {
        require(progressPercent in 0..100) { "Invalid progress: $progressPercent" }
        handle.updateJobProgress(
            jobId = jobId,
            nextStatus = nextStatus.toNative(),
            progressPercent = progressPercent.toUByte(),
            outputAssetId = outputAssetId,
            errorMessage = errorMessage,
            nowMs = nowMs.coerceAtLeast(0L).toULong(),
        ).toDomain()
    }

    override fun activeJobs(): Result<List<FfiMediaGenerationJob>> =
        runCatching { handle.activeJobs().map { it.toDomain() } }

    override fun putPreviewCache(entry: FfiMediaPreviewCacheEntry): Result<List<String>> = runCatching {
        require(entry.byteSize >= 0L) { "Negative preview cache byteSize: ${entry.byteSize}" }
        handle.putPreviewCache(
            NativeMediaPreviewCacheEntry(
                assetId = entry.assetId,
                localPath = entry.localPath,
                byteSize = entry.byteSize.toULong(),
                mimeType = entry.mimeType,
                lastAccessedMs = entry.lastAccessedMs.coerceAtLeast(0L).toULong(),
                pinned = entry.pinned,
            ),
        )
    }

    override fun touchPreviewCache(assetId: String, nowMs: Long): Result<Boolean> =
        runCatching { handle.touchPreviewCache(assetId, nowMs.coerceAtLeast(0L).toULong()) }

    override fun previewCacheStats(): Result<FfiMediaPreviewCacheStats> = runCatching {
        val s = handle.previewCacheStats()
        FfiMediaPreviewCacheStats(
            entryCount = s.entryCount.toLong(),
            totalBytes = s.totalBytes.toLong(),
            maxBytes = s.maxBytes.toLong(),
            maxEntries = s.maxEntries.toLong(),
        )
    }

    override fun buildExportRequest(assetId: String, destination: String): Result<FfiMediaRpcRequestSpec> =
        runCatching { handle.buildExportRequest(assetId, destination).toDomain() }

    override fun completeExport(
        assetId: String,
        exportedDestination: String?,
        errorReason: String?,
    ): Result<Unit> = runCatching {
        handle.completeExport(assetId, exportedDestination, errorReason)
    }

    override fun buildDeleteAssetPlan(assetId: String): Result<FfiMediaDeletePlan> = runCatching {
        val plan = handle.buildDeleteAssetPlan(assetId)
        FfiMediaDeletePlan(plan.assetId, plan.request.toDomain(), plan.evictedLocalPath)
    }

    override fun drainChanges(byteBudget: Long): Result<FfiMediaStudioChangeBatch> = runCatching {
        val batch = handle.drainChanges(byteBudget.coerceAtLeast(0L).toULong())
        FfiMediaStudioChangeBatch(
            fromRevision = batch.fromRevision.toLong(),
            revision = batch.revision.toLong(),
            changes = batch.changes.map { c ->
                when (c) {
                    is NativeMediaStudioChange.AssetUpserted ->
                        FfiMediaStudioChange.AssetUpserted(c.assetId, c.source.toDomain())
                    is NativeMediaStudioChange.AssetDeleted ->
                        FfiMediaStudioChange.AssetDeleted(c.assetId)
                    is NativeMediaStudioChange.JobUpdated ->
                        FfiMediaStudioChange.JobUpdated(c.jobId, c.status.toDomain(), c.progressPercent.toInt())
                    is NativeMediaStudioChange.PreviewCacheUpdated ->
                        FfiMediaStudioChange.PreviewCacheUpdated(
                            c.entryCount.toLong(), c.totalBytes.toLong(), c.evictedCount.toLong(),
                        )
                    is NativeMediaStudioChange.ExportUpdated ->
                        FfiMediaStudioChange.ExportUpdated(c.assetId, c.state.toDomain())
                    is NativeMediaStudioChange.FilterUpdated ->
                        FfiMediaStudioChange.FilterUpdated(c.matchedCount.toLong())
                }
            },
            hasMore = batch.hasMore,
        )
    }

    override fun close() {
        runCatching { handle.close() }
    }
}

private class DirectPenMediaDiskCacheBackend(
    private val handle: NativePenMediaDiskCache,
) : PenMediaDiskCacheBackend, AutoCloseable {

    private fun PenMediaCacheKind.toNative(): NativePenMediaCacheKind = when (this) {
        PenMediaCacheKind.IMAGE -> NativePenMediaCacheKind.IMAGE
        PenMediaCacheKind.VIDEO -> NativePenMediaCacheKind.VIDEO
    }

    private fun NativePenMediaCacheKind.toDomain(): PenMediaCacheKind = when (this) {
        NativePenMediaCacheKind.IMAGE -> PenMediaCacheKind.IMAGE
        NativePenMediaCacheKind.VIDEO -> PenMediaCacheKind.VIDEO
    }

    private fun NativePenMediaDiskCacheEntry.toDomain() = PenMediaDiskCacheEntry(
        cacheKey = cacheKey,
        environmentId = environmentId,
        path = path,
        kind = kind.toDomain(),
        filePath = filePath,
        contentType = contentType,
        sizeBytes = sizeBytes.toLong(),
        createdAtMs = createdAtMs,
        lastAccessedAtMs = lastAccessedAtMs,
        expiresAtMs = expiresAtMs,
    )

    private fun NativePenMediaDiskCacheStats.toDomain() = PenMediaDiskCacheStats(
        imageCount = imageCount.toInt(),
        imageBytes = imageBytes.toLong(),
        videoCount = videoCount.toInt(),
        videoBytes = videoBytes.toLong(),
        evictedEntries = evictedEntries.toInt(),
    )

    override fun config(): PenMediaDiskCacheConfig {
        val c = handle.config()
        return PenMediaDiskCacheConfig(
            mediaCacheDir = c.mediaCacheDir,
            maxImages = c.maxImages.toInt(),
            maxImageBytes = c.maxImageBytes.toLong(),
            maxVideos = c.maxVideos.toInt(),
            maxVideoBytes = c.maxVideoBytes.toLong(),
            ttlMs = c.ttlMs.toLong(),
        )
    }

    override fun cacheKey(environmentId: String, path: String, kind: PenMediaCacheKind): String =
        handle.cacheKey(environmentId, path, kind.toNative())

    override fun preparePartPath(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
    ): PenMediaDiskCacheReservation {
        val r = handle.preparePartPath(environmentId, path, kind.toNative())
        return PenMediaDiskCacheReservation(r.cacheKey, r.partPath, r.finalPath)
    }

    override fun publishPart(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
        partPath: String,
        contentType: String,
        nowMs: Long,
    ): PenMediaDiskCacheEntry = handle.publishPart(
        environmentId = environmentId,
        path = path,
        kind = kind.toNative(),
        partPath = partPath,
        contentType = contentType,
        nowMs = nowMs,
    ).toDomain()

    override fun lookup(
        environmentId: String,
        path: String,
        kind: PenMediaCacheKind,
        nowMs: Long,
    ): PenMediaDiskCacheEntry? = handle.lookup(environmentId, path, kind.toNative(), nowMs)?.toDomain()

    override fun abortPart(partPath: String): Boolean = handle.abortPart(partPath)

    override fun purgeEnvironment(environmentId: String): Int = handle.purgeEnvironment(environmentId).toInt()

    override fun prune(nowMs: Long): PenMediaDiskCacheStats = handle.prune(nowMs).toDomain()

    override fun stats(nowMs: Long): PenMediaDiskCacheStats = handle.stats(nowMs).toDomain()

    override fun clear(): Int = handle.clear().toInt()

    override fun close() {
        runCatching { handle.close() }
    }
}
