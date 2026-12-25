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
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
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

/**
 * Assistant `NO_REPLY` / `[SILENT]` / leaked protocol suppression. Rust `is_suppressed_assistant_message`
 * (`crates/goat2-client-core/src/internal_delivery/assistant_sanitize.rs:548`) decides whenever the native library
 * is linked, for every caller. The Kotlin rules below run only in builds without it (`uniffiStub` JVM tests),
 * and still recognise placeholders through [MobileWireFfi.isNoReplySuppressed].
 */
internal object Beta18NoReplySuppression {
    private val PLAINTEXT_FENCE_INFOS = setOf("text", "txt", "plain", "plaintext", "markdown", "md")
    private val SILENT_EXACT_PREFIXES = listOf("nothing_to_do", "[nothing_to_do]", "no_report", "no_reply")
    private val NO_REPLY_PHRASE_PREFIXES = listOf(
        "no response", "no reply", "no final message", "no further response",
        "no response needed", "no reply needed", "응답 없음", "답변 없음",
    )
    private const val STREAM_HOLD_MAX_CHARS = 128
    private const val WRAP_CHARS = "()[]<>\"'*_.!…-—–。`~“”‘’"
    private const val TRAILING_PUNCT_CHARS = "()[]<>\"'*.!…-—–。`~“”‘’"
    private val STANDALONE_ROLE_RE = Regex("^(?:user|assistant|model|system)$", RegexOption.IGNORE_CASE)
    private val INTERNAL_TAIL_LINE_RE = Regex(
        "^(?:(?:user|assistant|model|system)$|<USER_REQUEST\\b|</USER_REQUEST>|<ADDITIONAL_METADATA\\b|</ADDITIONAL_METADATA>|<remote_reports\\b|</remote_reports>|\\[GOAT watchdog:|\\[GOAT work ledger:|\\[GOAT work queue\\]|\\[GOAT runtime note:|\\[GOAT: (?:the agent in GOAT thread|this message came through GOAT's tools))",
        RegexOption.IGNORE_CASE,
    )
    private val STREAM_INTERNAL_TAIL_PREFIXES = listOf(
        "user", "assistant", "model", "system",
        "<user_request>", "</user_request>",
        "<additional_metadata>", "</additional_metadata>",
        "<remote_reports>", "</remote_reports>",
        "[goat watchdog:", "[goat work ledger:", "[goat work queue]",
        "[goat runtime note:", "[goat: the agent in goat thread",
        "[goat: this message came through goat's tools",
    )
    private val ECHO_BLOCK_RE = Regex(
        """^\s*(?:(?:user|assistant|model|system)\s*\n\s*)?<(USER_REQUEST|ADDITIONAL_METADATA|remote_reports)>[\s\S]*?</\1>""", RegexOption.IGNORE_CASE,
    )
    private val FENCE_START_RE = Regex("^(`{3,}|~{3,})([^\\r\\n]*)")
    private val PROTOCOL_TAG_RE = Regex("<(?:USER_REQUEST|ADDITIONAL_METADATA|remote_reports)\\b", RegexOption.IGNORE_CASE)

    /** Replaces the Rust filter in JVM tests, where the native library is not linked. */
    @Volatile internal var rustFilterForTests: ((text: String, streaming: Boolean) -> Boolean?)? = null

    private fun rustDecision(text: String, streaming: Boolean): Boolean? {
        rustFilterForTests?.let { return it(text, streaming) }
        return DirectWave19RoutingAndDeliveryUniFfi.isSuppressedAssistantMessage(text, streaming)
    }

    fun isSuppressedSettledAssistant(text: String): Boolean =
        rustDecision(text, streaming = false) ?: settledWithoutRust(text)

    fun isSuppressedStreamingAssistant(text: String): Boolean =
        rustDecision(text, streaming = true) ?: streamingWithoutRust(text)

    /** The answer behind a silent marker and the closed blocks that leaked after it, or null. */
    private fun answerAfterEcho(text: String): String? {
        val (first, rest) = splitFirstLine(text.trimStart())
        if (!MobileWireFfi.isNoReplySuppressed(first)) return null
        var answer = rest
        while (true) answer = answer.substring((ECHO_BLOCK_RE.find(answer) ?: break).range.last + 1)
        return answer.trim().takeIf { it.isNotEmpty() && answer.length < rest.length }
    }

