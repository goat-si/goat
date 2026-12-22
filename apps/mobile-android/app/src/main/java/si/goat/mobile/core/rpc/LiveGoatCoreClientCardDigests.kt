package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import org.json.JSONObject
import si.goat.mobile.core.models.HostScopedThreadId

/** A parsed card with the text it came from, so nothing has to serialize it again. */
internal class SerializedCard(val json: JSONObject, private val source: String?, private val start: Int = 0, private val end: Int = source?.length ?: 0) {
    /** Copied out of the frame only when the saved list keeps this card. */
    fun text(): String = source?.substring(start, end) ?: json.toString()
}

/**
 * Remembers what each host last sent for each card. Hosts repeat unchanged cards many times a minute; one of those is
 * compared in place and allocates nothing.
 */
internal class LiveGoatCoreClientCardDigests(private val localNodeIds: () -> Map<String, String>) {
    private class Digest(val scopeEnv: String, val hash: Long, val shape: Long)
    private class Location(val environmentId: String, val nodeId: String, val threadId: String)

    private val digests = ConcurrentHashMap<String, ConcurrentHashMap<String, ConcurrentHashMap<String, Digest>>>()
    private val locationByScopedId = ConcurrentHashMap<String, Location>()

    /** The [cards] of [frameJson] (one under "card", or a list under "cards") that differ from the last time. */
    fun changed(environmentId: String, cards: List<JSONObject>, frameJson: String, key: String): List<SerializedCard> {
        if (cards.isEmpty()) return emptyList()
        val byNode = digests.computeIfAbsent(environmentId) { ConcurrentHashMap() }
        val ranges = JsonTextScan.objectRanges(frameJson, key, cards.size)
        var nodeIds: Map<String, String>? = null
        var changed: ArrayList<SerializedCard>? = null
        for (index in cards.indices) {
            val card = cards[index]
            val source = if (ranges == null) card.toString() else frameJson
            val start = if (ranges == null) 0 else ranges[index * 2]
            val end = if (ranges == null) source.length else ranges[index * 2 + 1]
            val id = card.optNonNullString("id").trim()
            if (id.isNotEmpty()) {
                val node = card.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim()
                val scopeEnv = if (node.isEmpty()) environmentId else {
                    val map = nodeIds ?: localNodeIds().also { nodeIds = it }
                    LiveGoatCoreClientProjections.canonicalizeMachineNodeId(node, map) ?: environmentId
                }
                var hash = FNV_OFFSET
                var javaHash = 0
                for (i in start until end) {
                    val code = source[i].code
                    hash = (hash xor code.toLong()) * FNV_PRIME
                    javaHash = 31 * javaHash + code
                }
                val shape = ((end - start).toLong() shl 32) or (javaHash.toLong() and 0xFFFFFFFFL)
                val byThread = byNode[node] ?: byNode.computeIfAbsent(node) { ConcurrentHashMap() }
                val last = byThread[id]
                if (last != null && last.hash == hash && last.shape == shape && last.scopeEnv == scopeEnv) continue
                locationByScopedId[HostScopedThreadId.format(scopeEnv, id)] = Location(environmentId, node, id)
                byThread[id] = Digest(scopeEnv, hash, shape)
            }
            (changed ?: ArrayList<SerializedCard>(cards.size - index).also { changed = it }).add(SerializedCard(card, source, start, end))
        }
        return changed.orEmpty()
    }

    /** The phone changed this card itself, so the host's next copy counts again even when it repeats. */
    fun invalidate(scopedThreadId: String) {
        val at = locationByScopedId.remove(scopedThreadId) ?: return
        digests[at.environmentId]?.get(at.nodeId)?.remove(at.threadId)
    }

    fun clearEnvironment(environmentId: String) {
        digests.remove(environmentId)
        locationByScopedId.entries.removeAll { it.value.environmentId == environmentId }
    }

    private companion object {
        const val FNV_OFFSET = -3750763034362895579L
        const val FNV_PRIME = 1099511628211L
    }
}

/** Hands each parsed card to the screens that show its thread. */
internal class LiveGoatCoreClientCardRoutes {
    private val listeners = ConcurrentHashMap<String, Set<(JSONObject) -> Unit>>()

    /** [listener] runs on the thread that reads the socket, for every copy the host sends of a thread with this raw id. */
    fun register(rawThreadId: String, listener: (JSONObject) -> Unit): AutoCloseable {
        listeners.compute(rawThreadId) { _, current -> current.orEmpty() + listener }
        return AutoCloseable { listeners.computeIfPresent(rawThreadId) { _, current -> (current - listener).takeIf { it.isNotEmpty() } } }
    }

    fun dispatch(cards: List<JSONObject>) {
        if (listeners.isEmpty()) return
        for (card in cards) listeners[card.optNonNullString("id").trim()]?.forEach { listener -> runCatching { listener(card) } }
    }
}
