package si.goat.mobile.features.media

import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import si.goat.mobile.core.MediaCapabilitiesResponse
import si.goat.mobile.core.MediaCliAuthState
import si.goat.mobile.core.MediaEditImageArgs
import si.goat.mobile.core.MediaGenerateImageArgs
import si.goat.mobile.core.MediaGenerateVideoArgs
import si.goat.mobile.core.MediaKind
import si.goat.mobile.core.MediaLibraryFilter
import si.goat.mobile.core.MediaLibraryItem
import si.goat.mobile.core.MediaModelCapability
import si.goat.mobile.core.MediaOperation
import si.goat.mobile.core.MediaProviderStatus
import si.goat.mobile.core.MediaRouteKind
import si.goat.mobile.core.MediaStudioGenerateRequest
import si.goat.mobile.core.MediaStudioMode

/**
 * Pure Media logic ported 1:1 from `@goat2/client` (`mediaLibrary.ts`, `mediaGen.ts`,
 * `mediaStudioDraft.ts`) and `apps/mobile/src/features/media-gen/` (`displayFormat.ts`,
 * `mediaRatioGlyph.tsx`, `motion.ts`, `MobileMediaViewer.tsx:41`).
 */
val MEDIA_STUDIO_RATIOS: List<String> = listOf("1:1", "16:9", "9:16", "4:5", "3:2")
const val MEDIA_STUDIO_MAX_COUNT: Int = 4
val MEDIA_ROUTE_ORDER: List<MediaRouteKind> = listOf(MediaRouteKind.BYOS_CLI, MediaRouteKind.BYOK)

private val RATIO_REGEX = Regex("""^\s*(\d+(?:\.\d+)?)\s*[:x/]\s*(\d+(?:\.\d+)?)\s*$""")
private val SUNSET_MODEL_PREFIXES = listOf("sora", "v1/videos")
private val KNOWN_PROVIDERS = setOf("openai", "google", "xai", "codex_cli", "antigravity_cli", "grok_cli")
private val PROVIDER_DISPLAY_NAMES = mapOf(
    "openai" to "OpenAI",
    "google" to "Google Gemini",
    "xai" to "xAI",
    "codex_cli" to "Codex (ChatGPT)",
    "antigravity_cli" to "Antigravity (Gemini)",
    "grok_cli" to "Grok",
)
private val RAW_JSON_OR_STACK = Regex("""^\s*[\{\[]|\n\s*at\s+\S+|\bHTTP\s+\d{3}\b""", RegexOption.IGNORE_CASE)
private val RAW_CODE_TOKEN = Regex("""^[a-z][a-z0-9_.:-]{2,}$""")
private val RAW_ENV_SECRET = Regex("""\b[A-Z]{2,}_(?:API_KEY|KEY|TOKEN|SECRET)\b""")
private val HTTP_429_REGEX = Regex("""\b429\b""")
private val HTTP_401_403_REGEX = Regex("""\b(401|403)\b""")

object MediaStudioMotion {
    const val FAST_MS = 90
    const val DISCLOSURE_MS = 180
    const val DISCLOSURE_EXIT_MS = 120
    const val CROSSFADE_MS = 240
    const val SHIMMER_HALF_CYCLE_MS = 720
    const val SHIMMER_MIN_OPACITY = 0.34f
    const val SHIMMER_MAX_OPACITY = 0.72f
    const val TILE_PRESS_SCALE = 0.975f
    const val BUTTON_PRESS_SCALE = 0.94f
    const val VIEWER_ENTER_SCALE = 0.95f
    const val DISMISS_THRESHOLD_DP = 110f
    const val DISMISS_BACKDROP_RANGE_DP = 260f
    const val DISMISS_MAX_SCALE_DROP = 0.14f
}

data class MediaStudioReference(
    val path: String,
    val previewUrl: String? = null,
    val itemId: String? = null,
)

data class MediaStudioDraft(
    val mode: MediaStudioMode = MediaStudioMode.IMAGE,
    val prompt: String = "",
    val provider: String? = null,
    val modelId: String? = null,
    val aspectRatio: String? = "1:1",
    val resolution: String? = null,
    val count: Int = 1,
    val durationSeconds: Int? = null,
    val references: List<MediaStudioReference> = emptyList(),
    val maskPath: String? = null,
    val audio: Boolean = true,
)

