package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectThreadGroupsUniFfi
import si.goat.mobile.core.ffi.ThreadGroupsFfi
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId

/**
 * What the phone asks each paired computer for first. The request waits for the hello of the connection, because a computer gets only the fields
 * it announced, and one with many threads would answer a request without them with every thread. When a hello comes after the wait and brings
 * more than the open request asked for, the list is asked for again. One that sends only active threads is always asked for its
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

    /** The connection of each computer whose request waits for the hello. */
    private val held = ConcurrentHashMap<String, String>()

    /** The connections that are still being set up. Their request is held at the end of it. */
    private val opening = ConcurrentHashMap<String, String>()

    /** The computers whose list has not come yet on this connection. Without it nobody knows whether there are threads. */
    private val unanswered = HashSet<String>()

    /** Computers whose list came once. Giving up on one is no answer. Guarded by [unanswered]. */
    private val heard = HashSet<String>()

    /** A held request goes out, and a hub change asks again, one after the other. So the last request knows the current hub. */
    private val sending = Any()

    /** The cards subscriptions a connection has ended. Their last frames can still be on the way. */
    private val ended = ConcurrentHashMap<String, MutableSet<String>>()
    private val fallbackCursors = ConcurrentHashMap<String, String>()
    private val listStarts = ConcurrentHashMap<String, Int>()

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

    /** Remembers a valid cursor retained by the RPC coordinator before `ws:cards` scope reset while waiting for hello. */
    fun rememberFallbackCursor(environmentId: String, cursor: String?) {
        val clean = cursor?.trim()?.takeIf { it.isNotEmpty() }
        if (clean != null) fallbackCursors[environmentId] = clean else fallbackCursors.remove(environmentId)
    }

    fun forgetFallbackCursor(environmentId: String) {
        fallbackCursors.remove(environmentId)
    }

    /** Null when the computer has to be asked for its whole list. */
    fun cursor(environmentId: String): String? =
        if (sendsOnlyActive(environmentId)) null else (rt.frames.cardsCursorFor(environmentId) ?: fallbackCursors[environmentId])

    /** Parameters of the request that follows the list of this computer. */
    fun params(environmentId: String, cursor: String?, includeRemote: Boolean, existingParamsJson: String? = null): JSONObject {
        val page = page(environmentId)
        val params = LiveGoatCoreClientRuntimeRouting.buildSubscribeCardsParams(cursor, includeRemote, existingParamsJson)
        if (cursor.isNullOrBlank()) params.put("projectPage", JSONObject(page))
        asked[environmentId] = Asked(socketOf(environmentId), !cursor.isNullOrBlank(), page)
        synchronized(answers) { if (isOnlyActive(page)) answers[environmentId] = Answer() else answers.remove(environmentId) }
        listStarts.merge(environmentId, 1, Int::plus)
        return params
    }

    /** How often the list of this computer started over. Then it holds back idle threads that were read before. */
    fun listVersion(environmentId: String): Int = listStarts[environmentId] ?: 0

    /** Before anything else reads the hello, because it can be what connects the computer. */
    fun noteHello(environmentId: String, socketId: String, root: JSONObject) {
        val list = root.optJSONObject("hello")?.optJSONArray("capabilities") ?: root.optJSONArray("capabilities") ?: JSONArray()
        hellos[environmentId] = Hello(socketId, List(list.length()) { list.optString(it).trim() }.filter { it.isNotEmpty() })
    }

    /** Keeps the request of this connection back until the hello, or until [HELLO_WAIT_MS] are over. */
    fun hold(environmentId: String, socketId: String) {
        synchronized(sending) {
            held[environmentId] = socketId
            finishConnection(environmentId, socketId)
        }
        // The hello can come while the connection is set up.
        if (hasHello(environmentId)) {
            release(environmentId, socketId)
            return
        }
        rt.scope.launch {
            delay(HELLO_WAIT_MS)
            if (release(environmentId, socketId)) GoatCoreLog.w("No hello in time env=$environmentId socket=$socketId; asked for cards without it")
        }
    }

    /** Whether the request of this connection still waits, for the hello or for the end of the setup. */
    fun isHeld(environmentId: String): Boolean {
        val socketId = socketOf(environmentId) ?: return false
        return opening[environmentId] == socketId || held[environmentId] == socketId
    }

    /** Sends the held request once. False when this connection holds none. */
    private fun release(environmentId: String, socketId: String): Boolean = synchronized(sending) {
        if (!held.remove(environmentId, socketId) || socketOf(environmentId) != socketId) return false
        val includeRemote = LiveGoatCoreClientRuntimeSocketLifecycle.shouldIncludeRemoteForSocket(rt, environmentId)
        limitRosterWait(environmentId, socketId, isSent = send(environmentId, includeRemote))
        true
    }

    /** Asks again after a hub change. A request that is still held works out what it asks for when it goes out. */
    fun replaceOpenRequest(environmentId: String, includeRemote: Boolean): Unit = synchronized(sending) {
        if (isHeld(environmentId)) return
        endOpenRequest(environmentId)
        send(environmentId, includeRemote)
    }

    /** Asks a computer for its list, or for what changed since the saved cursor. */
    fun send(environmentId: String, includeRemote: Boolean): Boolean {
        val cursor = cursor(environmentId)
        fallbackCursors.remove(environmentId)
        return rt.subscribeOnHost(
            "ws:cards:$environmentId", environmentId, LiveGoatCoreClient.TOPIC_SUBSCRIBE_CARDS, params(environmentId, cursor, includeRemote), cursor,
        )
    }

    /** The bot roster gives up on an answer 45 s after it was asked for. */
    fun limitRosterWait(environmentId: String, socketId: String, isSent: Boolean) {
        fun giveUp() {
            rt.frames.botRoster.fail(environmentId, socketId)
            if (socketOf(environmentId) == socketId) noteAnswer(environmentId)
        }
        if (!isSent) giveUp() else rt.scope.launch { delay(ROSTER_WAIT_MS); giveUp() }
    }

    /** The answer of this computer is on the screen. The rest of its list follows in the background. */
    fun noteShown(environmentId: String) {
        fallbackCursors.remove(environmentId)
        noteAnswer(environmentId, isHeard = true)
        if (sendsOnlyActive(environmentId)) rt.threadFill.start(environmentId)
    }

    fun noteRemoved(environmentId: String, threadId: String) = rt.threadFill.noteRemoved(environmentId, threadId)

    fun noteReset(environmentId: String, frame: JSONObject) {
        if (frame.optJSONObject("machine") == null) fallbackCursors.remove(environmentId)
        listStarts.merge(environmentId, 1, Int::plus)
        rt.threadFill.reset(environmentId, frame.optJSONObject("machine")?.optNullableString("nodeId"))
    }

    fun readAgain() = rt.threadFill.refresh()

    /**
     * Whether the threads of a computer or machine that starts over stay on screen until they were read again: it counts its groups, and
     * [leftOut] then says which of them are gone. A machine that left takes its threads along.
     */
    fun keepsRowsOver(environmentId: String, reset: JSONObject): Boolean {
        val current = rt.rpcCoordinator.subscriptionIdForScope(environmentId, "ws:cards:$environmentId")
        if (!sendsOnlyActive(environmentId) || current == null || reset.optNonNullString("subId") != current) return false
        if (reset.optNonNullString("reason") !in STARTS_OVER) return false
        val nodes = rt.frames.localNodeIdToEnvironmentIdSnapshot()
        val node = reset.optJSONObject("machine")?.optNullableString("nodeId")
        synchronized(answers) {
            val answer = answers[environmentId] ?: return false
            if (node == null) answers[environmentId] = Answer() else {
                val machineId = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(node, nodes) ?: node
                answer.complete -= machineId
                answer.ids.removeAll { HostScopedThreadId.parse(it, environmentId).environmentId == machineId }
            }
        }
        return true
    }

    /** Whether the list of this computer has not come yet on this connection. */
    fun isCatchingUp(environmentId: String): Boolean = synchronized(unanswered) { environmentId in unanswered }

    /** Nobody waits for the list of this computer any more. [isHeard]: because it is on the screen. */
    private fun noteAnswer(environmentId: String, isHeard: Boolean = false) = publishUnanswered {
        val isNew = isHeard && heard.add(environmentId)
        remove(environmentId) || isNew
    }

    private fun publishUnanswered(change: HashSet<String>.() -> Boolean) {
        val hosts = rt.allHostsProvider().map { it.environmentId }
        synchronized(unanswered) {
            if (!unanswered.change()) return
            val waits = unanswered.isNotEmpty()
            val answers = hosts.associateWith { it in heard }
            rt.workspaceFlow.update { if (it.awaitsThreads == waits && it.hostAnswers == answers) it else it.copy(awaitsThreads = waits, hostAnswers = answers) }
        }
    }

    fun endOpenRequest(environmentId: String) {
        val subId = rt.rpcCoordinator.subscriptionIdForScope(environmentId, "ws:cards:$environmentId") ?: return
        noteEnded(environmentId, subId)
        rt.unsubscribeOnHost(environmentId, subId)
    }

    /** A new connection knows nothing of the subscriptions of the old one, and can use their ids again. */
    fun startConnection(environmentId: String, socketId: String) {
        if (opening[environmentId] == socketId) return
        forgetConnection(environmentId)
        opening[environmentId] = socketId
        publishUnanswered { add(environmentId) }
    }

    /** The connection is gone, so its list will not come. */
    fun endConnection(environmentId: String) {
        forgetConnection(environmentId)
        noteAnswer(environmentId)
        rt.threadFill.stop(environmentId)
    }

    fun finishConnection(environmentId: String, socketId: String) {
        opening.remove(environmentId, socketId)
    }

    private fun forgetConnection(environmentId: String) {
        held.remove(environmentId)
        opening.remove(environmentId)
        ended.remove(environmentId)
    }

    fun noteEnded(environmentId: String, subId: String) {
        ended.getOrPut(environmentId) { ConcurrentHashMap.newKeySet() }.add(subId)
    }

    /** False for a frame of a cards subscription that this connection has ended: it would mix into the answer that took its place. */
    fun accepts(environmentId: String, rawJson: String): Boolean {
        val old = ended[environmentId] ?: return true
        if (UniFFIPenSocketProxy.extractTopLevelFrameType(rawJson) !in CARDS_SUBSCRIPTION_FRAMES) return true
        if (old.none { rawJson.contains("\"$it\"") }) return true
        val subId = runCatching { JSONObject(rawJson) }.getOrNull()?.optNullableString("subId") ?: return true
        return subId !in old || subId == rt.rpcCoordinator.subscriptionIdForScope(environmentId, "ws:cards:$environmentId")
    }

    /** Sends the request that waited for this hello. Else asks again when the open one asked for less than the hello allows; a request for changes
     * only needs no paging. */
    fun afterHello(environmentId: String) {
        socketOf(environmentId)?.let { if (hasHello(environmentId) && release(environmentId, it)) return }
        val open = asked[environmentId]?.takeIf { it.socketId == socketOf(environmentId) } ?: return
        val page = page(environmentId)
        if (page == open.page || (open.hasCursor && !isOnlyActive(page))) return
        rt.refreshCardsAndBotsInPlace(environmentId)
    }

    fun noteCards(environmentId: String, cards: List<JSONObject>) {
        val isFirst = synchronized(answers) { environmentId in answers }
        if (!isFirst && !rt.threadFill.checksRows) return
        val nodes = rt.frames.localNodeIdToEnvironmentIdSnapshot()
        val ids = cards.map { card ->
            val node = card.optJSONObject("machine")?.optNonNullString("nodeId").orEmpty().trim().ifEmpty { null }
            val owner = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(node, nodes) ?: environmentId
            HostScopedThreadId.format(owner, card.optNonNullString("id").trim())
        }
        synchronized(answers) { answers[environmentId]?.ids?.addAll(ids) }
        rt.threadFill.noteSent(environmentId, ids)
    }

    /**
     * The threads that the whole list did not contain, once it is complete. A linked machine that is slow is named in a later cursor, and its
     * threads stay until then. The thread on screen is not among them, nor one whose group will be read: that says whether it is gone.
     */
    fun leftOut(environmentId: String, frame: JSONObject): List<HostScopedThreadId> {
        val current = rt.rpcCoordinator.subscriptionIdForScope(environmentId, "ws:cards:$environmentId")
        if (!frame.isNull("machine") || current == null || frame.optNonNullString("subId") != current) return emptyList()
        val nodes = rt.frames.localNodeIdToEnvironmentIdSnapshot()
        val remotes = frame.optJSONObject("cursor")?.optJSONArray("remotes") ?: JSONArray()
        val named = List(remotes.length()) { remotes.optJSONObject(it)?.optNullableString("nodeId") }
            .mapNotNull { node -> node?.let { LiveGoatCoreClientProjections.canonicalizeMachineNodeId(it, nodes) } }
        val missing = synchronized(answers) {
            val answer = answers[environmentId] ?: return emptyList()
            val now = (named + environmentId).filterTo(HashSet()) { answer.complete.add(it) }
            if (now.isEmpty()) return emptyList()
            rt.frames.cardsStore.heldCards(environmentId).filterKeys { it !in answer.ids }
                .mapKeys { HostScopedThreadId.parse(it.key, environmentId) }
                .filterKeys { it.environmentId in now && rt.activeThreadIdsByEnv[it.environmentId] != it.threadId }
        }
        val keep = rt.threadFill.keep(environmentId, missing.mapKeys { it.key.compositeId })
        return missing.keys.filter { it.compositeId !in keep }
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
        fallbackCursors.remove(environmentId)
        endConnection(environmentId)
        synchronized(unanswered) { heard.remove(environmentId) }
        rt.threadFill.forget(environmentId)
        synchronized(answers) { answers.remove(environmentId) }
    }

    companion object {
        /** As long as the host gives its own hello (MESH_HELLO_WAIT_SECS). */
        const val HELLO_WAIT_MS = 10_000L
        private const val ROSTER_WAIT_MS = 45_000L
        private val STARTS_OVER = setOf("epoch_changed", "too_far_behind")
        private val CARDS_SUBSCRIPTION_FRAMES = setOf(
            "cards_reset", "card_changed", "cards_changed", "card_removed", "card_page", "cards_caught_up", "group_rollups", "bot_changed", "bot_removed",
            "error",
        )
    }
}
