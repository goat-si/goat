package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.media.TurnArtifactTarget
import si.goat.mobile.features.threads.ArtifactToolCall
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderDetector
import si.goat.mobile.features.threads.detail.CrossThreadCall
import si.goat.mobile.features.threads.matchesInlineApp
import si.goat.mobile.features.threads.toolResult
import si.goat.mobile.features.threads.turnArtifact
import java.util.Locale

/** Start of the file name every image of a tool output gets, also in TurnItemLazyDetail.kt. Images of a screen_cell item have other names. */
internal const val TOOL_IMAGE_NAME_PREFIX = "tool-image-"

/**
 * Pure turn-item parsers matching RN `packages/client-runtime/src/work-log/itemDetail.ts`,
 * `crates/goat2-contracts/src/turn_item/body.rs`, and `TurnThreadCards.tsx`.
 */
internal object Beta18TurnItemHelpers {
    private const val MAX_BLOCK_DEPTH = 4
    private const val MAX_PATH_CHARS = 4096
    private val IMAGE_READ_TOOLS = setOf("viewimage", "read", "readfile", "view", "viewfile", "fileread")
    private val PATH_ARGUMENTS = listOf("path", "file_path", "filePath", "absolute_path", "absolutePath")
    private val IMAGE_EXTENSIONS = listOf(
        ".avif", ".bmp", ".gif", ".ico", ".heic", ".heif", ".jpeg", ".jpg", ".png", ".svg", ".tif", ".tiff", ".webp",
    )

    fun isSummarizedValue(value: Any?): Boolean {
        val obj = value as? JSONObject ?: return false
        return obj.optBoolean("truncated", false) &&
            obj.has("summary") &&
            !obj.isNull("summary") &&
            obj.opt("summary") is String
    }