    /** Stands in for Rust `sanitize_assistant_reply`: what leaked before the answer or as a block, and while [streaming] the start of a block. */
    fun visibleWithoutRust(raw: String, streaming: Boolean): String {
        val text = LeafDirectives.strip(raw, streaming)
        val shown = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(answerAfterEcho(text) ?: text)
        val lines = shown.lines()
        val last = lines.last().trim()
        if (!streaming || last.length < 2 || !last.startsWith('<') || STREAM_INTERNAL_TAIL_PREFIXES.none { it.startsWith(last, ignoreCase = true) }) return shown
        return lines.dropLast(1).dropLastWhile { it.isBlank() }.let { if (it.lastOrNull()?.trim() == "user") it.dropLast(1) else it }.joinToString("\n").trimEnd()
    }

    private fun settledWithoutRust(raw: String): Boolean {
        val text = LeafDirectives.strip(raw, streaming = false)
        if (text.isBlank() && raw.isNotBlank()) return true
        answerAfterEcho(text)?.let { return settledWithoutRust(it) }
        val trimmed = text.trim()
        if (trimmed.isEmpty()) return false
        if (MobileWireFfi.isNoReplySuppressed(trimmed)) return true
        val fencedEnd = fencedNoReplyEndIndex(trimmed)
        if (fencedEnd != null) {
            val tail = trimmed.substring(fencedEnd)
            if (tail.isBlank() || isInternalTail(tail, streaming = false)) return true
        }
        val (firstLine, rest) = splitFirstLine(trimmed)
        if (MobileWireFfi.isNoReplySuppressed(firstLine) &&
            (rest.isBlank() || isInternalTail(rest, streaming = false))
        ) {
            return true
        }
        if (PROTOCOL_TAG_RE.containsMatchIn(trimmed) &&
            ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(trimmed).isBlank()
        ) {
            return true
        }
        return false
    }

    private fun streamingWithoutRust(raw: String): Boolean {
        val text = LeafDirectives.strip(raw, streaming = true)
        if (text.isBlank() && raw.isNotBlank()) return true
        answerAfterEcho(text)?.let { return streamingWithoutRust(it) }
        val trimmed = text.trimStart()
        if (trimmed.isEmpty()) return false
        if (isStreamingNonPlaintextCodeFence(trimmed)) return false
        if (settledWithoutRust(trimmed)) return true
        val fencedEnd = fencedNoReplyEndIndex(trimmed)
        if (fencedEnd != null) {
            val tail = trimmed.substring(fencedEnd)
            if (tail.isBlank() || isInternalTail(tail, streaming = true)) return true
        }
        val (firstLine, rest) = splitFirstLine(trimmed)
        if (rest.isNotEmpty()) {
            if (MobileWireFfi.isNoReplySuppressed(firstLine) && isInternalTail(rest, streaming = true)) {
                return true
            }
            if (couldBeFencedNoReplyPrefix(trimmed)) return true
            return false
        }
        if (trimmed.length > STREAM_HOLD_MAX_CHARS) return false
        return couldBeSilentOrPhrasePrefix(trimmed) || couldBeFencedNoReplyPrefix(trimmed)
    }

    private fun isStreamingNonPlaintextCodeFence(trimmedStart: String): Boolean {
        val match = FENCE_START_RE.find(trimmedStart) ?: return false
        val info = match.groupValues[2].trim().lowercase(Locale.US)
        if (info.isEmpty()) return false
        return PLAINTEXT_FENCE_INFOS.none { it.startsWith(info) }
    }

    private fun fencedNoReplyEndIndex(trimmed: String): Int? {
        val match = FENCE_START_RE.find(trimmed) ?: return null
        val fence = match.groupValues[1]
        val info = match.groupValues[2].trim().lowercase(Locale.US)
        if (info.isNotEmpty() && info !in PLAINTEXT_FENCE_INFOS) return null
        val nl = trimmed.indexOf('\n', match.range.last + 1)
        if (nl < 0) return null
        val afterOpen = trimmed.substring(nl + 1)
        val closeIdx = afterOpen.indexOf("\n$fence")
        if (closeIdx < 0) return null
        val inner = afterOpen.substring(0, closeIdx).trim()
        if (!MobileWireFfi.isNoReplySuppressed(inner)) return null
        var end = nl + 1 + closeIdx + 1 + fence.length
        while (end < trimmed.length && (trimmed[end] == ' ' || trimmed[end] == '\t')) end++
        if (end < trimmed.length && trimmed[end] == '\r') end++
        if (end < trimmed.length && trimmed[end] == '\n') end++
        return end
    }

