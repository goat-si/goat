package si.goat.mobile.features.mediastudio

import java.util.Locale

/** High-level screen load state for Media Studio (supports loading, empty, error, and offline states). */
sealed class MediaStudioLoadState {
    data object Idle : MediaStudioLoadState()
    data object Loading : MediaStudioLoadState()
    data object Loaded : MediaStudioLoadState()
    data class Offline(val reason: String) : MediaStudioLoadState()
    data class Failed(val message: String) : MediaStudioLoadState()
}

/** Editable draft used inside the Generate Media sheet. */
data class MediaGenerationDraft(
    val provider: String = "openai",
    val modelId: String = "gpt-image-1",
    val kind: MediaAssetKind = MediaAssetKind.IMAGE,
    val aspectRatio: String = "16:9",
    val prompt: String = "",
) {
    val promptCharacterCount: Int
        get() {
            val trimmed = prompt.trim()
            return trimmed.codePointCount(0, trimmed.length)
        }

    companion object {
        val supportedAspectRatios: List<String> = listOf("1:1", "4:3", "3:4", "16:9", "9:16", "21:9")
    }
}

/** Explicit delete confirmation lifecycle so destructive asset removal always requires confirmation. */
sealed class MediaDeleteConfirmationState {
    data object None : MediaDeleteConfirmationState()
    data class Pending(val asset: MediaAsset) : MediaDeleteConfirmationState()
    data class Deleting(val assetId: String) : MediaDeleteConfirmationState()
    data class Deleted(val plan: MediaDeletePlan) : MediaDeleteConfirmationState()

    val pendingAsset: MediaAsset?
        get() = (this as? Pending)?.asset
}

/** Semantic banner message displayed for export, generation, or delete feedback. */
data class MediaStudioActionBanner(
    val message: String,
    val tone: Tone,
) {
    enum class Tone { NEUTRAL, SUCCESS, WARNING, DANGER }
}

/** Immutable UI state snapshot published by [MediaStudioViewModel]. */
data class MediaStudioUiState(
    val loadState: MediaStudioLoadState = MediaStudioLoadState.Idle,
    val assets: List<MediaAsset> = emptyList(),
    val jobs: List<MediaGenerationJob> = emptyList(),
    val cacheStats: MediaPreviewCacheStats = MediaPreviewCacheStats(),
    val filter: MediaGalleryFilter = MediaGalleryFilter(),
    val selectedAssetForPreview: MediaAsset? = null,
    val isGenerateSheetPresented: Boolean = false,
    val generationDraft: MediaGenerationDraft = MediaGenerationDraft(),
    val isSubmittingJob: Boolean = false,
    val generationErrorMessage: String? = null,
    val deleteConfirmation: MediaDeleteConfirmationState = MediaDeleteConfirmationState.None,
    val lastDeletePlan: MediaDeletePlan? = null,
    val actionBanner: MediaStudioActionBanner? = null,
    val lastError: MediaStudioDomainError? = null,
) {
    val activeJobs: List<MediaGenerationJob>
        get() = jobs.filter { !it.status.isTerminal }

    val filteredAssets: List<MediaAsset>
        get() = assets.filter { filter.matches(it) }

    val isEmptyAfterLoad: Boolean
        get() = loadState is MediaStudioLoadState.Loaded &&
            filteredAssets.isEmpty() &&
            activeJobs.isEmpty()
}

/** Validation helpers matching `goat2_client_core::domains::media_studio::validation`. */
object MediaStudioValidation {
    fun validatePrompt(prompt: String) {
        val trimmed = prompt.trim()
        if (trimmed.isEmpty()) {
            throw MediaStudioDomainError.InvalidPrompt("prompt cannot be empty")
        }
        val scalarCount = trimmed.codePointCount(0, trimmed.length)
        if (scalarCount > MAX_MEDIA_PROMPT_CHARS) {
            throw MediaStudioDomainError.InvalidPrompt(
                "prompt exceeds $MAX_MEDIA_PROMPT_CHARS chars",
            )
        }
    }

    fun validateAspectRatio(aspect: String) {
        val parts = aspect.split(':')
        if (parts.size != 2) {
            throw MediaStudioDomainError.InvalidAspectRatio(aspect)
        }
        val wStr = parts[0]
        val hStr = parts[1]
        val validChars = wStr.isNotEmpty() && hStr.isNotEmpty() &&
            wStr.all { it in '0'..'9' } &&
            hStr.all { it in '0'..'9' }
        val width = if (validChars) wStr.toLongOrNull() else null
        val height = if (validChars) hStr.toLongOrNull() else null
        if (width == null || height == null || width !in 1L..64L || height !in 1L..64L) {
            throw MediaStudioDomainError.InvalidAspectRatio(aspect)
        }
    }