    fun parseCommandExecutionItem(
        item: JSONObject,
        id: String,
        timestampLabel: String,
        durationLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem {
        val cmd = item.optNonNullString("input")
        val out = item.optNonNullString("output")
        val outputOmitted = item.optBoolean("outputOmitted", false) ||
            item.optBoolean("output_omitted", false)
        val exitCode = when {
            item.has("exitCode") && !item.isNull("exitCode") -> item.optInt("exitCode", 0)
            item.has("exit_code") && !item.isNull("exit_code") -> item.optInt("exit_code", 0)
            else -> null
        }
        val failed = item.optBoolean("outputIndicatesFailure", false) ||
            item.optBoolean("output_indicates_failure", false) ||
            (exitCode != null && exitCode != 0) ||
            item.optNonNullString("status").lowercase(Locale.ROOT) in setOf("failed", "error")
        TurnItemRichMetadataStore.recordItemDetail(
            TurnItemDetailMeta(
                itemId = id,
                itemType = "command_execution",
                outputOmitted = outputOmitted && out.isBlank(),
            ),
        )
        return ThreadFeedItem(
            id = id,
            kind = ThreadMessageKind.TOOL,
            authorLabel = "Command",
            body = "",
            timestampLabel = timestampLabel,
            toolCall = ToolCallPayload(
                toolName = "shell",
                commandOrPath = cmd,
                summary = cmd.ifBlank { "Command execution" },
                outputPreview = out,
                status = if (failed) ToolCallStatus.FAILED else ToolCallStatus.SUCCEEDED,
                durationLabel = durationLabel,
                exitCode = exitCode,
                itemType = "command_execution",
            ),
            runId = runId,
            createdAtEpochMs = tsMs,
        )
    }

    fun parseDynamicToolItem(
        item: JSONObject,
        id: String,
        timestampLabel: String,
        durationLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem {
        val toolName = item.optNonNullString("toolName")
            .ifBlank { item.optNonNullString("tool_name") }
            .ifBlank { "tool" }
        val summary = item.optNonNullString("toolSummary")
            .ifBlank { item.optNonNullString("tool_summary") }
            .ifBlank { toolName }
        val rawInput = if (item.has("input") && !item.isNull("input")) item.opt("input") else null
        val hasSummarizedInput = isSummarizedValue(rawInput)
        val formattedInput = formatToolInput(rawInput)
        val outputOmitted = item.optBoolean("outputOmitted", false) ||
            item.optBoolean("output_omitted", false)
        val outputMeta = item.optJSONObject("outputMeta") ?: item.optJSONObject("output_meta")
        val rawOutput = if (item.has("output") && !item.isNull("output")) item.opt("output") else null
        val outputLinks = if (outputOmitted) emptyList() else collectOutputLinks(rawOutput, 0)
        val outputImages = if (outputOmitted) emptyList() else collectOutputImages(rawOutput)
        val imageAttachments = outputImages.mapNotNull { ref ->
            val attId = ref.attachmentId ?: return@mapNotNull null
            ComposerAttachment(
                id = attId,
                name = "$TOOL_IMAGE_NAME_PREFIX${ref.index}.png",
                kind = AttachmentKind.IMAGE,
                sizeLabel = "",
                mimeType = ref.mimeType ?: "image/png",
            )
        }
        val outputText = when {
            outputOmitted -> ""
            rawOutput != null -> formatToolOutput(rawOutput, omitLinks = false).orEmpty()
            else -> outputMeta?.optJSONObject("settle")?.optNonNullString("reason").orEmpty()
                .ifBlank { outputMeta?.optJSONObject("htmlRender")?.optNonNullString("title").orEmpty() }
                .ifBlank { outputMeta?.optJSONObject("screenRun")?.optNonNullString("title").orEmpty() }
        }
        val viewedPaths = if (outputOmitted) emptyList() else collectViewedImagePaths(rawOutput)
        val namedImage = namedImagePath(item, toolName, rawInput as? JSONObject, summary)
        val status = parseToolStatus(item)
        val isCompleted = item.optNonNullString("status").lowercase(Locale.ROOT) in setOf("", "completed", "succeeded")
        val result = if (isCompleted) toolResult(rawOutput) else null
        val metaArtifact = if (isCompleted) extractOutputMetaArtifact(outputMeta) else null
        val resultArtifact = result.turnArtifact(toolName, item.optJSONObject("input"))
        val artifacts = listOfNotNull(resultArtifact, metaArtifact).distinctBy { it.artifactId }
        val artifactOutput = outputMeta?.takeIf { it.has("artifact") } ?: result?.takeIf { it.has("artifact") }
        val artifactCall = artifactOutput?.takeIf { isCompleted && !it.optBoolean("isError") }
            ?.let { ArtifactToolCall(toolName, rawInput?.toString().orEmpty(), it.toString()) }
        val hasInlineApp = result?.matchesInlineApp(toolName) == true ||
            (isCompleted && outputMeta?.matchesInlineApp(toolName) == true)
        val screenRun = ScreenRunParser.parse(item, toolName)
        TurnItemRichMetadataStore.recordItemDetail(
            TurnItemDetailMeta(
                itemId = id,
                itemType = "dynamic_tool",
                outputOmitted = outputOmitted && outputText.isBlank(),
                hasSummarizedInput = hasSummarizedInput,
                outputImages = outputImages,
                outputLinks = outputLinks,
                attachments = imageAttachments,
                screenRun = screenRun,
                viewsImage = viewedPaths.isNotEmpty() || namedImage != null || isImageViewer(toolName),
                viewedImagePaths = viewedPaths,
                namedImagePath = namedImage,
            ),
        )
        // A screen step has words of its own (screenStepLabel): the site, the app or what it does there.
        val toolLabel = if (screenRun != null) null else GoatToolNames.displayName(toolName, rawInput as? JSONObject)
        FeedRowFactsStore.record(FeedRowFacts(id, toolLabel = toolLabel, innerCalls = FeedRowFactsParser.innerCalls(outputMeta)))
        // The card of a rendered page is found by the raw tool name (ThreadHtmlRenderDetector), so that row keeps it here.
        val keepsRawName = ThreadHtmlRenderDetector.isDirectHtmlRenderToolName(toolName) || outputMeta?.optJSONObject("htmlRender") != null ||
            (ThreadHtmlRenderDetector.isWrapperToolName(toolName) && ThreadHtmlRenderDetector.isVerifiedHtmlRenderTurnItem(toolName, rawInput as? JSONObject))
        MediaGenItemParser.parse(item, id, toolName, outputImages.firstNotNullOfOrNull { it.attachmentId })
            ?.let(TurnItemRichMetadataStore::recordMediaGen)
        return ThreadFeedItem(
            id = id,
            artifacts = artifacts,
            artifactCall = artifactCall,
            hasInlineApp = hasInlineApp,
            revision = item.optNonNullString("revision").takeIf { it.isNotEmpty() },
            kind = ThreadMessageKind.TOOL,
            authorLabel = toolName,
            body = "",
            timestampLabel = timestampLabel,
            attachments = imageAttachments,
            toolCall = ToolCallPayload(
                toolName = toolName,
                commandOrPath = formattedInput,
                summary = toolLabel?.takeUnless { keepsRawName } ?: summary,
                outputPreview = outputText,
                status = status,
                durationLabel = durationLabel,
                itemType = "dynamic_tool",
            ),
            runId = runId,
            createdAtEpochMs = tsMs,
            crossThreadCall = CrossThreadCall.read(item, "dynamic_tool", runId),
        )
    }

    fun parseWebSearchItem(
        item: JSONObject,
        id: String,
        timestampLabel: String,
        durationLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem {
        val patternsArr = item.optJSONArray("patterns")
        val patterns = buildList {
            for (i in 0 until (patternsArr?.length() ?: 0)) {
                val p = patternsArr?.optString(i, "")?.trim().orEmpty()
                if (p.isNotEmpty()) add(p)
            }
        }
        val fallbackPattern = item.optNonNullString("pattern").trim()
        val query = patterns.joinToString(", ").ifBlank { fallbackPattern }
        val summary = patterns.firstOrNull() ?: fallbackPattern.ifBlank { "Web search" }
        val (resultsText, links) = formatWebSearchResults(item.optJSONArray("results"))
        if (links.isNotEmpty()) {
            TurnItemRichMetadataStore.recordItemDetail(
                TurnItemDetailMeta(itemId = id, itemType = "web_search", outputLinks = links),
            )
        }
        return ThreadFeedItem(
            id = id,
            kind = ThreadMessageKind.TOOL,
            authorLabel = "web_search",
            body = "",
            timestampLabel = timestampLabel,
            toolCall = ToolCallPayload(
                toolName = "web_search",
                commandOrPath = query,
                summary = summary,
                outputPreview = resultsText,
                status = parseToolStatus(item),
                durationLabel = durationLabel,
                itemType = "web_search",
            ),
            runId = runId,
            createdAtEpochMs = tsMs,
        )
    }

    fun parseFileSearchItem(
        item: JSONObject,
        id: String,
        timestampLabel: String,
        durationLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem {
        val pattern = item.optNonNullString("pattern").trim()
        val summary = pattern.ifBlank { "File search" }
        val resultsText = formatFileSearchResults(item.optJSONArray("results"))
        return ThreadFeedItem(
            id = id,
            kind = ThreadMessageKind.TOOL,
            authorLabel = "file_search",
            body = "",
            timestampLabel = timestampLabel,
            toolCall = ToolCallPayload(
                toolName = "file_search",
                commandOrPath = pattern,
                summary = summary,
                outputPreview = resultsText,
                status = parseToolStatus(item),
                durationLabel = durationLabel,
                itemType = "file_search",
            ),
            runId = runId,
            createdAtEpochMs = tsMs,
        )
    }

    fun parseThreadCreatedItem(
        item: JSONObject,
        id: String,
        timestampLabel: String,
        durationLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem {
        val targetThreadId = item.optNonNullString("targetThreadId")
            .ifBlank { item.optNonNullString("target_thread_id") }.trim()
        val targetRunId = item.optNonNullString("targetRunId")
            .ifBlank { item.optNonNullString("target_run_id") }.trim().ifEmpty { null }
        val targetProvider = item.optNonNullString("targetProviderInstanceId")
            .ifBlank { item.optNonNullString("target_provider_instance_id") }.trim().ifEmpty { null }
        val targetModel = item.optNonNullString("targetModel")
            .ifBlank { item.optNonNullString("target_model") }.trim().ifEmpty { null }
        val machineObj = item.optJSONObject("targetMachine") ?: item.optJSONObject("target_machine")
        val machineNodeId = machineObj?.optNonNullString("nodeId")
            ?.ifBlank { machineObj.optNonNullString("node_id") }?.trim()?.ifEmpty { null }
        val machineName = machineObj?.optNonNullString("name")?.trim()?.ifEmpty { null }
        val peerNodeId = item.optNonNullString("targetPeerNodeId")
            .ifBlank { item.optNonNullString("target_peer_node_id") }.trim().ifEmpty { null }
        val title = item.optNonNullString("title").trim().ifEmpty { null }
        if (targetThreadId.isNotEmpty()) {
            TurnItemRichMetadataStore.recordThreadCreated(
                TurnThreadCreatedTarget(
                    itemId = id, runId = runId, targetThreadId = targetThreadId,
                    targetRunId = targetRunId, targetProviderInstanceId = targetProvider,
                    targetModel = targetModel, targetMachineNodeId = machineNodeId,
                    targetMachineName = machineName, targetPeerNodeId = peerNodeId, title = title,
                ),
            )
        }
        val machineSuffix = (machineName ?: machineNodeId)?.let { " on $it" }.orEmpty()
        val summary = title ?: if (targetThreadId.isNotEmpty()) "Started thread $targetThreadId$machineSuffix" else "Started thread"
        return ThreadFeedItem(
            id = id, kind = ThreadMessageKind.TOOL, authorLabel = "thread_created",
            body = "", timestampLabel = timestampLabel,
            toolCall = ToolCallPayload(
                toolName = "thread_created", commandOrPath = targetThreadId, summary = summary,
                outputPreview = listOfNotNull(targetModel?.let { "Model: $it" }, machineName?.let { "Machine: $it" }).joinToString(" · "),
                status = parseToolStatus(item), durationLabel = durationLabel, itemType = "thread_created",
            ),
            runId = runId, createdAtEpochMs = tsMs,
            crossThreadCall = CrossThreadCall.read(item, "thread_created", runId),
        )
    }

    fun parseCheckpointItem(
        item: JSONObject,
        id: String,
        timestampLabel: String,
        durationLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem {
        val filesArr = item.optJSONArray("files")
        val filesTotal = item.optJSONObject("filesTotal") ?: item.optJSONObject("files_total")
        var fileCount = filesArr?.length() ?: 0
        var additions = 0
        var deletions = 0
        if (filesTotal != null) {
            fileCount = filesTotal.optInt("count", filesTotal.optInt("files", fileCount)).coerceAtLeast(fileCount)
            additions = filesTotal.optInt("additions", 0)
            deletions = filesTotal.optInt("deletions", 0)
        } else if (filesArr != null) {
            for (i in 0 until filesArr.length()) {
                val f = filesArr.optJSONObject(i) ?: continue
                additions += f.optInt("additions", 0)
                deletions += f.optInt("deletions", 0)
            }
        }
        val effectiveRunId = runId?.takeIf { it.isNotBlank() }
        if (effectiveRunId != null && (fileCount > 0 || additions > 0 || deletions > 0)) {
            TurnItemRichMetadataStore.recordCheckpoint(
                ThreadFeedCheckpoint(effectiveRunId, fileCount, additions, deletions),
            )
        }
        val summary = if (fileCount > 0) "Checkpoint · $fileCount ${if (fileCount == 1) "file" else "files"}" else "Checkpoint"
        val hasCounts = fileCount > 0 || additions > 0 || deletions > 0
        val checkpointTurn = item.optInt("turn", -1).takeIf { it >= 0 }
            ?: item.optInt("turnCount", -1).takeIf { it >= 0 }
        return ThreadFeedItem(
            id = id, kind = ThreadMessageKind.TOOL, authorLabel = "checkpoint",
            body = "", timestampLabel = timestampLabel,
            revision = checkpointTurn?.let { "checkpointTurn:$it" }
                ?: item.optNonNullString("revision").takeIf { it.isNotEmpty() },
            toolCall = ToolCallPayload(
                toolName = "checkpoint",
                commandOrPath = item.optNonNullString("checkpointId").ifBlank { item.optNonNullString("checkpoint_id") },
                summary = summary, outputPreview = "", status = parseToolStatus(item),
                durationLabel = durationLabel, itemType = "checkpoint",
                additions = additions.takeIf { hasCounts }, deletions = deletions.takeIf { hasCounts },
            ),
            runId = runId, createdAtEpochMs = tsMs,
        )
    }

    fun parseScreenCellItem(
        item: JSONObject,
        id: String,
        timestampLabel: String,
        durationLabel: String,
        runId: String?,
        tsMs: Long?,
    ): ThreadFeedItem {
        val action = item.optNonNullString("action").trim().ifEmpty { "screen_cell" }
        val engine = item.optNonNullString("engine").trim()
        val title = item.optNonNullString("title").trim()
        val cellStatus = item.optNonNullString("cellStatus").ifBlank { item.optNonNullString("cell_status") }.trim().lowercase(Locale.ROOT)
        val status = when (cellStatus) {
            "failed", "error", "refused", "denied" -> ToolCallStatus.FAILED
            "running", "pending" -> ToolCallStatus.RUNNING
            else -> ToolCallStatus.SUCCEEDED
        }
        val cellDuration = item.optLong("durationMs", -1L).takeIf { it > 0L }?.let(LiveGoatCoreClientFeedParser::formatDurationMs) ?: durationLabel
        val imageAttachments = extractScreenCellImages(item.optJSONArray("images"))
        val receipts = extractScreenCellReceipts(item.optJSONArray("receipts"))
        val errorText = item.optJSONObject("error")?.optNonNullString("message")?.trim()?.ifEmpty { null }
            ?: item.optNonNullString("error").trim().ifEmpty { null }
        val outputOmitted = item.optBoolean("outputOmitted", false) || item.optBoolean("output_omitted", false)
        TurnItemRichMetadataStore.recordItemDetail(
            TurnItemDetailMeta(
                itemId = id, itemType = "screen_cell", outputOmitted = outputOmitted,
                attachments = imageAttachments, screenCellReceipts = receipts, screenCellError = errorText,
                screenRun = ScreenRunParser.parseCell(item),
            ),
        )
        val detailLines = buildList {
            if (errorText != null) add("Error: $errorText")
            addAll(receipts)
            if (isEmpty() && cellStatus.isNotEmpty()) add(cellStatus)
        }.joinToString("\n")
        val label = title.ifEmpty { if (engine.isNotEmpty()) "$action · $engine" else action }
        return ThreadFeedItem(
            id = id, kind = ThreadMessageKind.TOOL, authorLabel = "Screen", body = "",
            timestampLabel = timestampLabel, attachments = imageAttachments,
            toolCall = ToolCallPayload("screen_cell", engine, label, detailLines, status, cellDuration, itemType = "screen_cell"),
            runId = runId, createdAtEpochMs = tsMs,
        )
    }

    fun recordFoldedTurns(root: JSONObject, pageObj: JSONObject?) {
        val arr = root.optJSONArray("foldedTurns") ?: root.optJSONArray("folded_turns")
            ?: pageObj?.optJSONArray("foldedTurns") ?: pageObj?.optJSONArray("folded_turns") ?: return
        for (i in 0 until arr.length()) {
            val f = arr.optJSONObject(i) ?: continue
            val runId = f.optNonNullString("runId").ifBlank { f.optNonNullString("run_id") }.trim()
            val fromSeq = f.optLong("fromSeq", -1L).takeIf { it > 0L } ?: f.optLong("from_seq", -1L).takeIf { it > 0L } ?: continue
            val toSeq = f.optLong("toSeq", -1L).takeIf { it >= fromSeq } ?: f.optLong("to_seq", -1L).takeIf { it >= fromSeq } ?: continue
            val omitted = f.optInt("omittedItems", f.optInt("omitted_items", 0))
            val durationMs = f.optLong("durationMs", -1L).takeIf { it >= 0L } ?: f.optLong("duration_ms", -1L).takeIf { it >= 0L }
            if (runId.isNotEmpty()) {
                TurnItemRichMetadataStore.recordFoldedTurnRange(DeferredTurnRange(runId, fromSeq, toSeq, omitted, durationMs))
            }
        }
    }

    fun formatToolInput(rawInput: Any?): String {
        if (rawInput == null || rawInput == JSONObject.NULL) return ""
        if (rawInput is String) return rawInput.trim()
        if (rawInput is JSONObject) {
            if (isSummarizedValue(rawInput)) return rawInput.optNonNullString("summary").trim()
            val lines = buildList {
                val keys = rawInput.keys()
                while (keys.hasNext()) {
                    val key = keys.next()
                    val v = rawInput.opt(key)
                    val formatted = when {
                        v == null || v == JSONObject.NULL -> "null"
                        v is String && v.isNotEmpty() -> v
                        else -> v.toString()
                    }
                    add("$key $formatted")
                }
            }
            return lines.joinToString("\n")
        }
        return rawInput.toString()
    }

    fun formatToolOutput(rawOutput: Any?, omitLinks: Boolean): String? {
        if (rawOutput == null || rawOutput == JSONObject.NULL) return null
        val text = textFromBlocks(rawOutput, 0, omitLinks)
        if (text != null) return text.trim().ifEmpty { null }
        val json = when (rawOutput) {
            is JSONObject -> runCatching { rawOutput.toString(2) }.getOrElse { rawOutput.toString() }
            is JSONArray -> runCatching { rawOutput.toString(2) }.getOrElse { rawOutput.toString() }
            else -> rawOutput.toString()
        }
        return json.takeUnless { it.isBlank() || it == "{}" || it == "[]" }
    }

    fun collectOutputLinks(value: Any?, depth: Int): List<ToolOutputLink> {
        if (value == null || value == JSONObject.NULL || depth > MAX_BLOCK_DEPTH) return emptyList()
        if (value is JSONArray) {
            return buildList { for (i in 0 until value.length()) addAll(collectOutputLinks(value.opt(i), depth + 1)) }
        }
        val obj = value as? JSONObject ?: return emptyList()
        singleOutputLink(obj)?.let { return listOf(it) }
        if (obj.has("content")) return collectOutputLinks(obj.opt("content"), depth + 1)
        if (obj.has("result")) return collectOutputLinks(obj.opt("result"), depth + 1)
        return emptyList()
    }

    fun collectOutputImages(value: Any?, depth: Int = 0): List<ToolOutputImageRef> {
        if (value == null || value == JSONObject.NULL || depth > MAX_BLOCK_DEPTH) return emptyList()
        val found = ArrayList<ToolOutputImageRef>()
        fun walk(node: Any?, d: Int) {
            if (node == null || node == JSONObject.NULL || d > MAX_BLOCK_DEPTH) return
            when (node) {
                is JSONArray -> for (i in 0 until node.length()) walk(node.opt(i), d + 1)
                is JSONObject -> {
                    if (node.optNonNullString("type").equals("image", ignoreCase = true)) {
                        val attId = node.optNonNullString("attachmentId")
                            .ifBlank { node.optNonNullString("attachment_id") }
                            .ifBlank { node.optNonNullString("id") }.trim().ifEmpty { null }
                        val mime = node.optNonNullString("mimeType").trim().ifEmpty { "image/png" }
                        found.add(ToolOutputImageRef(index = found.size, attachmentId = attId, mimeType = mime))
                    } else {
                        if (node.has("content")) walk(node.opt("content"), d + 1)
                        if (node.has("result")) walk(node.opt("result"), d + 1)
                        if (node.has("images")) walk(node.opt("images"), d + 1)
                    }
                }
            }
        }
        walk(value, depth)
        return found
    }

    /**
     * Paths of workspace images the agent viewed. The host serves the file itself instead of keeping a copy, and leaves
     * image_omitted with viewedImagePath in the output (crates/goat2-host-ports/src/core/tool_images.rs:176-188).
     */
    fun collectViewedImagePaths(rawOutput: Any?): List<String> {
        val blocks = when (rawOutput) {
            is JSONArray -> rawOutput
            is JSONObject -> rawOutput.optJSONArray("content") ?: JSONArray().put(rawOutput)
            else -> return emptyList()
        }
        return (0 until blocks.length()).mapNotNull { blocks.optJSONObject(it) }
            .filter { it.optNonNullString("type") == "image_omitted" }
            .mapNotNull { singleLinePath(it.optNonNullString("viewedImagePath").ifBlank { it.optNonNullString("viewed_image_path") }) }
            .distinct()
    }

    /** RN isInlinePromotedImageToolName (apps/mobile/src/lib/threadActivity.ts:151-159). */
    private fun isImageViewer(toolName: String): Boolean = toolLeaf(toolName) == "viewimage"

    private fun toolLeaf(toolName: String): String =
        toolName.trim().lowercase(Locale.ROOT).substringAfterLast("__").substringAfterLast('.').substringAfterLast('/').replace("_", "")

    /** The image file a read or view call names: viewedImagePath, its path argument, or its one-line summary (RN viewedImagePathOf). */
    private fun namedImagePath(item: JSONObject, toolName: String, input: JSONObject?, summary: String): String? {
        val reads = toolLeaf(toolName) in IMAGE_READ_TOOLS
        val named = listOf(item.optNonNullString("viewedImagePath")) +
            if (reads) PATH_ARGUMENTS.map { input?.optNonNullString(it).orEmpty() } + summary else emptyList()
        return named.firstNotNullOfOrNull { path -> singleLinePath(path)?.takeIf { IMAGE_EXTENSIONS.any(it.lowercase(Locale.ROOT)::endsWith) } }
    }

    private fun singleLinePath(raw: String): String? = raw.trim().takeIf { it.isNotEmpty() && it.length <= MAX_PATH_CHARS && it.none(Char::isISOControl) }

    fun extractScreenCellImages(imagesArr: JSONArray?): List<ComposerAttachment> = buildList {
        for (i in 0 until (imagesArr?.length() ?: 0)) {
            val img = imagesArr?.optJSONObject(i) ?: continue
            val attId = img.optNonNullString("attachmentId")
                .ifBlank { img.optNonNullString("attachment_id") }
                .ifBlank { img.optNonNullString("id") }.trim()
            if (attId.isNotEmpty()) {
                val mime = img.optNonNullString("mimeType").trim().ifEmpty { "image/png" }
                val name = img.optNonNullString("name").trim().ifEmpty { "screen-$i.png" }
                add(ComposerAttachment(attId, name, AttachmentKind.IMAGE, "", mimeType = mime))
            }
        }
    }

    fun extractScreenCellReceipts(receiptsArr: JSONArray?): List<String> = buildList {
        for (i in 0 until (receiptsArr?.length() ?: 0)) {
            val r = receiptsArr?.optJSONObject(i)
            val line = if (r != null) {
                val op = r.optNonNullString("action").ifBlank { r.optNonNullString("op") }.trim()
                val verdict = r.optNonNullString("verdict").ifBlank { r.optNonNullString("status") }.trim()
                val target = r.optNonNullString("target").ifBlank { r.optNonNullString("summary") }.trim()
                listOf(op, target, verdict).filter { it.isNotEmpty() }.joinToString(" · ")
            } else {
                receiptsArr?.optString(i, "")?.trim().orEmpty()
            }
            if (line.isNotEmpty()) add(line)
        }
    }

    private fun singleOutputLink(obj: JSONObject): ToolOutputLink? {
        val type = obj.optNonNullString("type")
        if (type == "resource_link") {
            val uri = obj.optNonNullString("uri").trim()
            if (uri.isNotEmpty()) {
                val name = obj.optNonNullString("title").trim().ifEmpty { obj.optNonNullString("name").trim() }.ifEmpty { uri }
                return ToolOutputLink(uri = uri, name = name)
            }
        }
        if (type == "resource") {
            val res = obj.optJSONObject("resource") ?: return null
            if (!res.has("text") || res.isNull("text")) {
                val uri = res.optNonNullString("uri").trim()
                if (uri.isNotEmpty()) {
                    val name = res.optNonNullString("title").trim().ifEmpty { res.optNonNullString("name").trim() }.ifEmpty { uri }
                    return ToolOutputLink(uri = uri, name = name)
                }
            }
        }
        return null
    }

    private fun textFromBlocks(value: Any?, depth: Int, omitLinks: Boolean): String? {
        if (value == null || value == JSONObject.NULL || depth > MAX_BLOCK_DEPTH) return null
        if (value is String) return value
        if (value is JSONArray) {
            val parts = ArrayList<String>(value.length())
            for (i in 0 until value.length()) {
                val part = textFromBlocks(value.opt(i), depth + 1, omitLinks) ?: return null
                if (part.isNotEmpty()) parts.add(part)
            }
            return parts.joinToString("\n")
        }
        val obj = value as? JSONObject ?: return null
        val type = obj.optNonNullString("type")
        if (type == "text" && obj.has("text") && !obj.isNull("text")) return obj.optString("text", "")
        if (type == "image") return ""
        if (omitLinks && singleOutputLink(obj) != null) return ""
        if (type == "resource_link") return obj.optNonNullString("uri")
        if (type == "resource") {
            val res = obj.optJSONObject("resource") ?: return null
            if (res.has("text") && !res.isNull("text")) return res.optString("text", "")
            val uri = res.optNonNullString("uri")
            if (uri.isNotEmpty()) return uri
        }
        if (obj.has("content")) {
            val contentText = textFromBlocks(obj.opt("content"), depth + 1, omitLinks)
            if (!contentText.isNullOrBlank()) return contentText
        }
        if (obj.has("result") && (obj.has("__goatMcpApp") || obj.has("__t3McpApp"))) {
            return textFromBlocks(obj.opt("result"), depth + 1, omitLinks)
        }
        return null
    }

    private fun formatWebSearchResults(results: JSONArray?): Pair<String, List<ToolOutputLink>> {
        if (results == null || results.length() == 0) return "" to emptyList()
        val blocks = ArrayList<String>(results.length())
        val links = ArrayList<ToolOutputLink>()
        for (i in 0 until results.length()) {
            val r = results.optJSONObject(i) ?: continue
            val title = r.optNonNullString("title").trim()
            val url = r.optNonNullString("url").trim()
            val snippet = r.optNonNullString("snippet").trim()
            if (url.isNotEmpty()) links.add(ToolOutputLink(uri = url, name = title.ifEmpty { url }))
            val lines = listOfNotNull(
                title.ifEmpty { url }.takeIf { it.isNotEmpty() },
                url.takeIf { title.isNotEmpty() && it.isNotEmpty() },
                snippet.takeIf { it.isNotEmpty() },
            )
            if (lines.isNotEmpty()) blocks.add(lines.joinToString("\n"))
        }
        return blocks.joinToString("\n\n") to links
    }

    private fun formatFileSearchResults(results: JSONArray?): String {
        if (results == null || results.length() == 0) return ""
        val grouped = LinkedHashMap<String, MutableList<JSONObject>>()
        for (i in 0 until results.length()) {
            val r = results.optJSONObject(i) ?: continue
            val fileName = r.optNonNullString("fileName").ifBlank { r.optNonNullString("file_name") }.ifBlank { r.optNonNullString("path") }.trim()
            if (fileName.isEmpty()) continue
            grouped.getOrPut(fileName) { mutableListOf() }.add(r)
        }
        if (grouped.isEmpty()) return ""
        val groups = grouped.entries.map { (fileName, entries) ->
            buildList {
                add(fileName)
                for (entry in entries) {
                    val preview = entry.optNonNullString("preview").trimEnd()
                    val hasLine = entry.has("line") && !entry.isNull("line")
                    if (!hasLine) {
                        if (preview.isNotBlank()) add(preview)
                    } else {
                        val line = entry.optInt("line", 0)
                        val pos = if (entry.has("column") && !entry.isNull("column")) "$line:${entry.optInt("column", 0)}" else "$line"
                        add("$pos: $preview".trimEnd())
                    }
                }
            }
        }
        return if (groups.all { it.size == 1 }) groups.joinToString("\n") { it[0] }
        else groups.joinToString("\n\n") { it.joinToString("\n") }
    }

    private fun parseToolStatus(item: JSONObject): ToolCallStatus =
        when (item.optNonNullString("status").lowercase(Locale.ROOT)) {
            "running", "pending", "in_progress" -> ToolCallStatus.RUNNING
            "failed", "error" -> ToolCallStatus.FAILED
            else -> ToolCallStatus.SUCCEEDED
        }

    private fun extractOutputMetaArtifact(outputMeta: JSONObject?): TurnArtifactTarget? {
        val art = outputMeta?.optJSONObject("artifact") ?: return null
        val id = art.optNonNullString("artifactId").trim()
        if (id.isEmpty()) return null
        val version = art.optInt("version", 0).takeIf { it > 0 }
        val title = art.optNonNullString("title").trim().ifEmpty { null }
        return TurnArtifactTarget(id, id, title, version)
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}
