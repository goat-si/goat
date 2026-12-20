package si.goat.mobile.core.media

/**
 * Models for the Media surface (`apps/mobile/src/features/media-gen/api.ts` & `@goat2/client`
 * `mediaLibrary.ts`, `mediaGen.ts`, `mediaStudioDraft.ts`).
 */
enum class MediaKind {
    IMAGE,
    VIDEO,
}

enum class MediaOperation {
    GENERATE_IMAGE,
    EDIT_IMAGE,
    GENERATE_VIDEO,
}

enum class MediaRouteKind {
    BYOS_CLI,
    BYOK,
}

enum class MediaCliAuthState {
    NOT_INSTALLED,
    NOT_SIGNED_IN,
    SIGNED_IN,
}

/** Exact RN `MEDIA_LIBRARY_FILTERS` order (`packages/goat2-client/src/mediaLibrary.ts:7`). */
enum class MediaLibraryFilter(val label: String) {
    ALL("All"),
    IMAGES("Images"),
    VIDEOS("Videos"),
    SAVED("Saved"),
}

/** Exact RN `MEDIA_STUDIO_MODES` order (`packages/goat2-client/src/mediaStudioDraft.ts:21`). */
enum class MediaStudioMode(val label: String) {
    IMAGE("Image"),
    VIDEO("Video"),
    EDIT("Edit"),
}

data class MediaLibraryQuery(
    val kind: MediaKind? = null,
    val saved: Boolean? = null,
    val cursor: String? = null,
    val limit: Int = 60,
)

data class MediaLibraryItem(
    val id: String,
    val kind: MediaKind,
    val operation: MediaOperation,
    val prompt: String,
    val provider: String,
    val model: String,
    val aspectRatio: String? = null,
    val width: Int? = null,
    val height: Int? = null,
    val durationMs: Long? = null,
    val createdAtMs: Long,
    val fileName: String,
    val mimeType: String,
    val inputPath: String,
    val url: String? = null,
    val thumbUrl: String? = null,
    val saved: Boolean = false,
    val sourceItemId: String? = null,
    val urlsExpireAtMs: Long? = null,
)

data class MediaLibraryPage(
    val items: List<MediaLibraryItem>,
    val total: Int,
    val nextCursor: String? = null,
)

data class MediaLibraryUpdateArgs(
    val saved: Boolean,
)

data class MediaInputUploadResult(
    val path: String,
    val mimeType: String,
    val sizeBytes: Long,
)

data class MediaModelCapability(
    val provider: String,
    val modelId: String,
    val displayName: String,
    val kind: MediaKind,
    val operations: List<MediaOperation>,
    val configured: Boolean,
    val routeKind: MediaRouteKind? = null,
    val maxReferenceImages: Int = 4,
    val supportsTransparentBackground: Boolean = false,
    val supportsMask: Boolean = false,
    val supportsFirstFrame: Boolean = false,
    val supportsAudio: Boolean = false,
    val r2vMaxResolution: String? = null,
    val aspectRatios: List<String> = emptyList(),
    val resolutions: List<String> = emptyList(),
    val durationsSeconds: List<Int> = emptyList(),
)

data class MediaProviderStatus(
    val provider: String,
    val displayName: String,
    val routeKind: MediaRouteKind,
    val detected: Boolean = false,
    val enabled: Boolean = true,
    val ready: Boolean = false,
    val hasStoredKey: Boolean = false,
    val cliAuth: MediaCliAuthState? = null,
)

data class MediaCapabilitiesResponse(
    val models: List<MediaModelCapability>,
    val providers: List<MediaProviderStatus> = emptyList(),
)

data class MediaGenerateImageArgs(
    val prompt: String,
    val model: String,
    val provider: String? = null,
    val referenceImages: List<String> = emptyList(),
    val aspectRatio: String? = null,
    val resolution: String? = null,
    val outputFormat: String? = null,
    val outputPath: String? = null,
    val transparentBackground: Boolean = false,
    val clientRequestId: String? = null,
)