val EMPTY_MEDIA_STUDIO_DRAFT = MediaStudioDraft()

enum class MediaStudioItemIntent {
    EDIT,
    REUSE,
    REFERENCE,
}

data class MediaModelRouteGroup(
    val routeKind: MediaRouteKind,
    val models: List<MediaModelCapability>,
)

data class MediaValidationIssue(
    val code: String,
    val field: String,
    val message: String,
)

sealed interface MediaStudioBuildResult {
    data class Ok(val request: MediaStudioGenerateRequest, val count: Int) : MediaStudioBuildResult
    data class Error(val code: String, val field: String, val message: String) : MediaStudioBuildResult
}

fun mediaItemMatchesFilter(item: MediaLibraryItem, filter: MediaLibraryFilter): Boolean = when (filter) {
    MediaLibraryFilter.ALL -> true
    MediaLibraryFilter.IMAGES -> item.kind == MediaKind.IMAGE
    MediaLibraryFilter.VIDEOS -> item.kind == MediaKind.VIDEO
    MediaLibraryFilter.SAVED -> item.saved
}

fun mediaAspect(ratio: String? = null, width: Int? = null, height: Int? = null): Float {
    var value = Float.NaN
    if (width != null && height != null && width > 0 && height > 0) {
        value = width.toFloat() / height.toFloat()
    } else if (!ratio.isNullOrBlank()) {
        val match = RATIO_REGEX.matchEntire(ratio)
        if (match != null) {
            val w = match.groupValues[1].toFloatOrNull()
            val h = match.groupValues[2].toFloatOrNull()
            if (w != null && h != null && w > 0f && h > 0f) {
                value = w / h
            }
        }
    }
    if (!value.isFinite() || value <= 0f) return 1f
    return value.coerceIn(0.25f, 4f)
}

fun <T> balanceMasonryColumns(
    items: List<T>,
    columnCount: Int,
    aspectOf: (T) -> Float,
): List<List<T>> {
    val count = max(1, columnCount)
    val columns = List(count) { mutableListOf<T>() }
    val heights = DoubleArray(count)
    for (item in items) {
        var target = 0
        for (i in 1 until count) {
            if (heights[i] < heights[target] - 1e-9) target = i
        }
        columns[target].add(item)
        heights[target] += 1.0 / max(0.25, aspectOf(item).toDouble())
    }
    return columns
}

fun mediaLibraryUrlsStale(
    items: List<MediaLibraryItem>,
    nowMs: Long,
    marginMs: Long = 5 * 60_000L,
): Boolean = items.any { item ->
    val exp = item.urlsExpireAtMs
    exp != null && exp - nowMs <= marginMs
}

fun mergeMediaLibraryItems(
    current: List<MediaLibraryItem>,
    incoming: List<MediaLibraryItem>,
): List<MediaLibraryItem> {
    val byId = LinkedHashMap<String, MediaLibraryItem>()
    for (item in current) byId[item.id] = item
    for (item in incoming) byId[item.id] = item
    return byId.values.sortedWith(
        compareByDescending<MediaLibraryItem> { it.createdAtMs }.thenByDescending { it.id },
    )
}

fun mediaProviderCliAuth(provider: MediaProviderStatus): MediaCliAuthState =
    provider.cliAuth ?: if (provider.detected) MediaCliAuthState.SIGNED_IN else MediaCliAuthState.NOT_SIGNED_IN

fun mediaModelKey(model: MediaModelCapability): String = "${model.provider}:${model.modelId}"

fun mediaModelRouteKind(model: MediaModelCapability): MediaRouteKind {
    model.routeKind?.let { return it }
    return if (model.provider in setOf("codex_cli", "antigravity_cli", "grok_cli")) {
        MediaRouteKind.BYOS_CLI
    } else {
        MediaRouteKind.BYOK
    }
}

