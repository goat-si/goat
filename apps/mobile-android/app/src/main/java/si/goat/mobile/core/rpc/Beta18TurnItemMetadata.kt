package si.goat.mobile.core.rpc

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectWave19RoutingAndDeliveryUniFfi
import si.goat.mobile.core.media.MediaKind
import si.goat.mobile.core.media.MediaOperation
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import java.util.Locale

internal data class ToolOutputLink(
    val uri: String,
    val name: String,
)

internal data class ToolOutputImageRef(
    val index: Int,
    val attachmentId: String? = null,
    val mimeType: String? = null,
    val label: String = "Image ${index + 1}",
)

internal data class TurnItemDetailMeta(
    val itemId: String,
    val itemType: String,
    val outputOmitted: Boolean = false,
    val hasSummarizedInput: Boolean = false,
    val outputImages: List<ToolOutputImageRef> = emptyList(),
    val outputLinks: List<ToolOutputLink> = emptyList(),
    val attachments: List<ComposerAttachment> = emptyList(),
    val screenCellReceipts: List<String> = emptyList(),
    val screenCellError: String? = null,
    val screenRun: ScreenRunMeta? = null,
    /** The call opened an image file, so its image belongs in the feed. */
    val viewsImage: Boolean = false,
    /** Workspace images the host names in place of a copy (image_omitted with viewedImagePath, tool_images.rs:176-188). */
    val viewedImagePaths: List<String> = emptyList(),
    /** The image file the call itself named, for an agent that answers a read with text only. */
    val namedImagePath: String? = null,
    /** The full output was read and holds no image, so a row that comes back does not ask again. */
    val outputHasNoImages: Boolean = false,
) {
    val shownImagePath: String? get() = viewedImagePaths.firstOrNull() ?: namedImagePath

    val needsLazyFetch: Boolean
        get() = outputOmitted || hasSummarizedInput

    val hasRichContent: Boolean
        get() = outputImages.isNotEmpty() || outputLinks.isNotEmpty() || attachments.isNotEmpty() ||
            screenCellReceipts.isNotEmpty() || !screenCellError.isNullOrBlank() || viewedImagePaths.isNotEmpty()
}

internal data class TurnThreadCreatedTarget(
    val itemId: String,
    val runId: String?,
    val targetThreadId: String,
    val targetRunId: String? = null,
    val targetProviderInstanceId: String? = null,
    val targetModel: String? = null,
    val targetMachineNodeId: String? = null,
    val targetMachineName: String? = null,
    val targetPeerNodeId: String? = null,
    val title: String? = null,
)

internal data class DeferredTurnRange(
    val runId: String,
    val fromSeq: Long,
    val toSeq: Long,
    val omittedItems: Int = 0,
    val durationMs: Long? = null,
)

internal data class ErrorRowMeta(
    val itemId: String,
    val title: String,
    val message: String?,
    val errorLog: String?,
    val timeLabel: String?,
    val usageLimit: Boolean,
)

/**
 * Bounded thread-safe metadata side-table populated by [LiveGoatCoreClientItemParser] and
 * [LiveGoatCoreClientFeedParser] for Beta .18 rich turn-item fields (`outputOmitted`, summarized
 * `input`, `thread_created` targets, turn checkpoints, `foldedTurns` seq ranges, `screen_cell`
 * attachments/receipts, and `error` row message/time metadata).
 */
internal object TurnItemRichMetadataStore {
    private const val MAX_ITEMS = 512
    private const val MAX_RUNS = 256

    private val lock = Any()
    private val _revisionFlow = MutableStateFlow(0L)
    val revisionFlow: StateFlow<Long> = _revisionFlow.asStateFlow()
    private val itemDetails = LinkedHashMap<String, TurnItemDetailMeta>()
    private val threadCreatedByItemId = LinkedHashMap<String, TurnThreadCreatedTarget>()
    private val threadCreatedByRunId = LinkedHashMap<String, List<TurnThreadCreatedTarget>>()
    private val checkpointByRunId = LinkedHashMap<String, ThreadFeedCheckpoint>()
    private val foldedRangeByRunId = LinkedHashMap<String, DeferredTurnRange>()
    private val errorMetaByItemId = LinkedHashMap<String, ErrorRowMeta>()
    private val mediaGenByItemId = LinkedHashMap<String, MediaGenCardData>()

