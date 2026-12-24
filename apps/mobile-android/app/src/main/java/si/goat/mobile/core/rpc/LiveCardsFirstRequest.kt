package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.ThreadGroupsFfi
import si.goat.mobile.core.models.HostScopedThreadId

/**
 * What the phone asks each paired computer for first. A computer gets only the fields its hello announced on this connection. When hello
 * brings more than the open request asked for, the list is asked for again. One that sends only active threads is always asked for its
 * whole list, and what the answer leaves out goes from the screen.
 */
internal class LiveCardsFirstRequest(private val rt: LiveGoatCoreClientRuntime, private val rules: ThreadGroupsFfi = DirectThreadGroupsUniFfi) {
    private class Hello(val socketId: String, val capabilities: List<String>)
    private class Asked(val socketId: String?, val hasCursor: Boolean, val page: String)

    private val hellos = ConcurrentHashMap<String, Hello>()
    private val asked = ConcurrentHashMap<String, Asked>()

    /** Threads of an answer that is still arriving, by computer. */
    private val answers = HashMap<String, HashSet<String>>()

    private fun socketOf(environmentId: String): String? = rt.attachedSockets[environmentId]?.socketId

    private fun page(environmentId: String): String {
        val hello = hellos[environmentId]?.takeIf { it.socketId == socketOf(environmentId) }
        return rules.initialCardsPageJson(hello?.capabilities.orEmpty())
    }

    private fun isOnlyActive(page: String) = JSONObject(page).optBoolean("zeroIdleChildren")

    /** Whether the computer holds back finished threads and counts its groups instead. */
    fun sendsOnlyActive(environmentId: String): Boolean = isOnlyActive(page(environmentId))

    /** Null when the computer has to be asked for its whole list. */
    fun cursor(environmentId: String): String? = if (sendsOnlyActive(environmentId)) null else rt.frames.cardsCursorFor(environmentId)

    /** Parameters of the request that follows the list of this computer. */
    fun params(environmentId: String, cursor: String?, includeRemote: Boolean, existingParamsJson: String? = null): JSONObject {
        val page = page(environmentId)
        val params = LiveGoatCoreClientRuntimeRouting.buildSubscribeCardsParams(cursor, includeRemote, existingParamsJson)
        if (cursor.isNullOrBlank()) params.put("projectPage", JSONObject(page))
        asked[environmentId] = Asked(socketOf(environmentId), !cursor.isNullOrBlank(), page)
        synchronized(answers) { if (isOnlyActive(page)) answers[environmentId] = HashSet() else answers.remove(environmentId) }
        return params
    }

    /** Before anything else reads the hello, because it can be what connects the computer. */
    fun noteHello(environmentId: String, socketId: String, root: JSONObject) {
        val list = root.optJSONObject("hello")?.optJSONArray("capabilities") ?: root.optJSONArray("capabilities") ?: JSONArray()
        hellos[environmentId] = Hello(socketId, List(list.length()) { list.optString(it).trim() }.filter { it.isNotEmpty() })
    }

    /** Asks again when the open request asked for less than this hello allows. A request for changes only needs no paging. */
    fun afterHello(environmentId: String) {
        val open = asked[environmentId]?.takeIf { it.socketId == socketOf(environmentId) } ?: return
        val page = page(environmentId)
        if (page == open.page || (open.hasCursor && !isOnlyActive(page))) return
        rt.refreshCardsAndBotsInPlace(environmentId)
    }

    fun noteCards(environmentId: String, cards: List<JSONObject>) = synchronized(answers) {
        val answer = answers[environmentId] ?: return@synchronized
        val nodes = rt.frames.localNodeIdToEnvironmentIdSnapshot()
        for (card in cards) {
            val node = card.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim().ifEmpty { null }
            val owner = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(node, nodes) ?: environmentId
            answer += HostScopedThreadId.format(owner, card.optNonNullString("id").trim())
        }
    }

    /** The threads that the whole list did not contain, once it is complete. The one on screen is not among them. */
    fun leftOut(environmentId: String, frame: JSONObject): List<HostScopedThreadId> {
        val current = rt.rpcCoordinator.subscriptionIdForScope(environmentId, "ws:cards:$environmentId")
        if (!frame.isNull("machine") || current == null || frame.optNonNullString("subId") != current) return emptyList()
        val answer = synchronized(answers) { answers.remove(environmentId) } ?: return emptyList()
        return rt.frames.cardsStore.heldCardIds(environmentId).filter { it !in answer }.map { HostScopedThreadId.parse(it, environmentId) }
            .filter { rt.activeThreadIdsByEnv[it.environmentId] != it.threadId }
    }

    fun clearEnvironment(environmentId: String) {
        hellos.remove(environmentId)
        asked.remove(environmentId)
        synchronized(answers) { answers.remove(environmentId) }
    }
}