fun filterMediaModels(
    capabilities: MediaCapabilitiesResponse?,
    operation: MediaOperation,
): List<MediaModelCapability> =
    capabilities?.models?.filter { operation in it.operations }.orEmpty()

fun filterConfiguredMediaModels(
    capabilities: MediaCapabilitiesResponse?,
    operation: MediaOperation,
): List<MediaModelCapability> =
    filterMediaModels(capabilities, operation).filter { it.configured }

fun groupMediaModelsByRoute(models: List<MediaModelCapability>): List<MediaModelRouteGroup> {
    val buckets = LinkedHashMap<MediaRouteKind, MutableList<MediaModelCapability>>()
    for (model in models) {
        val kind = mediaModelRouteKind(model)
        buckets.getOrPut(kind) { mutableListOf() }.add(model)
    }
    return MEDIA_ROUTE_ORDER.mapNotNull { kind ->
        val list = buckets[kind]
        if (list.isNullOrEmpty()) null else MediaModelRouteGroup(kind, list)
    }
}

fun defaultMediaModel(
    capabilities: MediaCapabilitiesResponse?,
    operation: MediaOperation,
): MediaModelCapability? = filterConfiguredMediaModels(capabilities, operation).firstOrNull()

fun mediaStudioOperation(mode: MediaStudioMode): MediaOperation = when (mode) {
    MediaStudioMode.VIDEO -> MediaOperation.GENERATE_VIDEO
    MediaStudioMode.EDIT -> MediaOperation.EDIT_IMAGE
    MediaStudioMode.IMAGE -> MediaOperation.GENERATE_IMAGE
}

fun resolveMediaStudioModel(
    capabilities: MediaCapabilitiesResponse?,
    draft: MediaStudioDraft,
): MediaModelCapability? {
    val operation = mediaStudioOperation(draft.mode)
    val configured = filterConfiguredMediaModels(capabilities, operation)
    val modelId = draft.modelId ?: return defaultMediaModel(capabilities, operation)
    val provider = draft.provider
    if (!provider.isNullOrEmpty()) {
        return configured.firstOrNull { it.provider == provider && it.modelId == modelId }
    }
    val matches = configured.filter { it.modelId == modelId }
    return if (matches.size == 1) matches.first() else null
}

fun mediaStudioRatios(model: MediaModelCapability?, preferred: List<String> = MEDIA_STUDIO_RATIOS): List<String> {
    if (model == null) return preferred.toList()
    val accepted = model.aspectRatios.toSet()
    val ordered = preferred.filter { it in accepted }.toMutableList()
    for (ratio in model.aspectRatios) {
        if (ratio !in ordered) ordered.add(ratio)
    }
    return ordered
}

fun withMediaStudioMode(draft: MediaStudioDraft, mode: MediaStudioMode): MediaStudioDraft {
    if (draft.mode == mode) return draft
    return draft.copy(
        mode = mode,
        provider = null,
        modelId = null,
        resolution = null,
        durationSeconds = null,
        maskPath = if (mode == MediaStudioMode.EDIT) draft.maskPath else null,
    )
}

fun mediaStudioDraftFromItem(
    draft: MediaStudioDraft,
    item: MediaLibraryItem,
    intent: MediaStudioItemIntent,
): MediaStudioDraft {
    val reference = MediaStudioReference(
        path = item.inputPath,
        previewUrl = item.thumbUrl ?: item.url,
        itemId = item.id,
    )
    if (intent == MediaStudioItemIntent.EDIT) {
        return draft.copy(
            mode = MediaStudioMode.EDIT,
            provider = null,
            modelId = null,
            references = listOf(reference),
            maskPath = null,
            prompt = "",
        )
    }
    if (intent == MediaStudioItemIntent.REFERENCE) {
        if (item.kind != MediaKind.IMAGE || draft.references.any { it.path == reference.path }) return draft
        return draft.copy(references = draft.references + reference)
    }
    val mode = when {
        item.kind == MediaKind.VIDEO -> MediaStudioMode.VIDEO
        item.operation == MediaOperation.EDIT_IMAGE -> MediaStudioMode.EDIT
        else -> MediaStudioMode.IMAGE
    }
    return draft.copy(
        mode = mode,
        prompt = item.prompt,
        provider = item.provider.ifBlank { null },
        modelId = item.model,
        aspectRatio = item.aspectRatio ?: draft.aspectRatio,
        references = if (mode == MediaStudioMode.EDIT) draft.references else emptyList(),
    )
}