data class MediaEditImageArgs(
    val prompt: String,
    val model: String,
    val provider: String? = null,
    val referenceImages: List<String> = emptyList(),
    val aspectRatio: String? = null,
    val resolution: String? = null,
    val maskPath: String? = null,
    val outputFormat: String? = null,
    val outputPath: String? = null,
    val transparentBackground: Boolean = false,
    val clientRequestId: String? = null,
)

data class MediaVideoKeyframe(
    val timestampSeconds: Double,
    val imagePath: String,
)

data class MediaGenerateVideoArgs(
    val prompt: String,
    val model: String,
    val provider: String? = null,
    val imagePath: String? = null,
    val referenceImages: List<String> = emptyList(),
    val durationSeconds: Int? = null,
    val aspectRatio: String? = null,
    val resolution: String? = null,
    val audio: Boolean? = null,
    val keyframes: List<MediaVideoKeyframe> = emptyList(),
    val outputPath: String? = null,
    val clientRequestId: String? = null,
)

sealed interface MediaStudioGenerateRequest {
    val prompt: String
    val aspectRatio: String?
    val kind: MediaKind

    data class GenerateImage(val args: MediaGenerateImageArgs) : MediaStudioGenerateRequest {
        override val prompt: String get() = args.prompt
        override val aspectRatio: String? get() = args.aspectRatio
        override val kind: MediaKind get() = MediaKind.IMAGE
    }

    data class EditImage(val args: MediaEditImageArgs) : MediaStudioGenerateRequest {
        override val prompt: String get() = args.prompt
        override val aspectRatio: String? get() = args.aspectRatio
        override val kind: MediaKind get() = MediaKind.IMAGE
    }

    data class GenerateVideo(val args: MediaGenerateVideoArgs) : MediaStudioGenerateRequest {
        override val prompt: String get() = args.prompt
        override val aspectRatio: String? get() = args.aspectRatio
        override val kind: MediaKind get() = MediaKind.VIDEO
    }
}

data class MediaGenerationResult(
    val jobId: String,
    val libraryItemId: String? = null,
)

/**
 * An open host media body for large media (video). The receiver reads and closes [stream]; [contentLength] is the
 * declared length when the host sends one, so an oversized body is refused before any read.
 */
class MediaByteStream(
    val stream: java.io.InputStream,
    val mimeType: String?,
    val contentLength: Long?,
)

data class MediaBinaryPayload(
    val bytes: ByteArray,
    val mimeType: String,
) {
    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is MediaBinaryPayload) return false
        return mimeType == other.mimeType && bytes.contentEquals(other.bytes)
    }

    override fun hashCode(): Int = 31 * bytes.contentHashCode() + mimeType.hashCode()
}