    private fun couldBeFencedNoReplyPrefix(trimmed: String): Boolean {
        if (!trimmed.startsWith("`") && !trimmed.startsWith("~")) return false
        val ch = trimmed[0]
        var openLen = 0
        while (openLen < trimmed.length && trimmed[openLen] == ch) openLen++
        if (openLen == 1 && ch == '`') {
            val rest = trimmed.substring(1)
            val close = rest.indexOf('`')
            return if (close >= 0) {
                rest.substring(close + 1).isBlank() && MobileWireFfi.isNoReplySuppressed(rest.substring(0, close))
            } else {
                !rest.contains('\n') && couldBeSilentOrPhrasePrefix(rest)
            }
        }
        if (openLen < 3) return openLen == trimmed.length
        val nl = trimmed.indexOf('\n', openLen)
        if (nl < 0) {
            val info = trimmed.substring(openLen).trim().lowercase(Locale.US)
            return info.isEmpty() || PLAINTEXT_FENCE_INFOS.any { it.startsWith(info) }
        }
        val body = trimmed.substring(nl + 1).trimStart()
        if (body.isEmpty()) return true
        val innerNl = body.indexOf('\n')
        if (innerNl < 0) return couldBeSilentOrPhrasePrefix(body)
        val innerFirst = body.substring(0, innerNl)
        if (!MobileWireFfi.isNoReplySuppressed(innerFirst)) return false
        val after = body.substring(innerNl + 1).trim()
        return after.isEmpty() || after.all { it == ch }
    }

    private fun couldBeSilentOrPhrasePrefix(text: String): Boolean {
        val lower = text.trimStart().lowercase(Locale.US)
        if (lower.isEmpty()) return true
        if ("[silent]".startsWith(lower)) return true
        if (lower.startsWith("[silent]") && (lower.length == 8 || lower[8].isWhitespace())) return true
        val stripped = lower.trimStart { it.isWhitespace() || it in WRAP_CHARS }
        if (stripped.isEmpty()) return true
        if (SILENT_EXACT_PREFIXES.any { it.startsWith(stripped) }) return true
        val trailingWrapIdx = stripped.indexOfFirst { it in TRAILING_PUNCT_CHARS }
        if (trailingWrapIdx >= 0) {
            val body = stripped.substring(0, trailingWrapIdx).trim()
            val tail = stripped.substring(trailingWrapIdx)
            if (tail.any { !it.isWhitespace() && it !in WRAP_CHARS }) return false
            return body in SILENT_EXACT_PREFIXES || body in NO_REPLY_PHRASE_PREFIXES
        }
        val core = stripped.trimEnd()
        if (core.isEmpty()) return true
        val normalized = if (stripped.length > core.length) "$core " else core
        if (SILENT_EXACT_PREFIXES.any { (it.startsWith(core) && stripped.length == core.length) || it == core }) return true
        if (NO_REPLY_PHRASE_PREFIXES.any { it.startsWith(normalized) || it == core }) return true
        return false
    }

    private fun isInternalTail(rawTail: String, streaming: Boolean): Boolean {
        val sanitized = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(rawTail).trim()
        if (sanitized.isEmpty()) return true
        val lines = sanitized.lineSequence().map { it.trim() }.filter { it.isNotEmpty() }.toList()
        if (lines.isEmpty()) return true
        if (lines.all { STANDALONE_ROLE_RE.matches(it) }) return true
        val first = lines[0]
        if (INTERNAL_TAIL_LINE_RE.containsMatchIn(first)) {
            if (lines.size == 1 || !STANDALONE_ROLE_RE.matches(first)) return true
            val second = lines[1]
            if (INTERNAL_TAIL_LINE_RE.containsMatchIn(second)) return true
            if (streaming && lines.size == 2) {
                val lowerSecond = second.lowercase(Locale.US)
                if (STREAM_INTERNAL_TAIL_PREFIXES.any { it.startsWith(lowerSecond) }) return true
            }
            return false
        }
        if (streaming && lines.size == 1) {
            val lowerFirst = first.lowercase(Locale.US)
            if (STREAM_INTERNAL_TAIL_PREFIXES.any { it.startsWith(lowerFirst) }) return true
        }
        return false
    }

    private fun splitFirstLine(trimmed: String): Pair<String, String> {
        val nl = trimmed.indexOf('\n')
        return if (nl < 0) trimmed to "" else trimmed.substring(0, nl).trimEnd('\r') to trimmed.substring(nl + 1)
    }
}