fun isSunsetMediaModel(model: String?): Boolean {
    val lower = model?.trim()?.lowercase() ?: return false
    return SUNSET_MODEL_PREFIXES.any { lower.startsWith(it) }
}

fun validateMediaOutputPath(outputPath: String?): MediaValidationIssue? {
    val trimmed = outputPath?.trim()
    if (trimmed.isNullOrEmpty()) return null
    if (trimmed.any { it.code < 0x20 || it.code == 0x7f }) {
        return MediaValidationIssue("invalid_output_path", "outputPath", "Output path cannot contain control characters.")
    }
    if (trimmed.split('/', '\\').any { it == ".." }) {
        return MediaValidationIssue("invalid_output_path", "outputPath", "Output path cannot traverse parent directories ('..').")
    }
    return null
}

fun validateMediaImageRequest(
    prompt: String,
    model: String,
    referenceCount: Int,
    outputFormat: String? = null,
    outputPath: String? = null,
    transparentBackground: Boolean = false,
    capability: MediaModelCapability? = null,
): List<MediaValidationIssue> {
    val issues = mutableListOf<MediaValidationIssue>()
    if (prompt.trim().isEmpty()) {
        issues += MediaValidationIssue("empty_prompt", "prompt", "Enter a prompt to generate an image.")
    }
    if (isSunsetMediaModel(model)) {
        issues += MediaValidationIssue("sunset_model", "model", "That model has been retired by its provider.")
    }
    val fmt = outputFormat?.trim()?.lowercase()
    if (transparentBackground && (fmt == "jpeg" || fmt == "jpg")) {
        issues += MediaValidationIssue("transparent_jpeg_conflict", "outputFormat", "Transparent backgrounds require PNG or WebP output.")
    }
    if (capability != null && referenceCount > capability.maxReferenceImages) {
        issues += MediaValidationIssue(
            "too_many_references",
            "referenceImages",
            "This model accepts at most ${capability.maxReferenceImages} reference images.",
        )
    }
    validateMediaOutputPath(outputPath)?.let { issues += it }
    return issues
}

fun validateMediaVideoRequest(
    args: MediaGenerateVideoArgs,
    capability: MediaModelCapability? = null,
): List<MediaValidationIssue> {
    val issues = mutableListOf<MediaValidationIssue>()
    if (args.prompt.trim().isEmpty()) {
        issues += MediaValidationIssue("empty_prompt", "prompt", "Enter a prompt to generate a video.")
    }
    if (isSunsetMediaModel(args.model)) {
        issues += MediaValidationIssue(
            "sunset_model",
            "model",
            "OpenAI Sora video API is retired. Choose xAI Grok Imagine Video or Google Veo / Gemini Omni.",
        )
    }
    val refs = args.referenceImages.size
    if (capability != null && refs > capability.maxReferenceImages) {
        issues += MediaValidationIssue(
            "too_many_references",
            "referenceImages",
            "This model accepts at most ${capability.maxReferenceImages} reference images.",
        )
    }
    if (
        refs > 0 &&
        capability?.r2vMaxResolution?.equals("720p", ignoreCase = true) == true &&
        args.resolution?.equals("1080p", ignoreCase = true) == true
    ) {
        issues += MediaValidationIssue("r2v_resolution_cap", "resolution", "Reference-to-video on this model is capped at 720p.")
    }
    if (args.keyframes.isNotEmpty()) {
        val duration = args.durationSeconds ?: 8
        val seenSlots = mutableSetOf<Int>()
        for (kf in args.keyframes) {
            if (!kf.timestampSeconds.isFinite() || kf.timestampSeconds < 0.0 || kf.timestampSeconds > duration.toDouble()) {
                issues += MediaValidationIssue("keyframe_out_of_range", "keyframes", "Keyframe at ${kf.timestampSeconds}s is outside 0-${duration}s.")
                continue
            }
            val slot = (kf.timestampSeconds * 3.0).roundToInt()
            if (!seenSlots.add(slot)) {
                issues += MediaValidationIssue("keyframe_grid_collision", "keyframes", "Keyframes must be separated by at least 1/3 second.")
            }
        }
    }
    validateMediaOutputPath(args.outputPath)?.let { issues += it }
    return issues
}

