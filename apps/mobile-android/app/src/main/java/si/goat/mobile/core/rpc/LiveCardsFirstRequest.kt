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

    /** What a computer sent since it was asked for its whole list, and the machines whose part of it is complete. */
    private class Answer { val ids = HashSet<String>(); val complete = HashSet<String>() }

    private val answers = HashMap<String, Answer>()

    private fun socketOf(environmentId: String): String? = rt.attachedSockets[environmentId]?.socketId

    private fun page(environmentId: String): String {
        val hello = hellos[environmentId]?.takeIf { it.socketId == socketOf(environmentId) }
        return rules.initialCardsPageJson(hello?.capabilities.orEmpty())
    }

    private fun isOnlyActive(page: String) = JSONObject(page).optBoolean("zeroIdleChildren")

    /** Whether the computer holds back finished threads and counts its groups instead. */
    fun sendsOnlyActive(environmentId: String): Boolean = isOnlyActive(page(environmentId))

    /** False only when the computer said on this connection that it does not count groups. Without a hello its last counts still stand. */
    fun mayCountGroups(environmentId: String): Boolean =
        !hasHello(environmentId) || sendsOnlyActive(environmentId)

    /** Whether the computer said on this connection what it can do. */
    fun hasHello(environmentId: String): Boolean = hellos[environmentId]?.let { it.socketId == socketOf(environmentId) } == true

    /** Null when the computer has to be asked for its whole list. */
    fun cursor(environmentId: String): String? = if (sendsOnlyActive(environmentId)) null else rt.frames.cardsCursorFor(environmentId)

    /** Parameters of the request that follows the list of this computer. */
    fun params(environmentId: String, cursor: String?, includeRemote: Boolean, existingParamsJson: String? = null): JSONObject {
        val page = page(environmentId)
        val params = LiveGoatCoreClientRuntimeRouting.buildSubscribeCardsParams(cursor, includeRemote, existingParamsJson)
        if (cursor.isNullOrBlank()) params.put("projectPage", JSONObject(page))
        asked[environmentId] = Asked(socketOf(environmentId), !cursor.isNullOrBlank(), page)
        synchronized(answers) { if (isOnlyActive(page)) answers[environmentId] = Answer() else answers.remove(environmentId) }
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
            answer.ids += HostScopedThreadId.format(owner, card.optNonNullString("id").trim())
        }
    }

    /**
     * The threads that the whole list did not contain, once it is complete. A linked machine that is slow is named in a later cursor, and its
     * threads stay until then. The thread on screen is not among them.
     */
    fun leftOut(environmentId: String, frame: JSONObject): List<HostScopedThreadId> {
        val current = rt.rpcCoordinator.subscriptionIdForScope(environmentId, "ws:cards:$environmentId")
        if (!frame.isNull("machine") || current == null || frame.optNonNullString("subId") != current) return emptyList()
        val nodes = rt.frames.localNodeIdToEnvironmentIdSnapshot()
        val remotes = frame.optJSONObject("cursor")?.optJSONArray("remotes") ?: JSONArray()
        val named = List(remotes.length()) { remotes.optJSONObject(it)?.optNullableString("nodeId") }
            .mapNotNull { node -> node?.let { LiveGoatCoreClientProjections.canonicalizeMachineNodeId(it, nodes) } }
        return synchronized(answers) {
            val answer = answers[environmentId] ?: return emptyList()
            val now = (named + environmentId).filterTo(HashSet()) { answer.complete.add(it) }
            if (now.isEmpty()) return emptyList()
            rt.frames.cardsStore.heldCardIds(environmentId).filter { it !in answer.ids }.map { HostScopedThreadId.parse(it, environmentId) }
                .filter { it.environmentId in now && rt.activeThreadIdsByEnv[it.environmentId] != it.threadId }
        }
    }

    /** Takes a thread out of the saved list too, in the way of a thread the computer removed. Else it is back after the next start. */
    fun forgetSaved(environmentId: String, thread: HostScopedThreadId) {
        val socket = rt.attachedSockets[environmentId] ?: return
        val frame = JSONObject().put("type", "card_removed").put("threadId", thread.threadId)
        if (thread.environmentId != environmentId) {
            // Saved under the name the computer uses for the machine.
            val node = rt.frames.localNodeIdToEnvironmentIdSnapshot().entries.firstOrNull { it.value == thread.environmentId }?.key ?: thread.environmentId
            frame.put("machine", JSONObject().put("nodeId", node).put("name", node))
        }
        rt.bridge.ingestRawFrame(environmentId, socket.socketId, socket.attachmentEpoch, frame.toString(), rt.clockMs())
    }

    fun clearEnvironment(environmentId: String) {
        hellos.remove(environmentId)
        asked.remove(environmentId)
        synchronized(answers) { answers.remove(environmentId) }
    }
}
