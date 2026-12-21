package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.atomic.AtomicLong

/**
 * Deduplicates repeated no-op `cards_caught_up` frames and coalesces rapid multi-host catchup
 * bursts (matching iOS Build 16 soak parity across 21 hosts / 9,639 cards).
 *
 * Caller MUST invoke mutation/evaluation methods while holding `cardsLock`.
 */
internal class LiveGoatCoreClientCardsCatchupGuard(
    private val burstCoalesceWindowMs: Long = DEFAULT_BURST_COALESCE_WINDOW_MS,
) {
    internal enum class CaughtUpAction {
        /** Identical repeat catchup with zero state/cursor delta: skip log, publish, and callbacks. */
        SKIP_DUPLICATE,
        /** State changed but another publish just happened or another host is mid-reset: coalesce. */
        COALESCE_PUBLISH,
        /** Flush immediately if dirty (first catchup or outside burst coalesce window). */
        FLUSH_NOW,
        /** New catchup with no dirty card/meta/pagination state: skip flush, emit callback once. */
        NO_FLUSH_NEEDED,
    }

    private data class CatchupKey(
        val environmentId: String,
        val remoteNode: String,
    )

    private data class CatchupSignature(
        val cursor: String?,
        val cardCount: Int,
        val isPartial: Boolean,
        val mutationGen: Long,
    )

    private val mutationGenByEnv = HashMap<String, Long>()
    private val lastCatchupByKey = HashMap<CatchupKey, CatchupSignature>()
    private val pendingCaughtUpEnvs = LinkedHashMap<String, Long>()
    private val inFlightSnapshotGens = HashSet<Long>()
    private var maxCompletedSnapshotGen: Long = 0L
    private var publishedSnapshotGen: Long = 0L
    @Volatile
    private var lastPublishAtMs: Long = Long.MIN_VALUE

    internal val dedupedCaughtUpCount = AtomicLong(0L)

    fun recordMutation(environmentId: String) {
        mutationGenByEnv[environmentId] = (mutationGenByEnv[environmentId] ?: 0L) + 1L
    }

    fun recordAllEnvironmentsMutated(environmentIds: Collection<String>) {
        for (envId in environmentIds) recordMutation(envId)
    }

    fun onCardsReset(environmentId: String, remoteNode: String) {
        recordMutation(environmentId)
        if (remoteNode.isEmpty()) {
            lastCatchupByKey.keys.removeAll { it.environmentId == environmentId }
            pendingCaughtUpEnvs.remove(environmentId)
        } else {
            lastCatchupByKey.remove(CatchupKey(environmentId, remoteNode))
        }
    }

    fun onEnvironmentDisconnected(environmentId: String) {
        recordMutation(environmentId)
        lastCatchupByKey.keys.removeAll { it.environmentId == environmentId }
        pendingCaughtUpEnvs.remove(environmentId)
    }

    fun clearEnvironment(environmentId: String) {
        mutationGenByEnv.remove(environmentId)
        lastCatchupByKey.keys.removeAll { it.environmentId == environmentId }
        pendingCaughtUpEnvs.remove(environmentId)
    }

    fun recordPublish(nowMs: Long) {
        lastPublishAtMs = nowMs
    }

    /** Records that [snapshotGen] has been snapshotted under `cardsLock` and is now in flight. */
    fun onPublishStarted(snapshotGen: Long) {
        inFlightSnapshotGens.add(snapshotGen)
    }

    /** Cleans up an aborted in-flight publish so it never strands the contiguous watermark. */
    fun onPublishAborted(snapshotGen: Long) {
        inFlightSnapshotGens.remove(snapshotGen)
    }

    /**
     * Enqueues a local `onCardsCaughtUp(environmentId)` notification to fire strictly after
     * `workspaceFlow` has contiguously published up to [requiredSnapshotGen]. Returns `true` if
     * deferred, or `false` if [requiredSnapshotGen] is already published.
     */
    fun deferCaughtUpUntilPublished(environmentId: String, requiredSnapshotGen: Long): Boolean {
        if (requiredSnapshotGen <= publishedSnapshotGen) return false
        val existing = pendingCaughtUpEnvs[environmentId]
        pendingCaughtUpEnvs[environmentId] = if (existing == null) requiredSnapshotGen else maxOf(existing, requiredSnapshotGen)
        return true
    }

    /**
     * Marks [completedSnapshotGen] finished, advances the contiguous published watermark only up to
     * `min(inFlightSnapshotGens) - 1` (or `maxCompletedSnapshotGen` when none remain in flight), and
     * drains all deferred local `onCardsCaughtUp` environment IDs whose required generation is now visible.
     */
    fun onPublishCompleted(completedSnapshotGen: Long): List<String> {
        inFlightSnapshotGens.remove(completedSnapshotGen)
        if (completedSnapshotGen > maxCompletedSnapshotGen) {
            maxCompletedSnapshotGen = completedSnapshotGen
        }
        val contiguousPublishedGen = inFlightSnapshotGens.minOrNull()?.minus(1L) ?: maxCompletedSnapshotGen
        if (contiguousPublishedGen > publishedSnapshotGen) {
            publishedSnapshotGen = contiguousPublishedGen
        }
        if (pendingCaughtUpEnvs.isEmpty()) return emptyList()
        var ready: ArrayList<String>? = null
        val iter = pendingCaughtUpEnvs.entries.iterator()
        while (iter.hasNext()) {
            val (envId, reqGen) = iter.next()
            if (reqGen <= publishedSnapshotGen) {
                (ready ?: ArrayList<String>(4).also { ready = it }).add(envId)
                iter.remove()
            }
        }
        return ready ?: emptyList()
    }

    fun evaluateCaughtUp(
        environmentId: String,
        remoteNode: String,
        effectiveCursor: String?,
        cardCount: Int,
        isPartial: Boolean,
        hasDirtyState: Boolean,
        cursorChanged: Boolean,
        wasResetting: Boolean,
        wasAuthoritative: Boolean,
        otherEnvsResetting: Boolean,
        coalesceEnabled: Boolean,
        nowMs: Long,
    ): CaughtUpAction {
        val key = CatchupKey(environmentId, remoteNode)
        val gen = mutationGenByEnv[environmentId] ?: 0L
        val nextSig = CatchupSignature(
            cursor = effectiveCursor,
            cardCount = cardCount,
            isPartial = isPartial,
            mutationGen = gen,
        )
        val prevSig = lastCatchupByKey[key]
        val signatureMatches = prevSig != null &&
            prevSig.cardCount == nextSig.cardCount &&
            prevSig.isPartial == nextSig.isPartial &&
            prevSig.mutationGen == nextSig.mutationGen &&
            cursorsSemanticallyEqual(prevSig.cursor, nextSig.cursor)
        if (wasAuthoritative && !wasResetting && !hasDirtyState && !cursorChanged && signatureMatches) {
            dedupedCaughtUpCount.incrementAndGet()
            return CaughtUpAction.SKIP_DUPLICATE
        }
        lastCatchupByKey[key] = nextSig
        if (!hasDirtyState) return CaughtUpAction.NO_FLUSH_NEEDED
        val withinBurstWindow = lastPublishAtMs != Long.MIN_VALUE &&
            (nowMs - lastPublishAtMs) in 0L until burstCoalesceWindowMs
        return if (coalesceEnabled && (otherEnvsResetting || withinBurstWindow)) {
            CaughtUpAction.COALESCE_PUBLISH
        } else {
            CaughtUpAction.FLUSH_NOW
        }
    }

    companion object {
        internal const val DEFAULT_BURST_COALESCE_WINDOW_MS: Long = 120L

        /**
         * Semantic JSON equality for `cards_caught_up` cursors so reordered JSON keys
         * (e.g. `{"cardSeq":42,"epoch":"e1"}` vs `{"epoch":"e1","cardSeq":42}`) are recognized as
         * unchanged without triggering redundant disk persistence or workspace rebuilds.
         */
        fun cursorsSemanticallyEqual(a: String?, b: String?): Boolean {
            if (a == b) return true
            if (a == null || b == null) return false
            val objA = runCatching { JSONObject(a) }.getOrNull() ?: return false
            val objB = runCatching { JSONObject(b) }.getOrNull() ?: return false
            return jsonObjectsEqual(objA, objB)
        }

        private fun jsonObjectsEqual(a: JSONObject, b: JSONObject): Boolean {
            if (a.length() != b.length()) return false
            val keys = a.keys()
            while (keys.hasNext()) {
                val key = keys.next()
                if (!b.has(key)) return false
                if (!jsonValuesEqual(a.opt(key), b.opt(key))) return false
            }
            return true
        }

        private fun jsonArraysEqual(a: JSONArray, b: JSONArray): Boolean {
            if (a.length() != b.length()) return false
            for (i in 0 until a.length()) {
                if (!jsonValuesEqual(a.opt(i), b.opt(i))) return false
            }
            return true
        }

        private fun jsonValuesEqual(a: Any?, b: Any?): Boolean = when {
            a === b -> true
            a == null || a === JSONObject.NULL -> b == null || b === JSONObject.NULL
            b == null || b === JSONObject.NULL -> false
            a is JSONObject && b is JSONObject -> jsonObjectsEqual(a, b)
            a is JSONArray && b is JSONArray -> jsonArraysEqual(a, b)
            a is Number && b is Number -> a.toDouble() == b.toDouble() && a.toLong() == b.toLong()
            else -> a == b
        }
    }
}