fun buildMediaStudioRequest(draft: MediaStudioDraft, model: MediaModelCapability?): MediaStudioBuildResult {
    if (model == null) {
        return MediaStudioBuildResult.Error("no_model", "model", "No model is available.")
    }
    val prompt = draft.prompt.trim()
    val provider = model.provider.takeIf { it in KNOWN_PROVIDERS }
    val ratio = draft.aspectRatio?.takeIf { it in model.aspectRatios }
    val resolution = draft.resolution?.takeIf { it in model.resolutions }
    val refs = draft.references.map { it.path }

    if (draft.mode == MediaStudioMode.VIDEO) {
        val duration = draft.durationSeconds?.takeIf { it in model.durationsSeconds } ?: model.durationsSeconds.firstOrNull()
        val first = refs.firstOrNull()
        val useFirstFrame = model.supportsFirstFrame && first != null
        val referenceImages = if (useFirstFrame) refs.drop(1) else refs
        val args = MediaGenerateVideoArgs(
            prompt = prompt,
            model = model.modelId,
            provider = provider,
            imagePath = if (useFirstFrame) first else null,
            referenceImages = referenceImages,
            durationSeconds = duration,
            aspectRatio = ratio,
            resolution = resolution,
            audio = if (model.supportsAudio) draft.audio else null,
        )
        validateMediaVideoRequest(args, model).firstOrNull()?.let {
            return MediaStudioBuildResult.Error(it.code, it.field, it.message)
        }
        return MediaStudioBuildResult.Ok(MediaStudioGenerateRequest.GenerateVideo(args), count = 1)
    }

    if (draft.mode == MediaStudioMode.EDIT && refs.isEmpty()) {
        return MediaStudioBuildResult.Error("needs_source", "referenceImages", "Pick an image to edit.")
    }
    val issue = validateMediaImageRequest(prompt = prompt, model = model.modelId, referenceCount = refs.size, capability = model).firstOrNull()
    if (issue != null) {
        return MediaStudioBuildResult.Error(issue.code, issue.field, issue.message)
    }
    val count = draft.count.coerceIn(1, MEDIA_STUDIO_MAX_COUNT)
    return if (draft.mode == MediaStudioMode.EDIT) {
        val args = MediaEditImageArgs(
            prompt = prompt,
            model = model.modelId,
            provider = provider,
            referenceImages = refs,
            aspectRatio = ratio,
            resolution = resolution,
            maskPath = draft.maskPath?.takeIf { model.supportsMask },
        )
        MediaStudioBuildResult.Ok(MediaStudioGenerateRequest.EditImage(args), count = count)
    } else {
        val args = MediaGenerateImageArgs(
            prompt = prompt,
            model = model.modelId,
            provider = provider,
            referenceImages = refs,
            aspectRatio = ratio,
            resolution = resolution,
        )
        MediaStudioBuildResult.Ok(MediaStudioGenerateRequest.GenerateImage(args), count = count)
    }
}

fun formatMobileProviderName(provider: String?, capabilities: MediaCapabilitiesResponse? = null): String {
    val raw = provider?.trim().orEmpty()
    if (raw.isEmpty()) return ""
    capabilities?.providers?.firstOrNull { it.provider == raw }?.displayName?.takeIf { it.isNotBlank() }?.let { return it }
    return PROVIDER_DISPLAY_NAMES[raw.lowercase()] ?: raw
}

