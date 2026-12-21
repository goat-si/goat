package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.Beta18TurnItemHelpers
import si.goat.mobile.core.rpc.DeferredTurnRange
import si.goat.mobile.core.rpc.ToolOutputLink
import si.goat.mobile.core.rpc.TurnItemRichMetadataStore
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadMessageKind
import java.util.Locale

internal const val MAX_SAFE_WIRE_INTEGER: Long = 9_007_199_254_740_991L
internal const val DEFERRED_WORK_PAGE_LIMIT: Int = 500
internal const val DEFERRED_WORK_MAX_PAGES: Int = 4

/**
 * Lazy detail state for expanded `command_execution`, `dynamic_tool`, and `screen_cell` rows
 * fetched via `get_turn_item` (RN `thread-work-log.tsx:1187-1203`, `itemDetail.ts:237-382`).
 */
internal sealed interface TurnItemLazyDetailState {
    data object Loading : TurnItemLazyDetailState

    data class Loaded(
        val callText: String? = null,
        val outputText: String? = null,
        val exitCode: Int? = null,
        val images: List<ComposerAttachment> = emptyList(),
        val links: List<ToolOutputLink> = emptyList(),
    ) : TurnItemLazyDetailState

    data class Empty(val note: String = "Output is no longer available.") : TurnItemLazyDetailState

    data class Error(val message: String) : TurnItemLazyDetailState
}

internal object TurnItemLazyDetailExtractor {
    fun extractFromTurnItemResponse(root: JSONObject): TurnItemLazyDetailState {
        val item = FileChangeInlineDiffExtractor.unwrapTurnItemJson(root)
        val type = item.optString("type", "").trim().lowercase(Locale.ROOT)
        return when (type) {
            "command_execution" -> {
                val cmd = item.optNonNullString("input").trim().ifEmpty { null }
                val out = item.optNonNullString("output").trim().ifEmpty { null }
                val exitCode = when {
                    item.has("exitCode") && !item.isNull("exitCode") -> item.optInt("exitCode", 0)
                    item.has("exit_code") && !item.isNull("exit_code") -> item.optInt("exit_code", 0)
                    else -> null
                }
                if (cmd == null && out == null && exitCode == null) {
                    TurnItemLazyDetailState.Empty("No output.")
                } else {
                    TurnItemLazyDetailState.Loaded(callText = cmd, outputText = out, exitCode = exitCode)
                }
            }
            "dynamic_tool" -> {
                val rawInput = if (item.has("input") && !item.isNull("input")) item.opt("input") else null
                val callText = Beta18TurnItemHelpers.formatToolInput(rawInput).ifBlank { null }
                val rawOutput = if (item.has("output") && !item.isNull("output")) item.opt("output") else null
                val links = Beta18TurnItemHelpers.collectOutputLinks(rawOutput, 0)
                val imageRefs = Beta18TurnItemHelpers.collectOutputImages(rawOutput)
                val images = imageRefs.mapNotNull { ref ->
                    val attId = ref.attachmentId ?: return@mapNotNull null
                    ComposerAttachment(attId, "tool-image-${ref.index}.png", AttachmentKind.IMAGE, "", mimeType = ref.mimeType ?: "image/png")
                }
                val outputText = Beta18TurnItemHelpers.formatToolOutput(rawOutput, omitLinks = links.isNotEmpty())
                if (callText == null && outputText == null && images.isEmpty() && links.isEmpty()) {
                    TurnItemLazyDetailState.Empty("No output.")
                } else {
                    TurnItemLazyDetailState.Loaded(
                        callText = callText,
                        outputText = outputText,
                        images = images,
                        links = links,
                    )
                }
            }
            "screen_cell" -> {
                val images = Beta18TurnItemHelpers.extractScreenCellImages(item.optJSONArray("images"))
                val receipts = Beta18TurnItemHelpers.extractScreenCellReceipts(item.optJSONArray("receipts"))
                val errorText = item.optJSONObject("error")?.optNonNullString("message")?.trim()?.ifEmpty { null }
                    ?: item.optNonNullString("error").trim().ifEmpty { null }
                val detail = buildList {
                    if (errorText != null) add("Error: $errorText")
                    addAll(receipts)
                }.joinToString("\n").ifBlank { null }
                if (detail == null && images.isEmpty()) {
                    TurnItemLazyDetailState.Empty("No output.")
                } else {
                    TurnItemLazyDetailState.Loaded(outputText = detail, images = images)
                }
            }
            else -> {
                val rawOutput = if (item.has("output") && !item.isNull("output")) item.opt("output") else null
                val links = Beta18TurnItemHelpers.collectOutputLinks(rawOutput, 0)
                val outputText = Beta18TurnItemHelpers.formatToolOutput(rawOutput, omitLinks = links.isNotEmpty())
                    ?: item.optNonNullString("text").trim().ifEmpty { null }
                val callText = item.optNonNullString("input").trim().ifEmpty { null }
                if (callText == null && outputText == null && links.isEmpty()) {
                    TurnItemLazyDetailState.Empty("Output is no longer available.")
                } else {
                    TurnItemLazyDetailState.Loaded(callText = callText, outputText = outputText, links = links)
                }
            }
        }
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")
}

/** Bounded LRU store sharing lazy `get_turn_item` states between [ThreadFeedController] and [ThreadFeedList]. */
internal object TurnItemLazyDetailStore {
    private const val MAX_ENTRIES = 128
    private val lock = Any()
    private val _revisionFlow = MutableStateFlow(0L)
    val revisionFlow: StateFlow<Long> = _revisionFlow.asStateFlow()
    private val byItemId = LinkedHashMap<String, TurnItemLazyDetailState>(32, 0.75f, true)

