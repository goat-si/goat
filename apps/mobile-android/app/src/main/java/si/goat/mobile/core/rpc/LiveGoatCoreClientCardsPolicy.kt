package si.goat.mobile.core.rpc

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ThreadListItemMetadata

/**
 * Pure card deduplication, wire cursor delta merging, and 100-machine Home-only / `push/1` sync
 * policy helpers extracted from [LiveGoatCoreClientCardsStore].
 */
internal object LiveGoatCoreClientCardsPolicy {
    const val CAPABILITY_PUSH_V1: String = "push/1"
    const val DEFAULT_PUSH_COALESCE_MS: Int = 300

    fun dedupCardsAndMetadata(
        cardsByEnv: Map<String, Map<String, ThreadSummary>>,
        metadataByEnv: Map<String, Map<String, ThreadListItemMetadata>>,
        includeMetadata: Boolean,
    ): Pair<ArrayList<ThreadSummary>, LinkedHashMap<String, ThreadListItemMetadata>?> {
        val totalCards = cardsByEnv.values.sumOf { it.size }
        val dedupCards = LinkedHashMap<String, ThreadSummary>(totalCards)
        val directIds = HashSet<String>(totalCards)
        val meta = if (includeMetadata) LinkedHashMap<String, ThreadListItemMetadata>(totalCards) else null
        for ((transportEnv, envMap) in cardsByEnv) {
            val envMetaMap = if (includeMetadata) metadataByEnv[transportEnv] else null
            for ((scopedId, card) in envMap) {
                val isDirect = card.environmentId == transportEnv
                val existing = dedupCards[scopedId]
                val take = when {
                    existing == null -> true
                    isDirect -> scopedId !in directIds
                    scopedId in directIds -> false
                    else -> card.updatedEpochMs > existing.updatedEpochMs
                }
                if (take) {
                    dedupCards[scopedId] = card
                    if (isDirect) directIds.add(scopedId)
                    envMetaMap?.get(scopedId)?.let { meta?.put(scopedId, it) }
                }
            }
        }
        return ArrayList(dedupCards.values) to meta
    }

    /**
     * Merges a `cards_caught_up` `delta: true` cursor onto [existingJson], updating top-level
     * `epoch` and `cardSeq` (plus legacy `local`) while preserving untouched `remotes` entries.
     */
    fun mergeCardsCursorDelta(existingJson: String?, deltaCursor: JSONObject): String {
        val base = existingJson?.let { runCatching { JSONObject(it) }.getOrNull() }
            ?: return deltaCursor.toString()
        if (deltaCursor.has("epoch") && !deltaCursor.isNull("epoch")) {
            deltaCursor.optNonNullString("epoch").takeIf { it.isNotEmpty() }?.let { base.put("epoch", it) }
        }
        if (deltaCursor.has("cardSeq") && !deltaCursor.isNull("cardSeq")) {
            deltaCursor.optLong("cardSeq", -1L).takeIf { it >= 0L }?.let { base.put("cardSeq", it) }
        }
        deltaCursor.optJSONObject("local")?.let { base.put("local", it) }
        val deltaRemotes = deltaCursor.optJSONArray("remotes")
        if (deltaRemotes != null) {
            val merged = LinkedHashMap<String, JSONObject>()
            val existingRemotes = base.optJSONArray("remotes")
            if (existingRemotes != null) {
                for (i in 0 until existingRemotes.length()) {
                    val o = existingRemotes.optJSONObject(i) ?: continue
                    o.optNonNullString("nodeId").trim().takeIf { it.isNotEmpty() }?.let { merged[it] = o }
                }
            }
            for (i in 0 until deltaRemotes.length()) {
                val o = deltaRemotes.optJSONObject(i) ?: continue
                o.optNonNullString("nodeId").trim().takeIf { it.isNotEmpty() }?.let { merged[it] = o }
            }
            base.put("remotes", JSONArray().apply { merged.values.forEach(::put) })
        }
        return base.toString()
    }

    /**
     * Home-only `includeRemote` gate: only the designated home/active environment (or the sole
     * first paired host when active is unset) requests relayed remote cards, preventing N x N
     * cross-machine fanout across 21-100 paired machines.
     */
    fun shouldIncludeRemoteCards(
        environmentId: String,
        activeEnvironmentId: String?,
        pairedHostIds: Collection<String>,
    ): Boolean {
        val cleanEnv = environmentId.trim()
        if (cleanEnv.isEmpty()) return false
        val cleanActive = activeEnvironmentId?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanActive != null) return cleanEnv == cleanActive
        val firstHost = pairedHostIds.firstOrNull { it.isNotBlank() }?.trim()
        return firstHost == null || cleanEnv == firstHost
    }

    /** Drop redundant full `subscribe_fleet` on non-home hosts covered by `subscribe_fleet_summary`. */
    fun shouldSubscribeFullFleet(
        environmentId: String,
        activeEnvironmentId: String?,
        pairedHostIds: Collection<String>,
    ): Boolean = shouldIncludeRemoteCards(environmentId, activeEnvironmentId, pairedHostIds)

    /** Builds `{"type":"set_push","coalesceMs":...}` only when the host advertises `push/1`. */
    fun buildSetPushFrameIfSupported(
        hostCapabilities: Set<String>,
        coalesceMs: Int = DEFAULT_PUSH_COALESCE_MS,
    ): JSONObject? = if (CAPABILITY_PUSH_V1 in hostCapabilities) {
        JSONObject().put("type", "set_push").put("coalesceMs", coalesceMs.coerceAtLeast(0))
    } else {
        null
    }
}