fun formatMobileModelDisplayName(
    provider: String?,
    modelId: String?,
    capabilities: MediaCapabilitiesResponse? = null,
): String {
    val rawModel = modelId?.trim().orEmpty()
    val rawProvider = provider?.trim().orEmpty()
    if (rawModel.isNotEmpty() && capabilities != null) {
        capabilities.models.firstOrNull {
            it.modelId == rawModel && (rawProvider.isEmpty() || it.provider == rawProvider)
        }?.displayName?.takeIf { it.isNotBlank() }?.let { return it }
        capabilities.models.firstOrNull { it.modelId == rawModel }?.displayName?.takeIf { it.isNotBlank() }?.let { return it }
    }
    return rawModel
}

fun formatMobileMediaModelLabel(
    provider: String?,
    modelId: String?,
    capabilities: MediaCapabilitiesResponse? = null,
): String {
    val providerName = formatMobileProviderName(provider, capabilities)
    val modelName = formatMobileModelDisplayName(provider, modelId, capabilities)
    if (providerName.isNotEmpty() && modelName.isNotEmpty() && modelName.contains(providerName, ignoreCase = true)) {
        return modelName
    }
    return when {
        providerName.isNotEmpty() && modelName.isNotEmpty() -> "$providerName · $modelName"
        modelName.isNotEmpty() -> modelName
        else -> providerName
    }
}

fun formatMobileRatioDescriptor(ratio: String?): String? = when (ratio?.trim()) {
    "1:1" -> "Square"
    "16:9" -> "Widescreen"
    "9:16" -> "Vertical"
    "4:3" -> "Classic"
    "3:4", "2:3", "4:5" -> "Portrait"
    "3:2", "5:4" -> "Landscape"
    "21:9" -> "Cinema"
    else -> null
}

fun sanitizeMobileMediaError(raw: String?, fallback: String): String {
    val text = raw?.trim().orEmpty()
    if (text.isEmpty()) return fallback
    val lower = text.lowercase()
    if (
        "rate_limit" in lower ||
        "rate limit" in lower ||
        "too many requests" in lower ||
        HTTP_429_REGEX.containsMatchIn(lower)
    ) {
        return "Too many requests. Please wait a moment and try again."
    }
    if (
        RAW_ENV_SECRET.containsMatchIn(text) ||
        "unauthorized" in lower ||
        "invalid_api_key" in lower ||
        "invalid api key" in lower ||
        "authentication" in lower ||
        HTTP_401_403_REGEX.containsMatchIn(lower)
    ) {
        return "Authentication failed. Check your provider account or API key."
    }
    if (
        "econnrefused" in lower ||
        "failed to fetch" in lower ||
        "networkerror" in lower ||
        "enotfound" in lower ||
        "socket hang up" in lower
    ) {
        return "Could not reach the host. Check your connection and try again."
    }
    if (
        "content_policy" in lower ||
        "safety" in lower ||
        "moderation" in lower ||
        "policy_violation" in lower
    ) {
        return "The request was blocked by safety filters. Try adjusting your prompt."
    }
    if ("timed out" in lower || "timeout" in lower || "etimedout" in lower) {
        return "The request timed out. Please try again."
    }
    if (RAW_JSON_OR_STACK.containsMatchIn(text) || RAW_CODE_TOKEN.matches(text)) {
        return fallback
    }
    return if (text.length > 220) "${text.take(217)}…" else text
}

/** Port of `mediaRatioGlyphSize` (`apps/mobile/src/features/media-gen/mediaRatioGlyph.tsx:3`). */
fun mediaRatioGlyphSize(ratio: String, size: Float = 20f): Pair<Float, Float> {
    val parts = ratio.split(":")
    val w = parts.getOrNull(0)?.toFloatOrNull()
    val h = parts.getOrNull(1)?.toFloatOrNull()
    if (w == null || h == null || !w.isFinite() || !h.isFinite() || w <= 0f || h <= 0f) {
        return size to size
    }
    val maxDim = max(w, h)
    return max(3f, size * w / maxDim) to max(3f, size * h / maxDim)
}

/** Port of `clampZoomOffset` (`apps/mobile/src/features/media-gen/MobileMediaViewer.tsx:41`). */
fun clampZoomOffset(offset: Float, scale: Float, extent: Float): Float {
    val limit = max(0f, (extent * (scale - 1f)) / 2f)
    return min(limit, max(-limit, offset))
}