    fun get(itemId: String): TurnItemLazyDetailState? = synchronized(lock) { byItemId[itemId] }

    fun put(itemId: String, state: TurnItemLazyDetailState) = synchronized(lock) {
        byItemId[itemId] = state
        while (byItemId.size > MAX_ENTRIES) {
            val eldest = byItemId.keys.firstOrNull() ?: break
            byItemId.remove(eldest)
        }
        _revisionFlow.value = _revisionFlow.value + 1L
    }

    fun remove(itemId: String) = synchronized(lock) {
        byItemId.remove(itemId)
        _revisionFlow.value = _revisionFlow.value + 1L
    }

    fun clearForTests() = synchronized(lock) {
        byItemId.clear()
        _revisionFlow.value = _revisionFlow.value + 1L
    }
}

/** Tracks in-flight and errored `deferredWork` `read_page` fetches by `runId`. */
internal object DeferredFoldStatusStore {
    private const val MAX_ENTRIES = 64
    private val lock = Any()
    private val _revisionFlow = MutableStateFlow(0L)
    val revisionFlow: StateFlow<Long> = _revisionFlow.asStateFlow()
    private val loadingRunIds = LinkedHashSet<String>()
    private val errorsByRunId = LinkedHashMap<String, String>()

    fun setLoading(runId: String, loading: Boolean) = synchronized(lock) {
        if (loading) {
            loadingRunIds.add(runId)
            errorsByRunId.remove(runId)
        } else {
            loadingRunIds.remove(runId)
        }
        _revisionFlow.value = _revisionFlow.value + 1L
    }

    fun setError(runId: String, message: String?) = synchronized(lock) {
        loadingRunIds.remove(runId)
        if (message.isNullOrBlank()) {
            errorsByRunId.remove(runId)
        } else {
            errorsByRunId[runId] = message
            while (errorsByRunId.size > MAX_ENTRIES) {
                val eldest = errorsByRunId.keys.firstOrNull() ?: break
                errorsByRunId.remove(eldest)
            }
        }
        _revisionFlow.value = _revisionFlow.value + 1L
    }

    fun isLoading(runId: String): Boolean = synchronized(lock) { runId in loadingRunIds }
    fun errorFor(runId: String): String? = synchronized(lock) { errorsByRunId[runId] }

    fun clearForTests() = synchronized(lock) {
        loadingRunIds.clear()
        errorsByRunId.clear()
        _revisionFlow.value = _revisionFlow.value + 1L
    }
}

/** Pure helpers for `deferredWork` `read_page` range resolution, remote routing, and snapshot merge. */
internal object DeferredWorkPageHelper {
    fun resolveRangeForRun(snapshot: ThreadDetailSnapshot?, runId: String): DeferredTurnRange? {
        val baseRunId = runId.substringBefore(":steer:")
        TurnItemRichMetadataStore.foldedTurnRange(runId)?.let { return it }
        if (baseRunId != runId) {
            TurnItemRichMetadataStore.foldedTurnRange(baseRunId)?.let { return it }
        }
        val items = snapshot?.items ?: return null
        val chronological = items.asReversed()
        val runSeqs = chronological.filter { it.runId == runId || it.runId == baseRunId }
            .mapNotNull { it.seq?.takeIf { s -> s > 0L } }
        val runIdxFirst = chronological.indexOfFirst { it.runId == runId || it.runId == baseRunId }
        val runIdxLast = chronological.indexOfLast { it.runId == runId || it.runId == baseRunId }
        val prevSeq = if (runIdxFirst > 0) {
            chronological.subList(0, runIdxFirst).lastOrNull { (it.seq ?: 0L) > 0L }?.seq
        } else null
        val nextSeq = if (runIdxLast >= 0 && runIdxLast < chronological.lastIndex) {
            chronological.subList(runIdxLast + 1, chronological.size).firstOrNull { (it.seq ?: 0L) > 0L }?.seq
        } else null
        val fromSeq = when {
            prevSeq != null -> prevSeq + 1L
            runSeqs.isNotEmpty() -> runSeqs.min()
            else -> return null
        }
        val toSeq = when {
            runSeqs.isNotEmpty() -> maxOf(runSeqs.max(), fromSeq)
            nextSeq != null && nextSeq > fromSeq -> nextSeq - 1L
            else -> return null
        }
        return DeferredTurnRange(runId = runId, fromSeq = fromSeq, toSeq = toSeq)
    }

