package si.goat.mobile.core.transport

import java.util.concurrent.ConcurrentHashMap
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectSideChatsUniFfi
import si.goat.mobile.core.ffi.RustLastSideChat
import si.goat.mobile.core.ffi.RustSideChatCard
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus

/** Finds the side chat a main thread goes back to, over the live connections. */
internal class LiveSideChats(private val runtime: LiveGoatCoreClientRuntime) {
    private class Last(val id: String, val openedAtMs: Long)
    private class Held(val key: String, val card: RustSideChatCard)

    /** The side chat opened last for each main thread, while the app runs. After a restart the cards decide. */
    private val lastOpened = ConcurrentHashMap<String, Last>()

    fun opened(main: HostScopedThreadId, sideChatId: String) { lastOpened[main.compositeId] = Last(sideChatId, runtime.clockMs()) }

    /**
     * The side chat of [threadKey] to go back to, or null when it has none. The rule is the core's `resume_side_chat`. Fails when the phone
     * cannot know, so that nobody gets a new side chat in place of the one they left.
     */
    suspend fun resumable(threadKey: String): CoreValueResult<String?> {
        val scoped = runtime.resolveScopedThreadId(threadKey)
        val main = if (scoped.environmentId.isBlank()) HostScopedThreadId(runtime.activeEnvironmentId.orEmpty(), scoped.threadId) else scoped
        val last = lastOpened[main.compositeId]
        val sides = held(main)
        last?.let { sides[it.id] }?.takeIf { !it.card.isArchived }?.let { return CoreValueResult.Success(it.key) }
        val (host, machine) = runtime.resolveTransportAndMachine(main.environmentId)
        if (host == null || !runtime.attachedSockets.containsKey(host)) return CoreValueResult.Failure(LiveLaunchedThreads.NOT_CONNECTED, isUnavailable = true)
        val sendsOnlyActive = runtime.firstCards.sendsOnlyActive(host)
        if (!runtime.firstCards.hasHello(host) || !(sendsOnlyActive || runtime.workspaceFlow.value.hostAnswers[host] == true)) {
            return CoreValueResult.Failure(LiveLaunchedThreads.NOT_LOADED, isUnavailable = true)
        }
        if (sendsOnlyActive) when (val read = read(main, host, machine?.optString("nodeId")?.ifBlank { null })) {
            is CoreValueResult.Failure -> return read
            is CoreValueResult.Success -> sides += read.value
        }
        val hadCard = last != null && (sendsOnlyActive || runtime.clockMs() - last.openedAtMs >= CARD_WAIT_MS)
        val id = DirectSideChatsUniFfi.resume(
            main.threadId, main.environmentId, sides.values.map { it.card }, last?.let { RustLastSideChat(it.id, hadCard) },
        ) ?: return CoreValueResult.Success(null)
        opened(main, id)
        return CoreValueResult.Success(sides[id]?.key ?: HostScopedThreadId.format(main.environmentId, id))
    }

    private fun held(main: HostScopedThreadId): HashMap<String, Held> {
        val found = HashMap<String, Held>()
        val sides = runtime.frames.threadsListMetadata.value.values.filter { isSideOf(it, main) }
        if (sides.isEmpty()) return found
        val threads = runtime.workspaceFlow.value.threads.associateBy { it.id }
        for (side in sides) threads[side.threadId]?.let { add(it, side, main, found) }
        return found
    }

    /**
     * Reads the threads under the main thread on its machine. A computer that sends only active cards first leaves idle side chats out. Their
     * cards join the thread cards, so the side chat has its header, and the computer keeps them up to date.
     */
    private suspend fun read(main: HostScopedThreadId, host: String, nodeId: String?): CoreValueResult<Map<String, Held>> {
        val found = HashMap<String, Held>()
        var before: String? = null
        do {
            val answer = when (val page = runtime.askForSheetPage(host, JSONObject(DirectSideChatsUniFfi.pageJson(main.threadId, nodeId, before)))) {
                is CoreValueResult.Failure -> return if (DirectSideChatsUniFfi.isEmptyPage(page.message)) CoreValueResult.Success(found) else page
                is CoreValueResult.Success -> page.value
            }
            val cards = answer.cards.filter { !it.isNull("sideChatOf") }
            for (card in cards) {
                val thread = runtime.readSheetCard(host, card) ?: continue
                thread.metadata?.takeIf { isSideOf(it, main) }?.let { add(thread.thread, it, main, found) }
            }
            val socketId = runtime.attachedSockets[host]?.socketId
            if (cards.isNotEmpty() && socketId != null) {
                runtime.frames.handleInboundFrame(host, socketId, JSONObject().put("type", "cards_changed").put("cards", JSONArray(cards)).toString())
            }
            val next = answer.before
            val goesOn = next != null && next != before
            before = next
        } while (goesOn)
        return CoreValueResult.Success(found)
    }

    private fun isSideOf(side: ThreadListItemMetadata, main: HostScopedThreadId) =
        side.sideChatOfThreadId?.let { runtime.resolveScopedThreadId(HostScopedThreadId.format(main.environmentId, HostScopedThreadId.parse(it).threadId)).threadId } == main.threadId

    private fun add(thread: ThreadSummary, side: ThreadListItemMetadata, main: HostScopedThreadId, into: HashMap<String, Held>) {
        val own = runtime.resolveScopedThreadId(HostScopedThreadId.format(side.environmentId, HostScopedThreadId.parse(side.threadId).threadId))
        if (own.environmentId != main.environmentId) return
        val card = RustSideChatCard(own.threadId, own.environmentId, main.threadId, thread.isArchived, hasConversation(thread, side), side.createdAtEpochMs)
        into[own.threadId] = Held(thread.id, card)
    }

    private fun hasConversation(thread: ThreadSummary, details: ThreadListItemMetadata): Boolean {
        val asked = details.lastPromptEpochMs
        return thread.lastMessagePreview.isNotBlank() || thread.isRunning || details.hasActiveRun || details.status == ThreadListStatus.FAILED ||
            (asked != null && asked > (details.createdAtEpochMs ?: Long.MIN_VALUE))
    }

    private companion object {
        /** A card that is not here by then is not on the way any more. */
        const val CARD_WAIT_MS = 30_000L
    }
}
