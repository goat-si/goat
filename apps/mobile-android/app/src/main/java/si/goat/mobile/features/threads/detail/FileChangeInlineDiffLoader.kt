package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedActivityOutcome
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient

/**
 * Lazy `get_turn_item` fetcher and bounded cache/state projector for expanded `file_change` rows,
 * extracted from [ThreadFeedController] to keep each Kotlin source file well under 800 lines.
 */
internal class FileChangeInlineDiffLoader(
    private val threadId: String,
    private val coreClient: GoatCoreClient,
    private val scope: CoroutineScope,
    private val currentStates: () -> Map<String, FileChangeInlineDiffState>,
    private val updateStates: ((Map<String, FileChangeInlineDiffState>) -> Map<String, FileChangeInlineDiffState>) -> Unit,
) {
    private val cache = FileChangeInlineDiffCache()
    private val inFlightLock = Any()
    private val inFlight = HashSet<String>()

    fun needsLazyFetch(activity: ThreadFeedActivity): Boolean =
        activity.kind == ThreadFeedItemKind.FILE_CHANGE &&
            activity.outcome != ThreadFeedActivityOutcome.FAILURE &&
            activity.patchOmitted &&
            activity.inlineDiff.isNullOrBlank()

    fun attachStates(
        rows: List<ThreadFeedRow>,
        byItemId: Map<String, FileChangeInlineDiffState>,
    ): List<ThreadFeedRow> {
        var changed = false
        val enriched = rows.map { row ->
            if (row !is ThreadFeedRow.WorkRow || !row.expanded) return@map row
            val activity = row.activity
            if (activity.kind != ThreadFeedItemKind.FILE_CHANGE || activity.outcome == ThreadFeedActivityOutcome.FAILURE) {
                return@map row
            }
            val diffState = resolveForExpandedActivity(activity, byItemId) ?: return@map row
            changed = true
            row.copy(inlineDiffState = diffState)
        }
        return if (changed) enriched else rows
    }

    fun ensureLoaded(activity: ThreadFeedActivity, forceRefresh: Boolean) {
        val itemId = activity.resolvedTurnItemId
        if (itemId.isBlank()) return
        if (!forceRefresh) {
            val cached = cache.get(itemId)
            if (cached != null) {
                if (currentStates()[itemId] != cached) {
                    updateStates { putBoundedDiffState(it, itemId, cached) }
                }
                return
            }
        } else {
            cache.remove(itemId)
        }
        val acquired = synchronized(inFlightLock) { inFlight.add(itemId) }
        if (!acquired) return

        val ops = resolveThreadControlOperationsClient(coreClient)
        if (ops == null) {
            synchronized(inFlightLock) { inFlight.remove(itemId) }
            updateStates { putBoundedDiffState(it, itemId, FileChangeInlineDiffState.Error("Diff lookup unavailable.")) }
            return
        }

        updateStates { putBoundedDiffState(it, itemId, FileChangeInlineDiffState.Loading) }
        val targetPaths = activity.changedFiles.ifEmpty { listOf(activity.label) }
        scope.launch {
            try {
                val nextState = when (val res = ops.getTurnItem(threadId, itemId, activity.runId)) {
                    is CoreValueResult.Success -> FileChangeInlineDiffExtractor.extractFromTurnItemResponse(
                        root = res.value,
                        targetPaths = targetPaths,
                        fallbackDisplayPath = activity.label,
                    ).also { cache.put(itemId, it) }
                    is CoreValueResult.Failure -> FileChangeInlineDiffState.Error(
                        res.message.ifBlank { "Could not load diff." },
                    )
                }
                updateStates { putBoundedDiffState(it, itemId, nextState) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Throwable) {
                val category = error::class.simpleName ?: "Error"
                updateStates {
                    putBoundedDiffState(it, itemId, FileChangeInlineDiffState.Error("Could not load diff ($category)."))
                }
            } finally {
                synchronized(inFlightLock) { inFlight.remove(itemId) }
            }
        }
    }

    private fun resolveForExpandedActivity(
        activity: ThreadFeedActivity,
        byItemId: Map<String, FileChangeInlineDiffState>,
    ): FileChangeInlineDiffState? {
        val inline = activity.inlineDiff?.takeIf { it.isNotBlank() }
        if (inline != null) {
            val cacheKey = "inline:${activity.resolvedTurnItemId}:${inline.length}:${inline.hashCode()}"
            return cache.get(cacheKey) ?: FileChangeInlineDiffExtractor.buildLoadedState(
                rawPatch = inline,
                targetPaths = activity.changedFiles.ifEmpty { listOf(activity.label) },
                fallbackDisplayPath = activity.label,
            ).also { cache.put(cacheKey, it) }
        }
        if (!activity.patchOmitted) return null
        val itemId = activity.resolvedTurnItemId
        return byItemId[itemId] ?: cache.get(itemId)
    }

    private fun putBoundedDiffState(
        current: Map<String, FileChangeInlineDiffState>,
        itemId: String,
        state: FileChangeInlineDiffState,
    ): Map<String, FileChangeInlineDiffState> {
        val next = LinkedHashMap<String, FileChangeInlineDiffState>(current.size + 1)
        next.putAll(current)
        next.remove(itemId)
        next[itemId] = state
        while (next.size > MAX_INLINE_DIFF_UI_ENTRIES) {
            val eldest = next.keys.firstOrNull() ?: break
            next.remove(eldest)
        }
        return next
    }

    private companion object {
        const val MAX_INLINE_DIFF_UI_ENTRIES: Int = 128
    }
}