    private fun bumpRevision() {
        _revisionFlow.value = _revisionFlow.value + 1L
    }

    private fun <K, V> putBounded(map: LinkedHashMap<K, V>, key: K, value: V, maxSize: Int) {
        map.remove(key)
        map[key] = value
        while (map.size > maxSize) {
            val eldest = map.keys.firstOrNull() ?: break
            map.remove(eldest)
        }
    }

    private fun normalizeItemId(rawId: String): String =
        rawId.removePrefix("error:").removePrefix("work-row:").removeSuffix(":tool").removeSuffix(":diff")

    fun recordItemDetail(meta: TurnItemDetailMeta) = synchronized(lock) {
        // A replayed item leaves its output out again; the images read from it earlier stay known.
        val viewed = meta.viewedImagePaths.ifEmpty { itemDetails[meta.itemId]?.viewedImagePaths.orEmpty() }
        putBounded(itemDetails, meta.itemId, meta.copy(viewedImagePaths = viewed), MAX_ITEMS)
        bumpRevision()
    }

    /** What the full output of [rawId], read after the feed item, says about images: viewed [paths], or [none] at all. */
    fun recordViewedImages(rawId: String, paths: List<String>, none: Boolean) = synchronized(lock) {
        val meta = itemDetails[rawId] ?: itemDetails[normalizeItemId(rawId)] ?: return@synchronized
        val updated = meta.copy(viewedImagePaths = paths.ifEmpty { meta.viewedImagePaths }, outputHasNoImages = none)
        if (updated == meta) return@synchronized
        itemDetails[meta.itemId] = updated
        bumpRevision()
    }

    fun itemDetail(rawId: String): TurnItemDetailMeta? = synchronized(lock) {
        itemDetails[rawId] ?: itemDetails[normalizeItemId(rawId)]
    }

    fun needsLazyFetch(rawId: String): Boolean = itemDetail(rawId)?.needsLazyFetch == true

    fun canExpand(rawId: String): Boolean {
        val meta = itemDetail(rawId) ?: return false
        return meta.needsLazyFetch || meta.hasRichContent
    }

    fun attachmentsForItem(rawId: String): List<ComposerAttachment> =
        itemDetail(rawId)?.attachments.orEmpty()

    fun linksForItem(rawId: String): List<ToolOutputLink> =
        itemDetail(rawId)?.outputLinks.orEmpty()

    fun recordThreadCreated(target: TurnThreadCreatedTarget) = synchronized(lock) {
        putBounded(threadCreatedByItemId, target.itemId, target, MAX_ITEMS)
        val rid = target.runId?.takeIf { it.isNotBlank() }
        if (rid != null) {
            val current = threadCreatedByRunId[rid].orEmpty()
            val deduped = current.filterNot {
                it.targetThreadId == target.targetThreadId && it.targetMachineNodeId == target.targetMachineNodeId
            } + target
            putBounded(threadCreatedByRunId, rid, deduped, MAX_RUNS)
        }
        bumpRevision()
    }

    fun threadCreatedForItem(rawId: String): TurnThreadCreatedTarget? = synchronized(lock) {
        threadCreatedByItemId[rawId] ?: threadCreatedByItemId[normalizeItemId(rawId)]
    }

    fun threadCreatedForRun(runId: String?): List<TurnThreadCreatedTarget> {
        val clean = runId?.trim()?.takeIf { it.isNotEmpty() } ?: return emptyList()
        return synchronized(lock) { threadCreatedByRunId[clean].orEmpty() }
    }

    fun recordCheckpoint(checkpoint: ThreadFeedCheckpoint) = synchronized(lock) {
        if (checkpoint.runId.isBlank()) return@synchronized
        putBounded(checkpointByRunId, checkpoint.runId, checkpoint, MAX_RUNS)
        bumpRevision()
    }