    fun resolveTransportAndMachine(coreClient: GoatCoreClient, targetEnvId: String?): Pair<String?, JSONObject?> {
        val cleanTarget = targetEnvId?.trim()?.takeIf { it.isNotEmpty() } ?: return null to null
        val catalogEnv = coreClient.newTaskCatalog.value.environments.firstOrNull { it.environmentId == cleanTarget }
        val fleet = catalogEnv?.fleet
        if (fleet != null && fleet.transportEnvironmentId.isNotBlank()) {
            val hostName = catalogEnv.label.takeIf { it.isNotBlank() }
                ?: coreClient.workspace.value.hosts.firstOrNull { it.id == cleanTarget }?.name
                ?: cleanTarget
            val machineRef = JSONObject()
                .put("nodeId", cleanTarget)
                .put("name", hostName.filterNot { it.isISOControl() || it == '\u2028' || it == '\u2029' }.trim().ifEmpty { cleanTarget }.take(256))
            return fleet.transportEnvironmentId to machineRef
        }
        return cleanTarget to null
    }

    fun mergeDeferredTurnItemsIntoSnapshot(
        snapshot: ThreadDetailSnapshot,
        deferredByRunId: Map<String, List<ThreadFeedItem>>,
    ): ThreadDetailSnapshot {
        if (deferredByRunId.isEmpty()) return snapshot
        val fetchedAll = deferredByRunId.values.flatten()
        val mergedItems = if (fetchedAll.isNotEmpty()) {
            si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(
                existingNewestFirst = snapshot.items,
                incomingChronological = fetchedAll,
                evictStreamingPlaceholders = false,
            )
        } else {
            snapshot.items
        }
        val existingFeed = snapshot.feed ?: return snapshot.copy(items = mergedItems)
        val loadedRuns = deferredByRunId.keys
        val loadedBaseRuns = loadedRuns.mapTo(HashSet()) { it.substringBefore(":steer:") }
        val resolvedFetchedEntriesByRun = LinkedHashMap<String, List<ThreadFeedSourceEntry>>()
        for ((rid, runItems) in deferredByRunId) {
            if (runItems.isEmpty()) {
                resolvedFetchedEntriesByRun[rid] = emptyList()
                continue
            }
            val baseRid = rid.substringBefore(":steer:")
            val resolved = ThreadFeedSourceResolver.resolve(
                feed = null,
                items = runItems.asReversed(),
                isStreaming = false,
                boundaries = snapshot.runBoundaries,
            )
            resolvedFetchedEntriesByRun[rid] = resolved.entries.filter { entry ->
                when (entry) {
                    is ThreadFeedSourceEntry.Activity -> entry.activity.runId == rid || entry.activity.runId == baseRid || entry.activity.runId == null
                    is ThreadFeedSourceEntry.Message -> entry.message.item.kind != ThreadMessageKind.USER &&
                        (entry.message.runId == rid || entry.message.runId == baseRid || entry.message.runId == null)
                }
            }
        }
        val existingIds = existingFeed.entries.mapTo(HashSet()) { entry ->
            when (entry) {
                is ThreadFeedSourceEntry.Activity -> entry.activity.id
                is ThreadFeedSourceEntry.Message -> entry.message.item.id
            }
        }
        val rebuilt = ArrayList<ThreadFeedSourceEntry>(existingFeed.entries.size + fetchedAll.size)
        val insertedRuns = HashSet<String>()
        for (entry in existingFeed.entries) {
            if (entry is ThreadFeedSourceEntry.Activity && entry.activity.deferredWork) {
                val rid = entry.activity.runId
                val matchedKey = when {
                    rid == null -> null
                    rid in loadedRuns -> rid
                    rid.substringBefore(":steer:") in loadedBaseRuns -> loadedRuns.firstOrNull { it.substringBefore(":steer:") == rid.substringBefore(":steer:") }
                    else -> null
                }
                if (matchedKey != null) {
                    if (insertedRuns.add(matchedKey)) {
                        for (fetchedEntry in resolvedFetchedEntriesByRun[matchedKey].orEmpty()) {
                            val fid = when (fetchedEntry) {
                                is ThreadFeedSourceEntry.Activity -> fetchedEntry.activity.id
                                is ThreadFeedSourceEntry.Message -> fetchedEntry.message.item.id
                            }
                            if (existingIds.add(fid)) rebuilt.add(fetchedEntry)
                        }
                    }
                    continue
                }
            }
            rebuilt.add(entry)
        }
        return snapshot.copy(items = mergedItems, feed = existingFeed.copy(entries = rebuilt))
    }
}
