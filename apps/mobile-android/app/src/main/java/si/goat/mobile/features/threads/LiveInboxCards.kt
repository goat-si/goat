package si.goat.mobile.features.threads

import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectInboxUniFfi
import si.goat.mobile.core.ffi.InboxEvent
import si.goat.mobile.core.ffi.InboxOpenRequest
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.core.ffi.InboxReadiness
import si.goat.mobile.core.ffi.InboxRequestTrack
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.InboxListing
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.features.threads.detail.ThreadOpenRecord
import si.goat.mobile.features.threads.detail.ThreadOpenStore

/** One listed request: how far it is, and what its thread says about it once that was read. */
internal data class InboxCard(
    val track: InboxRequestTrack, val listing: InboxListing, val request: InboxOpenRequest? = null, val held: List<String> = emptyList(),
) {
    /** The request that was read from the thread and is on screen. */
    val loadedRequestId: String? get() = request?.requestId?.takeIf { track.phase == InboxPhase.READY }
}

/**
 * The cards of the Inbox. The shared core decides what each one may do next. This tells it what happens, and reads the thread of a card whose
 * item is only a summary. The thread is subscribed and never observed as a screen does, because that would tell the computer that the person
 * looks at it.
 */
internal class LiveInboxCards(private val runtime: LiveGoatCoreClientRuntime) {
    private class Watch { @Volatile var job: Job? = null }

    /** The key of an answer that may have arrived. The same answer goes again with it. */
    private class Sent(val answer: Int, val key: String)

    private val core = DirectInboxUniFfi
    private val lock = Any()
    private val watches = HashMap<String, Watch>()
    private val unconfirmed = HashMap<String, Sent>()
    private val _cards = MutableStateFlow<Map<String, InboxCard>>(emptyMap())
    val cards: StateFlow<Map<String, InboxCard>> = _cards.asStateFlow()

    /** Takes the newest list. A card that went stays known while it is open or this phone answered it, because an older list can still show it. */
    fun list(listed: Collection<InboxListing>) = synchronized(lock) {
        val before = _cards.value
        val next = LinkedHashMap<String, InboxCard>()
        for (listing in listed) {
            val row = listing.row
            val known = before[row.itemId]
            val track = known?.track ?: core.track()
            val same = known != null && track.isListed && known.listing.row == row
            next[row.itemId] = InboxCard(
                if (same) track else track.on(InboxEvent.Listed(row.requestId, row.readiness, row.revision)) ?: track, listing, known?.request, known?.held.orEmpty(),
            )
        }
        val gone = before.filter { (id, card) ->
            id !in next && (id in watches || card.track.answeredRequestIds.isNotEmpty() || card.track.phase == InboxPhase.SUBMITTING)
        }.mapValues { (_, card) -> if (card.track.isListed) card.copy(track = card.track.on(InboxEvent.Unlisted) ?: card.track) else card }
        _cards.value = gone.entries.toList().takeLast(MAX_GONE).associate { it.toPair() } + next
    }

    /** Also takes a request that no screen shows, such as one of a computer that is away. */
    fun card(listing: InboxListing): InboxCard = synchronized(lock) {
        val row = listing.row
        _cards.value[row.itemId] ?: InboxCard(newTrack(listing), listing).also { card -> _cards.update { it + (row.itemId to card) } }
    }

    private fun newTrack(listing: InboxListing): InboxRequestTrack = core.track().let { track ->
        track.on(InboxEvent.Listed(listing.row.requestId, listing.row.readiness, listing.row.revision)) ?: track
    }

    private fun apply(itemId: String, event: InboxEvent, request: InboxOpenRequest? = null, held: List<String> = emptyList()): Boolean = synchronized(lock) {
        val card = _cards.value[itemId] ?: return false
        val track = card.track.on(event) ?: return false
        val shows = track.requestId != null && track.requestId == card.request?.requestId
        _cards.update { it + (itemId to card.copy(track = track, request = request ?: card.request.takeIf { shows }, held = if (request != null) held else card.held)) }
        true
    }

    fun open(itemId: String) = start(itemId, again = false)
    fun retry(itemId: String) = start(itemId, again = true)

    fun close(itemId: String) = synchronized(lock) {
        watches.remove(itemId)?.job?.cancel()
        val card = _cards.value[itemId] ?: return
        // What was answered here is remembered. Anything else is read again the next time.
        if (card.request == null && card.track.phase == InboxPhase.READY || card.track.answeredRequestIds.isNotEmpty() || card.track.phase == InboxPhase.SUBMITTING) return
        _cards.update { it + (itemId to InboxCard(newTrack(card.listing), card.listing)) }
    }