    fun checkpointForRun(runId: String?): ThreadFeedCheckpoint? {
        val clean = runId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        return synchronized(lock) { checkpointByRunId[clean] }
    }

    fun recordFoldedTurnRange(range: DeferredTurnRange) = synchronized(lock) {
        if (range.runId.isBlank() || range.toSeq < range.fromSeq || range.fromSeq <= 0L) return@synchronized
        putBounded(foldedRangeByRunId, range.runId, range, MAX_RUNS)
        bumpRevision()
    }

    fun foldedTurnRange(runId: String?): DeferredTurnRange? {
        val clean = runId?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        return synchronized(lock) { foldedRangeByRunId[clean] }
    }

    fun recordErrorMeta(meta: ErrorRowMeta) = synchronized(lock) {
        putBounded(errorMetaByItemId, meta.itemId, meta, MAX_ITEMS)
        bumpRevision()
    }

    fun errorMeta(rawId: String): ErrorRowMeta? = synchronized(lock) {
        errorMetaByItemId[rawId] ?: errorMetaByItemId[normalizeItemId(rawId)]
    }

    fun recordMediaGen(data: MediaGenCardData) = synchronized(lock) {
        if (mediaGenByItemId[data.itemId] == data) return@synchronized
        putBounded(mediaGenByItemId, data.itemId, data, MAX_ITEMS)
        bumpRevision()
    }

    fun mediaGenForItem(rawId: String): MediaGenCardData? = synchronized(lock) {
        mediaGenByItemId[rawId] ?: mediaGenByItemId[normalizeItemId(rawId)]
    }

    fun clearForTests() = synchronized(lock) {
        itemDetails.clear()
        threadCreatedByItemId.clear()
        threadCreatedByRunId.clear()
        checkpointByRunId.clear()
        foldedRangeByRunId.clear()
        errorMetaByItemId.clear()
        mediaGenByItemId.clear()
        bumpRevision()
    }
}

/** What a screen step works on (RN screenCellPresentation.ts targetKind). */
internal enum class ScreenStepSurface { BROWSER, APP, DESKTOP, PHONE }

/** What a screen step is doing, in the host's fixed vocabulary (web surfaceActivityChips.ts). */
internal enum class ScreenStepActivity {
    CLAIMING_CONTROL, CLICKING, FILLING, FOCUSING, NAVIGATING, OBSERVING, OPENING_APP, PRESSING_KEY,
    READING, RELOADING, SCROLLING, SWIPING, TAPPING, TYPING, WAITING,
}

/** One ScreenTargetLabel of the host (crates/goat2-contracts/src/tool_output_meta.rs). */
internal data class ScreenRunTarget(
    val surface: ScreenStepSurface,
    val label: String,
    val bundleId: String? = null,
    val tabId: String? = null,
    val iconHash: String? = null,
)

/** The safe facts the host keeps about a goat_screen_run call: ScreenRunMeta of the contracts. */
internal data class ScreenRunMeta(
    val targets: List<ScreenRunTarget> = emptyList(),
    val surface: ScreenStepSurface? = null,
    val activity: ScreenStepActivity? = null,
    val title: String? = null,
    val running: Boolean = false,
) {
    /** The newest target names the row. */
    val primaryTarget: ScreenRunTarget? get() = targets.lastOrNull()
}

/** Port of RN parseScreenCellEntry (apps/mobile/src/features/threads/screenCellPresentation.ts:488-585). */
internal object ScreenRunParser {
    private const val MAX_TARGETS = 4
    private const val MAX_LABEL_CHARS = 60
    private const val MAX_TITLE_CHARS = 120
    private const val HOST_TOOL = "goat_screen_run"
    private val ICON_HASH_RE = Regex("^[0-9a-f]{64}$")
    private val RUNNING_STATUSES = setOf("running", "in_progress", "pending", "waiting")
    private val TOKEN_SEPARATORS = setOf('_', '-', ' ')

