package si.goat.mobile.core.media

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.RectF
import android.graphics.Shader
import java.io.ByteArrayOutputStream
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.hostCallNotAttached

/**
 * Host calls behind lane A8's Media screens (`apps/mobile/src/features/media-gen/api.ts`).
 * Every call defaults to [hostCallNotAttached]; the live client (M3-INT) overrides them.
 */
interface MediaHostCalls {
    /** RN: `fetchMobileMediaLibrary` (`apps/mobile/src/features/media-gen/api.ts:79`, `GET /api/media-gen/library`). */
    suspend fun fetchMediaLibrary(
        environmentId: String,
        query: MediaLibraryQuery = MediaLibraryQuery(),
    ): CoreValueResult<MediaLibraryPage> = hostCallNotAttached()

    /** RN: `updateMobileMediaItem` (`apps/mobile/src/features/media-gen/api.ts:97`, `PATCH /api/media-gen/library/:id`). */
    suspend fun updateMediaItem(
        environmentId: String,
        itemId: String,
        args: MediaLibraryUpdateArgs,
    ): CoreValueResult<MediaLibraryItem> = hostCallNotAttached()

    /** RN: `deleteMobileMediaItem` (`apps/mobile/src/features/media-gen/api.ts:107`, `POST /api/media-gen/library/:id/delete`). */
    suspend fun deleteMediaItem(
        environmentId: String,
        itemId: String,
    ): CoreValueResult<Unit> = hostCallNotAttached()

    /** RN: `uploadMobileMediaInput` (`apps/mobile/src/features/media-gen/api.ts:116`, `POST /api/media-gen/inputs`). */
    suspend fun uploadMediaInput(
        environmentId: String,
        bytes: ByteArray,
        mimeType: String,
    ): CoreValueResult<MediaInputUploadResult> = hostCallNotAttached()

    /** RN: `fetchMobileMediaCapabilities` (`apps/mobile/src/features/media-gen/api.ts:132`, `GET /api/media-gen/capabilities`). */
    suspend fun fetchMediaCapabilities(
        environmentId: String,
    ): CoreValueResult<MediaCapabilitiesResponse> = hostCallNotAttached()

    /** RN: `setMobileMediaProviderEnabled` (`apps/mobile/src/features/media-gen/api.ts:147`, `PATCH /api/media-gen/providers/:provider`). */
    suspend fun setMediaProviderEnabled(
        environmentId: String,
        provider: String,
        enabled: Boolean,
    ): CoreValueResult<MediaCapabilitiesResponse> = hostCallNotAttached()

    /** RN: `saveMobileMediaProviderKey` (`apps/mobile/src/features/media-gen/api.ts:164`, `PUT /api/media-gen/providers/:provider/key`). */
    suspend fun saveMediaProviderKey(
        environmentId: String,
        provider: String,
        apiKey: String,
    ): CoreValueResult<MediaCapabilitiesResponse> = hostCallNotAttached()

    /** RN: `deleteMobileMediaProviderKey` (`apps/mobile/src/features/media-gen/api.ts:181`, `POST /api/media-gen/providers/:provider/key/delete`). */
    suspend fun deleteMediaProviderKey(
        environmentId: String,
        provider: String,
    ): CoreValueResult<MediaCapabilitiesResponse> = hostCallNotAttached()

    /** RN: `generateMobileImage` (`apps/mobile/src/features/media-gen/api.ts:197`, `POST /api/media-gen/generate-image`). */
    suspend fun generateMediaImage(
        environmentId: String,
        args: MediaGenerateImageArgs,
    ): CoreValueResult<MediaGenerationResult> = hostCallNotAttached()

    /** RN: `editMobileImage` (`apps/mobile/src/features/media-gen/api.ts:214`, `POST /api/media-gen/edit-image`). */
    suspend fun editMediaImage(
        environmentId: String,
        args: MediaEditImageArgs,
    ): CoreValueResult<MediaGenerationResult> = hostCallNotAttached()

    /** RN: `generateMobileVideo` (`apps/mobile/src/features/media-gen/api.ts:231`, `POST /api/media-gen/generate-video`). */
    suspend fun generateMediaVideo(
        environmentId: String,
        args: MediaGenerateVideoArgs,
    ): CoreValueResult<MediaGenerationResult> = hostCallNotAttached()