    private fun start(itemId: String, again: Boolean) {
        val watch = Watch()
        // One that may be a call of a script is complete in the list, except for which call it is. A hand-off can come without what to do and where.
        var readsThread = false
        synchronized(lock) {
            val card = _cards.value[itemId] ?: return
            // A card that was read before, or closed while it was loading, is followed again.
            val meta = card.listing.meta
            readsThread = card.request == null && (meta.isSingleCall || meta.rawKind == "handoff" && meta.handoffLocation == null)
            val resumes = itemId !in watches && (card.request != null || card.track.phase == InboxPhase.LOADING || readsThread)
            if (!apply(itemId, InboxEvent.Load) && !resumes) return
            watches.put(itemId, watch)?.job?.cancel()
        }
        val readsAgain = again || readsThread
        watch.job = runtime.scope.launch { follow(itemId, watch, readsAgain) }
        // Closed while it was starting.
        if (synchronized(lock) { watches[itemId] !== watch }) watch.job?.cancel()
    }

    /** Reads the request of a summary before it is answered, for as long as [use] takes. A card that is open anyway stays open. */
    suspend fun <T> withLoaded(itemId: String, use: suspend (loadedRequestId: String?) -> T): T {
        val isOpen = synchronized(lock) { itemId in watches }
        open(itemId)
        try {
            return use(withTimeoutOrNull(LOAD_WAIT_MS) { cards.first { it[itemId]?.track?.phase !in WAITING }[itemId]?.loadedRequestId })
        } finally {
            if (!isOpen) close(itemId)
        }
    }

    /**
     * Sends one answer to [requestId]. The card has to take it first, so a request is answered once, and never one that is not on screen.
     * [answer] tells two answers apart: only the same one goes again with the key of one that may have arrived.
     */
    suspend fun submit(itemId: String, requestId: String, keepsOpen: Boolean, answer: Int, send: suspend (key: String) -> CoreActionResult): CoreActionResult {
        val key = synchronized(lock) {
            val again = unconfirmed.remove(itemId)?.takeIf { it.answer == answer && _cards.value[itemId]?.track?.isUnconfirmed == true }
            if (!apply(itemId, InboxEvent.Submit(requestId))) return INBOX_REQUEST_CLOSED
            again?.key ?: "crq-${UUID.randomUUID()}"
        }
        fun failed(reason: String?) = synchronized(lock) {
            apply(itemId, InboxEvent.Failed(core.answerFailure(reason)))
            if (_cards.value[itemId]?.track?.isUnconfirmed == true) unconfirmed[itemId] = Sent(answer, key)
        }
        val result = try {
            send(key)
        } catch (failure: Throwable) {
            failed(null)
            throw failure
        }
        when (result) {
            CoreActionResult.Accepted -> apply(itemId, InboxEvent.Accepted(keepsOpen))
            is CoreActionResult.QueuedOffline -> {
                apply(itemId, InboxEvent.Accepted(keepsOpen = false))
                runtime.scope.launch { reopenWhenRefused(itemId, requestId, result.outboxId) }
            }
            is CoreActionResult.Unavailable -> failed(null)
            is CoreActionResult.Rejected -> failed(result.reason ?: "refused")
        }
        return result
    }

    /** The computer can still refuse an answer that was saved while it was away. */
    private suspend fun reopenWhenRefused(itemId: String, requestId: String, outboxId: String) {
        val notices = runtime.outboxSync.notices
        combine(notices.refused, notices.waiting) { refused, waiting -> refused.any { it.entryId == outboxId } to (outboxId in waiting) }
            .first { (isRefused, waits) -> isRefused || !waits }
        // An answer leaves the queue a moment before its refusal is known.
        if (withTimeoutOrNull(REFUSAL_WAIT_MS) { notices.refused.first { all -> all.any { it.entryId == outboxId } } } != null) apply(itemId, InboxEvent.Reopened(requestId))
    }