    /** The names providers give the host's screen tool: goat_screen_run, mcp__goat__goat_screen_run, goat.screen.run. */
    fun isScreenTool(name: String): Boolean {
        val tool = name.trim().lowercase(Locale.ROOT).replace("screen.run", "screen_run")
        return tool == "screen_run" || tool.endsWith(HOST_TOOL) || (tool.startsWith("goat") && tool.endsWith("screen_run") && ' ' !in tool)
    }

    /** Null when the item is not a screen step. A step that has just started carries no metadata yet. */
    fun parse(item: JSONObject, toolName: String): ScreenRunMeta? {
        val output = item.optJSONObject("output")?.let { it.optJSONObject("structuredContent") ?: it }
        val meta = item.optJSONObject("outputMeta") ?: item.optJSONObject("output_meta")
        val run = meta?.optJSONObject("screenRun") ?: output?.optJSONObject("screenRun")
        if (run == null && !isScreenTool(toolName)) return null
        val input = item.optJSONObject("input")?.let { it.optJSONObject("arguments") ?: it }
        return build(run, input, item.text("status"))
    }

    /** A finished screen_cell item: a fixed action and the browser engine it used. */
    fun parseCell(item: JSONObject): ScreenRunMeta = build(item, null, item.text("cellStatus") ?: item.text("cell_status"))

    private fun build(run: JSONObject?, input: JSONObject?, itemStatus: String?): ScreenRunMeta {
        val calls = run?.optJSONArray("calls").objects()
        val targets = run?.optJSONArray("targets").objects().mapNotNull(::target)
            .ifEmpty { calls.mapNotNull { it.optJSONObject("subject")?.let(::target) }.distinct() }
            .takeLast(MAX_TARGETS)
        val action = run.text("action") ?: input.text("action")
        val surface = targets.lastOrNull()?.surface ?: engineSurface(run.text("engine") ?: input.text("engine"))
            ?: ScreenStepSurface.APP.takeIf { action == "launch" }
        val steps = run?.optJSONArray("steps")
        val tokens = calls.asReversed().flatMap { listOfNotNull(it.text("method"), it.text("verb")) } +
            (0 until (steps?.length() ?: 0)).reversed().mapNotNull { steps?.optString(it) } + listOfNotNull(action)
        return ScreenRunMeta(
            targets = targets,
            surface = surface,
            activity = tokens.firstNotNullOfOrNull { activity(it, surface) },
            title = (run.text("title") ?: input.text("title"))?.let { clean(it, MAX_TITLE_CHARS) },
            running = (run.text("status") ?: itemStatus)?.lowercase(Locale.ROOT) in RUNNING_STATUSES,
        )
    }

    private fun target(json: JSONObject): ScreenRunTarget? {
        val surface = when (json.text("kind")?.lowercase(Locale.ROOT)) {
            "tab" -> ScreenStepSurface.BROWSER
            "app" -> ScreenStepSurface.APP
            "phone" -> ScreenStepSurface.PHONE
            else -> return null
        }
        val label = json.text("label")?.let { clean(it, MAX_LABEL_CHARS) } ?: return null
        return ScreenRunTarget(surface, label, json.text("bundleId"), json.text("tabId"), json.text("iconHash")?.takeIf(ICON_HASH_RE::matches))
    }

    private fun clean(raw: String, maxChars: Int): String? {
        val line = buildString { raw.forEach { append(if (it.isISOControl()) ' ' else it) } }.trim()
        return if (line.length <= maxChars) line.ifEmpty { null } else line.take(maxChars - 1).trimEnd() + "\u2026"
    }

    private fun engineSurface(engine: String?): ScreenStepSurface? = when (engine?.lowercase(Locale.ROOT)) {
        "aside", "ego", "builtin", "browser", "chromium" -> ScreenStepSurface.BROWSER
        "desktop", "native", "os" -> ScreenStepSurface.DESKTOP
        "safari", "chrome", "firefox", "arc" -> ScreenStepSurface.APP
        else -> null
    }