fun defaultPreviewMediaCapabilities(): MediaCapabilitiesResponse = MediaCapabilitiesResponse(
    providers = listOf(
        MediaProviderStatus(
            provider = "codex_cli",
            displayName = "Codex (ChatGPT)",
            routeKind = MediaRouteKind.BYOS_CLI,
            detected = true,
            enabled = true,
            ready = true,
            hasStoredKey = false,
            cliAuth = MediaCliAuthState.SIGNED_IN,
        ),
        MediaProviderStatus(
            provider = "antigravity_cli",
            displayName = "Antigravity (Gemini)",
            routeKind = MediaRouteKind.BYOS_CLI,
            detected = false,
            enabled = true,
            ready = false,
            hasStoredKey = false,
            cliAuth = MediaCliAuthState.NOT_SIGNED_IN,
        ),
        MediaProviderStatus(
            provider = "grok_cli",
            displayName = "Grok",
            routeKind = MediaRouteKind.BYOS_CLI,
            detected = false,
            enabled = false,
            ready = false,
            hasStoredKey = false,
            cliAuth = MediaCliAuthState.NOT_INSTALLED,
        ),
        MediaProviderStatus(
            provider = "openai",
            displayName = "OpenAI",
            routeKind = MediaRouteKind.BYOK,
            detected = false,
            enabled = true,
            ready = true,
            hasStoredKey = true,
        ),
        MediaProviderStatus(
            provider = "google",
            displayName = "Google Gemini",
            routeKind = MediaRouteKind.BYOK,
            detected = false,
            enabled = true,
            ready = false,
            hasStoredKey = false,
        ),
        MediaProviderStatus(
            provider = "xai",
            displayName = "xAI",
            routeKind = MediaRouteKind.BYOK,
            detected = false,
            enabled = true,
            ready = true,
            hasStoredKey = true,
        ),
    ),
    models = listOf(
        MediaModelCapability(
            provider = "codex_cli",
            modelId = "codex-cli-image",
            displayName = "Codex CLI Image",
            kind = MediaKind.IMAGE,
            operations = listOf(MediaOperation.GENERATE_IMAGE, MediaOperation.EDIT_IMAGE),
            configured = true,
            routeKind = MediaRouteKind.BYOS_CLI,
            maxReferenceImages = 4,
            supportsTransparentBackground = true,
            supportsMask = false,
            aspectRatios = listOf("1:1", "16:9", "9:16", "4:5", "3:2"),
            resolutions = listOf("1K", "2K"),
        ),
        MediaModelCapability(
            provider = "openai",
            modelId = "gpt-image-1.5",
            displayName = "GPT Image 1.5",
            kind = MediaKind.IMAGE,
            operations = listOf(MediaOperation.GENERATE_IMAGE, MediaOperation.EDIT_IMAGE),
            configured = true,
            routeKind = MediaRouteKind.BYOK,
            maxReferenceImages = 4,
            supportsTransparentBackground = true,
            supportsMask = true,
            aspectRatios = listOf("1:1", "16:9", "9:16", "4:5", "3:2"),
            resolutions = listOf("1024px", "2048px"),
        ),
        MediaModelCapability(
            provider = "google",
            modelId = "imagen-4",
            displayName = "Imagen 4",
            kind = MediaKind.IMAGE,
            operations = listOf(MediaOperation.GENERATE_IMAGE),
            configured = false,
            routeKind = MediaRouteKind.BYOK,
            maxReferenceImages = 0,
            aspectRatios = listOf("1:1", "16:9", "9:16"),
            resolutions = listOf("1K", "2K"),
        ),
        MediaModelCapability(
            provider = "xai",
            modelId = "grok-imagine-video",
            displayName = "Grok Imagine Video",
            kind = MediaKind.VIDEO,
            operations = listOf(MediaOperation.GENERATE_VIDEO),
            configured = true,
            routeKind = MediaRouteKind.BYOK,
            maxReferenceImages = 3,
            supportsFirstFrame = true,
            supportsAudio = true,
            r2vMaxResolution = "720p",
            aspectRatios = listOf("16:9", "9:16", "1:1"),
            resolutions = listOf("720p", "1080p"),
            durationsSeconds = listOf(5, 8, 12),
        ),
    ),
)