    /**
     * Fetches image/video bytes for an authenticated host media path (`/api/media-gen/file/...`).
     * RN: `useEnvironmentMediaUri` (`lib/environmentMediaUri.ts`) & `shareMobileMedia` (`features/media-gen/mobileMediaShare.ts:11`).
     */
    suspend fun fetchMediaBytes(
        environmentId: String,
        urlPath: String,
    ): CoreValueResult<MediaBinaryPayload> = hostCallNotAttached()

    /**
     * Opens a host media path as a stream, for videos that must not be held whole in memory.
     * RN: `useEnvironmentMediaUri` streams videos to a cache file (`lib/environmentMediaUri.ts:110`).
     */
    suspend fun openMediaStream(
        environmentId: String,
        urlPath: String,
    ): CoreValueResult<MediaByteStream> = hostCallNotAttached()
}

/** Demo data for the preview and demo launch only. */
class PreviewMediaHostCalls(
    initialItems: List<MediaLibraryItem> = defaultPreviewMediaItems(),
    initialCapabilities: MediaCapabilitiesResponse = defaultPreviewMediaCapabilities(),
) : MediaHostCalls {
    private val lock = Any()
    private val items = initialItems.toMutableList()
    private var providers = initialCapabilities.providers.toMutableList()
    private var models = initialCapabilities.models.toMutableList()
    private val nextId = AtomicInteger(100)
    private val pngCache = ConcurrentHashMap<String, ByteArray>()

    override suspend fun fetchMediaLibrary(
        environmentId: String,
        query: MediaLibraryQuery,
    ): CoreValueResult<MediaLibraryPage> = synchronized(lock) {
        val filtered = items.filter { item ->
            val kindOk = query.kind == null || item.kind == query.kind
            val savedOk = query.saved == null || item.saved == query.saved
            kindOk && savedOk
        }.sortedWith(compareByDescending<MediaLibraryItem> { it.createdAtMs }.thenByDescending { it.id })
        val offset = query.cursor?.toIntOrNull()?.coerceAtLeast(0) ?: 0
        val limit = query.limit.coerceIn(1, 100)
        val page = filtered.drop(offset).take(limit)
        val nextCursor = if (offset + page.size < filtered.size) (offset + page.size).toString() else null
        CoreValueResult.Success(MediaLibraryPage(items = page, total = filtered.size, nextCursor = nextCursor))
    }

    override suspend fun updateMediaItem(
        environmentId: String,
        itemId: String,
        args: MediaLibraryUpdateArgs,
    ): CoreValueResult<MediaLibraryItem> = synchronized(lock) {
        val index = items.indexOfFirst { it.id == itemId }
        if (index < 0) return@synchronized CoreValueResult.Failure("Media item not found.")
        val updated = items[index].copy(saved = args.saved)
        items[index] = updated
        CoreValueResult.Success(updated)
    }

    override suspend fun deleteMediaItem(
        environmentId: String,
        itemId: String,
    ): CoreValueResult<Unit> = synchronized(lock) {
        val removed = items.removeAll { it.id == itemId }
        if (removed) CoreValueResult.Success(Unit) else CoreValueResult.Failure("Media item not found.")
    }

    override suspend fun uploadMediaInput(
        environmentId: String,
        bytes: ByteArray,
        mimeType: String,
    ): CoreValueResult<MediaInputUploadResult> = synchronized(lock) {
        val id = nextId.incrementAndGet()
        val ext = when (mimeType) {
            "image/jpeg" -> "jpg"
            "image/webp" -> "webp"
            "image/gif" -> "gif"
            else -> "png"
        }
        CoreValueResult.Success(
            MediaInputUploadResult(
                path = "inputs/preview-$id.$ext",
                mimeType = mimeType,
                sizeBytes = bytes.size.toLong(),
            ),
        )
    }

    override suspend fun fetchMediaCapabilities(
        environmentId: String,
    ): CoreValueResult<MediaCapabilitiesResponse> = synchronized(lock) {
        CoreValueResult.Success(snapshotCapabilities())
    }

    override suspend fun setMediaProviderEnabled(
        environmentId: String,
        provider: String,
        enabled: Boolean,
    ): CoreValueResult<MediaCapabilitiesResponse> = synchronized(lock) {
        val idx = providers.indexOfFirst { it.provider == provider }
        if (idx < 0) return@synchronized CoreValueResult.Failure("Provider not found.")
        providers[idx] = providers[idx].copy(enabled = enabled)
        syncModelConfiguredFlags()
        CoreValueResult.Success(snapshotCapabilities())
    }

    override suspend fun saveMediaProviderKey(
        environmentId: String,
        provider: String,
        apiKey: String,
    ): CoreValueResult<MediaCapabilitiesResponse> = synchronized(lock) {
        val idx = providers.indexOfFirst { it.provider == provider }
        if (idx < 0) return@synchronized CoreValueResult.Failure("Provider not found.")
        providers[idx] = providers[idx].copy(hasStoredKey = true, ready = true)
        syncModelConfiguredFlags()
        CoreValueResult.Success(snapshotCapabilities())
    }

    override suspend fun deleteMediaProviderKey(
        environmentId: String,
        provider: String,
    ): CoreValueResult<MediaCapabilitiesResponse> = synchronized(lock) {
        val idx = providers.indexOfFirst { it.provider == provider }
        if (idx < 0) return@synchronized CoreValueResult.Failure("Provider not found.")
        val current = providers[idx]
        providers[idx] = current.copy(hasStoredKey = false, ready = current.detected)
        syncModelConfiguredFlags()
        CoreValueResult.Success(snapshotCapabilities())
    }

    override suspend fun generateMediaImage(
        environmentId: String,
        args: MediaGenerateImageArgs,
    ): CoreValueResult<MediaGenerationResult> = synchronized(lock) {
        appendGeneratedItem(
            kind = MediaKind.IMAGE,
            operation = MediaOperation.GENERATE_IMAGE,
            prompt = args.prompt,
            provider = args.provider ?: "codex_cli",
            model = args.model,
            aspectRatio = args.aspectRatio ?: "1:1",
            durationMs = null,
            sourceItemId = null,
        )
    }

    override suspend fun editMediaImage(
        environmentId: String,
        args: MediaEditImageArgs,
    ): CoreValueResult<MediaGenerationResult> = synchronized(lock) {
        val sourceId = args.referenceImages.firstOrNull()?.let { refPath ->
            items.firstOrNull { it.inputPath == refPath }?.id
        }
        appendGeneratedItem(
            kind = MediaKind.IMAGE,
            operation = MediaOperation.EDIT_IMAGE,
            prompt = args.prompt,
            provider = args.provider ?: "codex_cli",
            model = args.model,
            aspectRatio = args.aspectRatio ?: "1:1",
            durationMs = null,
            sourceItemId = sourceId,
        )
    }

    override suspend fun generateMediaVideo(
        environmentId: String,
        args: MediaGenerateVideoArgs,
    ): CoreValueResult<MediaGenerationResult> = synchronized(lock) {
        appendGeneratedItem(
            kind = MediaKind.VIDEO,
            operation = MediaOperation.GENERATE_VIDEO,
            prompt = args.prompt,
            provider = args.provider ?: "xai",
            model = args.model,
            aspectRatio = args.aspectRatio ?: "16:9",
            durationMs = (args.durationSeconds ?: 8) * 1000L,
            sourceItemId = null,
        )
    }

    override suspend fun fetchMediaBytes(
        environmentId: String,
        urlPath: String,
    ): CoreValueResult<MediaBinaryPayload> {
        val bytes = pngCache.computeIfAbsent(urlPath) { renderDemoPng(urlPath) }
        return CoreValueResult.Success(MediaBinaryPayload(bytes = bytes, mimeType = "image/png"))
    }

    override suspend fun openMediaStream(
        environmentId: String,
        urlPath: String,
    ): CoreValueResult<MediaByteStream> {
        val bytes = pngCache.computeIfAbsent(urlPath) { renderDemoPng(urlPath) }
        return CoreValueResult.Success(
            MediaByteStream(java.io.ByteArrayInputStream(bytes), "image/png", bytes.size.toLong()),
        )
    }

    private fun appendGeneratedItem(
        kind: MediaKind,
        operation: MediaOperation,
        prompt: String,
        provider: String,
        model: String,
        aspectRatio: String,
        durationMs: Long?,
        sourceItemId: String?,
    ): CoreValueResult<MediaGenerationResult> {
        val num = nextId.incrementAndGet()
        val id = "media-gen-$num"
        val (w, h) = dimensionsForRatio(aspectRatio)
        val ext = if (kind == MediaKind.VIDEO) "mp4" else "png"
        val item = MediaLibraryItem(
            id = id,
            kind = kind,
            operation = operation,
            prompt = prompt,
            provider = provider,
            model = model,
            aspectRatio = aspectRatio,
            width = w,
            height = h,
            durationMs = durationMs,
            createdAtMs = 1_776_000_000_000L + num * 1000L,
            fileName = "$id.$ext",
            mimeType = if (kind == MediaKind.VIDEO) "video/mp4" else "image/png",
            inputPath = "library/$id.$ext",
            url = "/api/media-gen/file/$id",
            thumbUrl = if (kind == MediaKind.IMAGE) "/api/media-gen/thumb/$id" else null,
            saved = false,
            sourceItemId = sourceItemId,
            urlsExpireAtMs = Long.MAX_VALUE / 2,
        )
        items.add(0, item)
        return CoreValueResult.Success(MediaGenerationResult(jobId = "job-$num", libraryItemId = id))
    }

    private fun syncModelConfiguredFlags() {
        val byProvider = providers.associateBy { it.provider }
        models = models.map { model ->
            val p = byProvider[model.provider]
            val configured = if (p == null) {
                model.configured
            } else if (p.routeKind == MediaRouteKind.BYOS_CLI) {
                p.enabled && (p.cliAuth == MediaCliAuthState.SIGNED_IN || (p.cliAuth == null && p.detected))
            } else {
                p.enabled && (p.hasStoredKey || p.detected || p.ready)
            }
            model.copy(configured = configured)
        }.toMutableList()
    }

    private fun snapshotCapabilities(): MediaCapabilitiesResponse =
        MediaCapabilitiesResponse(models = models.toList(), providers = providers.toList())

    private fun dimensionsForRatio(ratio: String): Pair<Int, Int> = when (ratio) {
        "16:9" -> 1280 to 720
        "9:16" -> 720 to 1280
        "4:5" -> 1024 to 1280
        "3:2" -> 1200 to 800
        else -> 1024 to 1024
    }

    private fun renderDemoPng(urlPath: String): ByteArray {
        val (topColor, bottomColor, accentColor, w, h) = when {
            urlPath.contains("media-1") -> PreviewArtwork(0xFFD9C5B2.toInt(), 0xFF8C735B.toInt(), 0xFFF2E9DF.toInt(), 240, 320)
            urlPath.contains("media-2") -> PreviewArtwork(0xFF4A6274.toInt(), 0xFF1F2D3A.toInt(), 0xFFD9E6F2.toInt(), 320, 180)
            urlPath.contains("media-3") -> PreviewArtwork(0xFF6B5B53.toInt(), 0xFF2B2522.toInt(), 0xFFE8DED6.toInt(), 320, 180)
            urlPath.contains("media-4") -> PreviewArtwork(0xFFC27B48.toInt(), 0xFF4D2B1B.toInt(), 0xFFF7D5B0.toInt(), 256, 256)
            urlPath.contains("media-5") -> PreviewArtwork(0xFF8B9299.toInt(), 0xFF3E444A.toInt(), 0xFFD5DAE0.toInt(), 240, 300)
            urlPath.contains("media-6") -> PreviewArtwork(0xFF253240.toInt(), 0xFF121821.toInt(), 0xFF7B93AB.toInt(), 180, 320)
            else -> PreviewArtwork(0xFF5A6572.toInt(), 0xFF252A30.toInt(), 0xFFDCE3EB.toInt(), 256, 256)
        }
        val bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        val bgPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            shader = LinearGradient(0f, 0f, 0f, h.toFloat(), topColor, bottomColor, Shader.TileMode.CLAMP)
        }
        canvas.drawRect(0f, 0f, w.toFloat(), h.toFloat(), bgPaint)
        val shapePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = accentColor
            alpha = 185
        }
        canvas.drawCircle(w * 0.62f, h * 0.34f, minOf(w, h) * 0.22f, shapePaint)
        val plinthPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            color = Color.argb(120, 20, 20, 24)
        }
        canvas.drawRoundRect(RectF(w * 0.14f, h * 0.64f, w * 0.86f, h * 0.88f), 18f, 18f, plinthPaint)
        val out = ByteArrayOutputStream()
        bitmap.compress(Bitmap.CompressFormat.PNG, 90, out)
        bitmap.recycle()
        return out.toByteArray()
    }

    private data class PreviewArtwork(
        val top: Int,
        val bottom: Int,
        val accent: Int,
        val width: Int,
        val height: Int,
    )
}