    private fun activity(token: String, surface: ScreenStepSurface?): ScreenStepActivity? =
        when (token.lowercase(Locale.ROOT).filterNot { it in TOKEN_SEPARATORS }) {
            "opentab", "navigatetab", "navigate", "open", "backtab", "forwardtab", "back", "forward" -> ScreenStepActivity.NAVIGATING
            "readpage", "tabstatus", "tablogs", "tabnetwork", "tabanalyze", "fetchtab", "fetch" -> ScreenStepActivity.READING
            "reloadtab", "reload" -> ScreenStepActivity.RELOADING
            "click", "rightclick", "hover", "drag", "select", "invokemenu", "menu" -> ScreenStepActivity.CLICKING
            "typetext", "type", "setvalue", "phonetype" -> ScreenStepActivity.TYPING
            "tabfillsecret", "tabfilllogin", "tabfillcard", "tabfillonetimecode", "fillsecret", "phonefillsecret" -> ScreenStepActivity.FILLING
            "scroll" -> ScreenStepActivity.SCROLLING
            "launchapp", "launch", "phoneopenapp", "openapp" -> ScreenStepActivity.OPENING_APP
            "bringtofront", "focus" -> ScreenStepActivity.FOCUSING
            "presskey", "phonepress", "phonepresskey", "press" -> ScreenStepActivity.PRESSING_KEY
            "phonetap", "tap" -> ScreenStepActivity.TAPPING
            "phoneswipe", "swipe" -> ScreenStepActivity.SWIPING
            "waitfor", "phonewaitfor", "phonewaitgone", "phonewaitstable", "phonewaitauth" -> ScreenStepActivity.WAITING
            "phoneclaimcontrol", "claimcontrol" -> ScreenStepActivity.CLAIMING_CONTROL
            "observe", "screenshot", "verifystate", "getwindowstate", "getaccessibilitytree", "listapps", "listwindows", "listtabs",
            "phoneobserve", "phonedescribe", "phonebind",
            -> if (surface == ScreenStepSurface.BROWSER) ScreenStepActivity.READING else ScreenStepActivity.OBSERVING
            "input" -> if (surface == ScreenStepSurface.PHONE) ScreenStepActivity.TAPPING else ScreenStepActivity.CLICKING
            else -> null
        }

    private fun JSONArray?.objects(): List<JSONObject> =
        if (this == null) emptyList() else (0 until length()).mapNotNull { optJSONObject(it) }

    private fun JSONObject?.text(key: String): String? =
        (this?.opt(key) as? String)?.trim()?.ifEmpty { null }
}

internal enum class MediaGenCardStatus { RUNNING, COMPLETED, FAILED, INTERRUPTED }

/** RN `MediaGenCardData` (`packages/goat2-client/src/mediaGen.ts:73-97`). */
internal data class MediaGenCardData(
    val itemId: String,
    val kind: MediaKind,
    val operation: MediaOperation,
    val status: MediaGenCardStatus,
    val provider: String? = null,
    val model: String? = null,
    val attachmentId: String? = null,
    val savedPath: String? = null,
    val mimeType: String = "image/png",
    val width: Int? = null,
    val height: Int? = null,
    val durationMs: Long? = null,
    val prompt: String? = null,
    val aspectRatio: String? = null,
    val referenceCount: Int = 0,
    val keyframeCount: Int = 0,
    val hasAudio: Boolean = false,
    val transparentBackground: Boolean = false,
    val errorMessage: String? = null,
)

/**
 * Reads the media card of a `dynamic_tool` item: the host's compact `outputMeta.mediaGen`
 * (`crates/goat2-contracts/src/tool_output.rs:294-329`), else the tool's own input and output. Port of RN
 * `extractMediaGenCardData` (`packages/goat2-client/src/mediaGen.ts:265-357`).
 */