    private suspend fun follow(itemId: String, watch: Watch, again: Boolean) = coroutineScope {
        val row = _cards.value[itemId]?.listing?.row ?: return@coroutineScope
        val thread = HostScopedThreadId(row.ownerId, row.threadId)
        val key = thread.compositeId
        val flow = runtime.threadFlows.getOrPut(key) { MutableStateFlow(runtime.defaultThreadSnapshot(key)) }
        ask(thread, again || !ThreadLogNotes.hasNotes(thread.threadId))
        val settled = MutableStateFlow(0)
        val pagesRead = MutableStateFlow(0)
        var settling: Job? = null
        var pageAsked = -1
        var wasConnected = runtime.isConnected(thread.environmentId)
        var readAt = -1L
        var open = emptyList<InboxOpenRequest>()
        combine(flow, ThreadOpenStore.observe(key), ThreadLogNotes.version, combine(pagesRead, cards) { pages, _ -> pages }, settled) { snapshot, record, version, pages, _ ->
            Seen(snapshot, record, version, pages)
        }.collect { seen ->
            if (synchronized(lock) { watches[itemId] !== watch }) return@collect
            val connected = runtime.isConnected(thread.environmentId)
            if (connected && !wasConnected) ask(thread, again = false)
            wasConnected = connected
            val card = _cards.value[itemId]?.takeIf { it.track.isListed } ?: return@collect
            if (readAt != seen.version) {
                readAt = seen.version
                open = core.openRequests(ThreadLogNotes.openRequestLines(thread.threadId))
            }
            fun held(id: String) = seen.snapshot?.pendingResends?.firstOrNull { it.requestId == id }?.heldInputs.orEmpty().map { it.text }
            fun show(request: InboxOpenRequest) = apply(itemId, InboxEvent.Loaded(request.requestId, request.readiness), request, held(request.requestId))
            val listed = card.listing.row
            val matched = core.matchRequest(
                listed.requestId, listed.facts.kind, listOf(card.listing.item.title, card.listing.item.summary), open, card.track.requestId, card.track.answeredRequestIds,
            )?.let { id -> open.first { it.requestId == id } }
            // Saved messages can name a request that closed since, so only an exact id counts before the computer answered.
            val found = matched?.takeIf { seen.isFresh || it.requestId == listed.requestId || it.requestId == card.track.requestId }
            when (card.track.phase) {
                InboxPhase.READY -> {
                    val shown = open.firstOrNull { it.requestId == card.track.requestId }
                    val id = card.track.requestId.orEmpty()
                    if (shown != null) {
                        if (shown != card.request || held(id) != card.held) show(shown)
                    } else if (card.request != null && (ThreadLogNotes.isResolved(thread.threadId, id) || ThreadLogNotes.knowsOpenRequests(thread.threadId))) {
                        apply(itemId, InboxEvent.LoadedNothing)
                    }
                }
                InboxPhase.STALE, InboxPhase.RESOLVED ->
                    // Another request must not take the place of an answered one under a finger that is about to tap.
                    if (found == null) {
                        settling?.cancel()
                        settling = null
                    } else if (settling == null) {
                        settling = launch {
                            delay(SETTLE_MS)
                            settling = null
                            apply(itemId, InboxEvent.Load)
                            settled.update { it + 1 }
                        }
                    }
                InboxPhase.LOADING, InboxPhase.UNREACHABLE -> {
                    if (found != null && found.readiness != InboxReadiness.NEEDS_LOADING) {
                        apply(itemId, InboxEvent.Load)
                        show(found)
                        return@collect
                    }
                    val mayBeOlder = found != null || !ThreadLogNotes.knowsOpenRequests(thread.threadId)
                    when {
                        seen.open?.problem != null || !connected -> apply(itemId, InboxEvent.LoadFailed)
                        !seen.isFresh -> apply(itemId, InboxEvent.Load)
                        mayBeOlder && seen.snapshot?.hasMoreHistory == true && seen.pagesRead < MAX_OLDER_PAGES -> {
                            apply(itemId, InboxEvent.Load)
                            if (pageAsked != seen.pagesRead) {
                                pageAsked = seen.pagesRead
                                launch {
                                    runtime.loadOlderThreadHistory(key)
                                    pagesRead.update { it + 1 }
                                }
                            }
                        }
                        mayBeOlder -> apply(itemId, InboxEvent.LoadFailed)
                        else -> apply(itemId, InboxEvent.LoadedNothing)
                    }
                }
                else -> Unit
            }
        }
    }

    private class Seen(val snapshot: ThreadDetailSnapshot?, val open: ThreadOpenRecord?, val version: Long, val pagesRead: Int) {
        /** The computer sent the thread's newest messages. */
        val isFresh: Boolean get() = open != null && open.savedAtMs != null && !open.isUnconfirmed && open.problem == null
    }

    private fun CoroutineScope.ask(thread: HostScopedThreadId, again: Boolean) {
        if (!runtime.isConnected(thread.environmentId)) return
        val loader = runtime.outboxSync.openLoader.also { it.attach(runtime) }
        val needsPage = loader.needsPage(thread.compositeId)
        if (needsPage) ThreadOpenStore.loading(thread.compositeId)
        runtime.ensureThreadSubscribed(thread, loadInitialPage = true)
        runtime.evictIdleThreadFlowsIfNeeded()
        val isConfirmed = ThreadOpenStore.get(thread.compositeId)?.let { it.savedAtMs != null && !it.isUnconfirmed } == true
        if (!needsPage && (again || !isConfirmed)) launch { loader.reload(thread) }
    }

    internal companion object {
        /** How long the card of an answered request stays closed before the next one of its thread may show. */
        private const val SETTLE_MS = 5_000L
        private const val MAX_OLDER_PAGES = 8
        private const val MAX_GONE = 64
        private const val LOAD_WAIT_MS = 15_000L
        private const val REFUSAL_WAIT_MS = 5_000L
        private val WAITING = setOf(InboxPhase.NEEDS_LOADING, InboxPhase.LOADING)
        val INBOX_REQUEST_CLOSED = CoreActionResult.Rejected("This decision is no longer available to answer. Open its thread to continue.", reason = "request_not_found")
    }
}