fun defaultPreviewMediaItems(): List<MediaLibraryItem> = listOf(
    MediaLibraryItem(
        id = "media-1",
        kind = MediaKind.IMAGE,
        operation = MediaOperation.GENERATE_IMAGE,
        prompt = "Sunlit ceramic vase on travertine plinth, soft morning shadows",
        provider = "codex_cli",
        model = "codex-cli-image",
        aspectRatio = "3:4",
        width = 960,
        height = 1280,
        createdAtMs = 1_775_900_600_000L,
        fileName = "sunlit-ceramic-vase.png",
        mimeType = "image/png",
        inputPath = "library/media-1.png",
        url = "/api/media-gen/file/media-1",
        thumbUrl = "/api/media-gen/thumb/media-1",
        saved = true,
        urlsExpireAtMs = Long.MAX_VALUE / 2,
    ),
    MediaLibraryItem(
        id = "media-2",
        kind = MediaKind.IMAGE,
        operation = MediaOperation.GENERATE_IMAGE,
        prompt = "Misty alpine ridge at first light, film grain",
        provider = "openai",
        model = "gpt-image-1.5",
        aspectRatio = "16:9",
        width = 1600,
        height = 900,
        createdAtMs = 1_775_900_500_000L,
        fileName = "misty-alpine-ridge.png",
        mimeType = "image/png",
        inputPath = "library/media-2.png",
        url = "/api/media-gen/file/media-2",
        thumbUrl = "/api/media-gen/thumb/media-2",
        saved = false,
        urlsExpireAtMs = Long.MAX_VALUE / 2,
    ),
    MediaLibraryItem(
        id = "media-3",
        kind = MediaKind.VIDEO,
        operation = MediaOperation.GENERATE_VIDEO,
        prompt = "Slow pan across paper-cut architectural courtyard",
        provider = "xai",
        model = "grok-imagine-video",
        aspectRatio = "16:9",
        width = 1280,
        height = 720,
        durationMs = 8_000L,
        createdAtMs = 1_775_900_400_000L,
        fileName = "paper-courtyard.mp4",
        mimeType = "video/mp4",
        inputPath = "library/media-3.mp4",
        url = "/api/media-gen/file/media-3",
        thumbUrl = null,
        saved = true,
        urlsExpireAtMs = Long.MAX_VALUE / 2,
    ),
    MediaLibraryItem(
        id = "media-4",
        kind = MediaKind.IMAGE,
        operation = MediaOperation.EDIT_IMAGE,
        prompt = "Warm dusk tungsten light on the ceramic vase",
        provider = "openai",
        model = "gpt-image-1.5",
        aspectRatio = "1:1",
        width = 1024,
        height = 1024,
        createdAtMs = 1_775_900_300_000L,
        fileName = "dusk-ceramic-vase.png",
        mimeType = "image/png",
        inputPath = "library/media-4.png",
        url = "/api/media-gen/file/media-4",
        thumbUrl = "/api/media-gen/thumb/media-4",
        saved = false,
        sourceItemId = "media-1",
        urlsExpireAtMs = Long.MAX_VALUE / 2,
    ),
    MediaLibraryItem(
        id = "media-5",
        kind = MediaKind.IMAGE,
        operation = MediaOperation.GENERATE_IMAGE,
        prompt = "Brutalist concrete library atrium, overcast sky",
        provider = "codex_cli",
        model = "codex-cli-image",
        aspectRatio = "4:5",
        width = 1024,
        height = 1280,
        createdAtMs = 1_775_900_200_000L,
        fileName = "concrete-atrium.png",
        mimeType = "image/png",
        inputPath = "library/media-5.png",
        url = "/api/media-gen/file/media-5",
        thumbUrl = "/api/media-gen/thumb/media-5",
        saved = false,
        urlsExpireAtMs = Long.MAX_VALUE / 2,
    ),
    MediaLibraryItem(
        id = "media-6",
        kind = MediaKind.VIDEO,
        operation = MediaOperation.GENERATE_VIDEO,
        prompt = "Rain ripples on dark slate tiles at night",
        provider = "xai",
        model = "grok-imagine-video",
        aspectRatio = "9:16",
        width = 720,
        height = 1280,
        durationMs = 5_000L,
        createdAtMs = 1_775_900_100_000L,
        fileName = "rain-slate-tiles.mp4",
        mimeType = "video/mp4",
        inputPath = "library/media-6.mp4",
        url = "/api/media-gen/file/media-6",
        thumbUrl = null,
        saved = false,
        urlsExpireAtMs = Long.MAX_VALUE / 2,
    ),
)