internal object MediaGenItemParser {
    private const val MAX_ERROR_CHARS = 240
    private val IMAGE_TOOLS = setOf(
        "media.generate_image", "media.edit_image", "generate_image", "edit_image", "generate_image_tool_call",
        "image_gen", "image_gen.imagegen", "image_edit", "generateimage", "image_generator", "image-generator",
        "media_generate_image", "media_edit_image", "media.generate.image", "media.edit.image",
    )
    private val VIDEO_TOOLS = setOf(
        "media.generate_video", "generate_video", "generate_video_tool_call", "image_to_video", "reference_to_video",
        "generatevideo", "generatevideotoolcall", "video_gen", "video_edit", "video_extend",
        "media_generate_video", "media.generate.video",
    )
    private val TOOL_SUFFIXES = listOf(".generate_image", ".edit_image", ".generate_video")
    private val MEDIA_FILE_RE = Regex("^\\S.*\\.(?:png|jpe?g|webp|gif|mp4|webm|mov)$", RegexOption.IGNORE_CASE)

    private fun normalizeToolName(name: String): String {
        val trimmed = name.trim().lowercase(Locale.US)
        return if (trimmed.startsWith("mcp__goat__")) trimmed.removePrefix("mcp__goat__").replace('_', '.') else trimmed
    }

    fun isMediaGenToolName(name: String): Boolean {
        val tool = normalizeToolName(name)
        return tool in IMAGE_TOOLS || tool in VIDEO_TOOLS || TOOL_SUFFIXES.any(tool::endsWith)
    }

    fun parse(item: JSONObject, itemId: String, toolName: String, outputImageAttachmentId: String? = null): MediaGenCardData? {
        val outputMeta = item.optJSONObject("outputMeta") ?: item.optJSONObject("output_meta")
        val rawOutput = item.opt("output")
        val output = (rawOutput as? JSONObject)?.let { it.optJSONObject("structuredContent") ?: it }
        val meta = outputMeta?.optJSONObject("mediaGen") ?: output?.optJSONObject("mediaGen")
        if (meta == null && !isMediaGenToolName(toolName)) return null
        val input = item.optJSONObject("input")
        val tool = normalizeToolName(toolName)
        val kind = when (meta.text("kind")?.lowercase(Locale.US)) {
            "video" -> MediaKind.VIDEO
            null -> if (tool in VIDEO_TOOLS || "video" in tool) MediaKind.VIDEO else MediaKind.IMAGE
            else -> MediaKind.IMAGE
        }
        val operation = when (meta.text("operation")?.lowercase(Locale.US)) {
            "edit_image" -> MediaOperation.EDIT_IMAGE
            "generate_video" -> MediaOperation.GENERATE_VIDEO
            "generate_image" -> MediaOperation.GENERATE_IMAGE
            else -> when {
                kind == MediaKind.VIDEO -> MediaOperation.GENERATE_VIDEO
                meta == null && "edit" in tool -> MediaOperation.EDIT_IMAGE
                else -> MediaOperation.GENERATE_IMAGE
            }
        }
        val status = when ((meta.text("status") ?: item.text("status")).orEmpty().lowercase(Locale.US)) {
            "failed", "error" -> MediaGenCardStatus.FAILED
            "interrupted", "cancelled", "canceled" -> MediaGenCardStatus.INTERRUPTED
            "running", "in_progress", "pending", "queued" -> MediaGenCardStatus.RUNNING
            else -> MediaGenCardStatus.COMPLETED
        }
        val summaryPath = (item.text("toolSummary") ?: item.text("tool_summary"))
            ?.takeIf { '\n' !in it && MEDIA_FILE_RE.matches(it) }
        val errorMessage = if (status != MediaGenCardStatus.FAILED) null else {
            output.text("error", "message", "reason")
                ?: (rawOutput as? String)?.trim()?.take(MAX_ERROR_CHARS)?.takeIf { it.isNotEmpty() }
        }
        return MediaGenCardData(
            itemId = itemId,
            kind = kind,
            operation = operation,
            status = status,
            provider = meta.text("provider") ?: output.text("provider") ?: input.text("provider") ?: providerOf(toolName),
            model = meta.text("model") ?: output.text("model") ?: input.text("model"),
            attachmentId = meta.text("attachmentId") ?: output.text("attachmentId", "attachment_id") ?: outputImageAttachmentId,
            savedPath = meta.text("savedPath")
                ?: output.text("savedPath", "saved_path", "filePath", "file_path", "outputPath", "output_path")
                ?: input.text("outputPath", "output_path", "filePath", "file_path")
                ?: summaryPath,
            mimeType = meta.text("mimeType") ?: output.text("mimeType", "mime_type")
                ?: if (kind == MediaKind.VIDEO) "video/mp4" else "image/png",
            width = (meta.number("width") ?: output.number("width"))?.toInt(),
            height = (meta.number("height") ?: output.number("height"))?.toInt(),
            durationMs = (meta.number("durationMs") ?: output.number("durationMs", "duration_ms"))?.toLong()
                ?: input.number("durationSeconds", "duration_seconds", "duration")?.let { (it * 1000).toLong() },
            prompt = meta.text("prompt") ?: output.text("prompt") ?: input.text("prompt", "description"),
            aspectRatio = meta.text("aspectRatio") ?: output.text("aspectRatio", "aspect_ratio")
                ?: input.text("aspectRatio", "aspect_ratio"),
            referenceCount = (meta.number("referenceCount") ?: output.number("referenceCount", "reference_count"))?.toInt()
                ?: input.arraySize("referenceImages", "reference_images", "referenceImagePaths", "reference_image_paths"),
            keyframeCount = (meta.number("keyframeCount") ?: output.number("keyframeCount", "keyframe_count"))?.toInt()
                ?: input.arraySize("keyframes"),
            hasAudio = output.flag("hasAudio", "has_audio") ?: input.flag("audio") ?: false,
            transparentBackground = output.flag("transparentBackground", "transparent_background")
                ?: input.flag("transparentBackground", "transparent_background") ?: false,
            errorMessage = errorMessage,
        )
    }