    fun validateCachePath(path: String) {
        if (path.isEmpty() || path.trim() != path || path.contains('\u0000')) {
            throw MediaStudioDomainError.InvalidCachePath(
                path = path,
                reason = "cache path cannot be empty, have outer whitespace, or contain NUL",
            )
        }
        val bytes = path.toByteArray(Charsets.UTF_8)
        val hasDrivePrefix = bytes.size >= 2 &&
            ((bytes[0] in 65..90) || (bytes[0] in 97..122)) &&
            bytes[1] == 58.toByte()
        if (path.startsWith("/") || path.contains("\\") || hasDrivePrefix) {
            throw MediaStudioDomainError.InvalidCachePath(
                path = path,
                reason = "cache path must be a relative POSIX path inside the preview cache root",
            )
        }
        if (path.split('/').any { it.isEmpty() || it == "." || it == ".." }) {
            throw MediaStudioDomainError.InvalidCachePath(
                path = path,
                reason = "cache path cannot contain empty, '.', or '..' segments",
            )
        }
    }
}

/** Deterministic byte formatter for Media Studio asset cards and cache occupancy stats. */
object MediaByteFormatter {
    fun format(bytes: Long): String {
        val safeBytes = bytes.coerceAtLeast(0L)
        if (safeBytes < 1_024L) return "$safeBytes B"
        val kb = safeBytes.toDouble() / 1_024.0
        if (kb < 1_024.0) return String.format(Locale.US, "%.1f KB", kb)
        val mb = kb / 1_024.0
        if (mb < 1_024.0) return String.format(Locale.US, "%.1f MB", mb)
        return String.format(Locale.US, "%.2f GB", mb / 1_024.0)
    }
}

internal val DEFAULT_PREVIEW_MEDIA_ASSETS: List<MediaAsset> = listOf(
    MediaAsset(
        assetId = "asset-studio-01",
        environmentId = "env-mac-studio",
        kind = MediaAssetKind.IMAGE,
        source = MediaAssetSource.GENERATED,
        modelId = "gpt-image-1",
        aspectRatio = "16:9",
        mimeType = "image/png",
        width = 1920,
        height = 1080,
        byteSize = 2_458_624L,
        prompt = "Minimalist industrial hardware workstation on matte aluminum desk",
        createdAtMs = 1_765_000_300_000L,
        jobId = "mjob-seed-01",
        exportState = MediaExportState.Idle,
    ),
    MediaAsset(
        assetId = "asset-studio-02",
        environmentId = "env-mac-studio",
        kind = MediaAssetKind.VIDEO,
        source = MediaAssetSource.GENERATED,
        modelId = "sora-2",
        aspectRatio = "9:16",
        mimeType = "video/mp4",
        width = 1080,
        height = 1920,
        byteSize = 14_680_064L,
        prompt = "Slow studio orbit around brushed titanium telemetry enclosure",
        createdAtMs = 1_765_000_200_000L,
        jobId = "mjob-seed-02",
        exportState = MediaExportState.Exported(destination = "Photos Library"),
    ),
    MediaAsset(
        assetId = "asset-studio-03",
        environmentId = "env-mac-studio",
        kind = MediaAssetKind.AUDIO,
        source = MediaAssetSource.UPLOADED,
        modelId = null,
        aspectRatio = "1:1",
        mimeType = "audio/wav",
        width = 0,
        height = 0,
        byteSize = 4_194_304L,
        prompt = "Ambient telemetry chime master recording",
        createdAtMs = 1_765_000_100_000L,
        jobId = null,
        exportState = MediaExportState.Idle,
    ),
    MediaAsset(
        assetId = "asset-studio-04",
        environmentId = "env-mac-studio",
        kind = MediaAssetKind.IMAGE,
        source = MediaAssetSource.UPLOADED,
        modelId = null,
        aspectRatio = "4:3",
        mimeType = "image/jpeg",
        width = 1600,
        height = 1200,
        byteSize = 1_120_400L,
        prompt = "Architecture diagram capture for release review",
        createdAtMs = 1_765_000_050_000L,
        jobId = null,
        exportState = MediaExportState.Idle,
    ),
)

internal val DEFAULT_PREVIEW_MEDIA_JOBS: List<MediaGenerationJob> = listOf(
    MediaGenerationJob(
        jobId = "mjob_preview_01",
        environmentId = "env-mac-studio",
        provider = "openai",
        modelId = "gpt-image-1",
        kind = MediaAssetKind.IMAGE,
        aspectRatio = "16:9",
        prompt = "High-contrast blueprint schematic of a distributed relay node",
        status = MediaJobStatus.RUNNING,
        progressPercent = 64,
        createdAtMs = 1_765_000_400_000L,
        updatedAtMs = 1_765_000_412_000L,
    ),
    MediaGenerationJob(
        jobId = "mjob_preview_02",
        environmentId = "env-mac-studio",
        provider = "openai",
        modelId = "sora-2",
        kind = MediaAssetKind.VIDEO,
        aspectRatio = "16:9",
        prompt = "Clean neutral-monochrome screen transition reel for release notes",
        status = MediaJobStatus.QUEUED,
        progressPercent = 0,
        createdAtMs = 1_765_000_420_000L,
        updatedAtMs = 1_765_000_420_000L,
    ),
)