    private fun providerOf(toolName: String): String? = when (toolName.trim().lowercase(Locale.US)) {
        "generateimage", "generatevideo", "generatevideotoolcall" -> "cursor"
        "generate_image_tool_call", "generate_video_tool_call" -> "xai"
        "image-generator", "image_generator" -> "antigravity"
        else -> null
    }

    private fun JSONObject?.text(vararg keys: String): String? = this?.let { obj ->
        keys.firstNotNullOfOrNull { key -> (obj.opt(key) as? String)?.trim()?.takeIf { it.isNotEmpty() } }
    }

    private fun JSONObject?.number(vararg keys: String): Double? = this?.let { obj ->
        keys.firstNotNullOfOrNull { key -> (obj.opt(key) as? Number)?.toDouble()?.takeIf { it.isFinite() && it >= 0 } }
    }

    private fun JSONObject?.flag(vararg keys: String): Boolean? = this?.let { obj ->
        keys.firstNotNullOfOrNull { key -> obj.opt(key) as? Boolean }
    }

    private fun JSONObject?.arraySize(vararg keys: String): Int = this?.let { obj ->
        keys.firstNotNullOfOrNull { key -> (obj.opt(key) as? JSONArray)?.length() }
    } ?: 0
}

/** Which assistant replies are silent. Rust `is_suppressed_assistant_message` decides, and without the library none is. */
internal object Beta18NoReplySuppression {
    /** Replaces the Rust filter in JVM tests, where the native library is not linked. */
    @Volatile internal var rustFilterForTests: ((text: String, streaming: Boolean) -> Boolean?)? = null

    fun isSuppressedSettledAssistant(text: String): Boolean = isSuppressed(text, streaming = false)

    fun isSuppressedStreamingAssistant(text: String): Boolean = isSuppressed(text, streaming = true)

    private fun isSuppressed(text: String, streaming: Boolean): Boolean {
        val filter = rustFilterForTests ?: DirectWave19RoutingAndDeliveryUniFfi::isSuppressedAssistantMessage
        return filter(text, streaming) ?: false
    }
}
