package si.goat.mobile.features.threads

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.features.inbox.InboxRequestState
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.threads.detail.ThreadOpenRecord
import si.goat.mobile.features.threads.detail.ThreadOpenStore

internal data class InboxRequestLoad(val state: InboxRequestState, val request: InboxThreadRequest? = null)

/**
 * Reads the thread of an open Inbox card, whose item is only a summary, and keeps the request behind it. The thread is subscribed and never
 * observed as a screen does, because that would tell the computer that the person looks at it.
 */
internal class LiveInboxRequestLoader(private val runtime: LiveGoatCoreClientRuntime) {
    private class Watch { @Volatile var job: Job? = null }

    private val watches = HashMap<String, Watch>()
    private val _loads = MutableStateFlow<Map<String, InboxRequestLoad>>(emptyMap())
    val loads: StateFlow<Map<String, InboxRequestLoad>> = _loads.asStateFlow()

    fun open(itemId: String) = start(itemId, again = false)
    fun retry(itemId: String) = start(itemId, again = true)

    fun close(itemId: String) {
        val watch = synchronized(watches) { watches.remove(itemId) }
        watch?.job?.cancel()
        _loads.update { it - itemId }
    }

    private fun start(itemId: String, again: Boolean) {
        val meta = runtime.inboxResolutionMeta(itemId) ?: return
        if (meta.responseCapability != InboxResponseCapability.OTHER || LiveInboxThreadRequests.isOwnerOnly(meta.requestId)) return
        val watch = Watch()
        val before = synchronized(watches) {
            val running = watches[itemId]
            if (running != null && !again) return
            watches[itemId] = watch
            running
        }
        before?.job?.cancel()
        publish(itemId, watch, InboxRequestLoad(InboxRequestState.LOADING))
        watch.job = runtime.scope.launch { follow(itemId, watch, again) }
        // Closed while it was starting.
        if (synchronized(watches) { watches[itemId] !== watch }) watch.job?.cancel()
    }

    private fun publish(itemId: String, watch: Watch, load: InboxRequestLoad) = synchronized(watches) {
        if (watches[itemId] === watch) _loads.update { if (it[itemId] == load) it else it + (itemId to load) }
    }

    private suspend fun follow(itemId: String, watch: Watch, again: Boolean) = coroutineScope {
        val meta = runtime.inboxResolutionMeta(itemId)
        if (meta == null || meta.threadId.isBlank()) return@coroutineScope publish(itemId, watch, InboxRequestLoad(InboxRequestState.FAILED))
        val thread = HostScopedThreadId(meta.remoteMachineNodeId ?: meta.environmentId, meta.threadId)
        val key = thread.compositeId
        val flow = runtime.threadFlows.getOrPut(key) { MutableStateFlow(runtime.defaultThreadSnapshot(key)) }
        ask(thread, again)
        val released = MutableStateFlow<String?>(null)
        val pagesRead = MutableStateFlow(0)
        var kept: String? = null
        var leaving: Job? = null
        var pageAsked = -1
        var wasConnected = runtime.isConnected(thread.environmentId)
        combine(flow, ThreadOpenStore.observe(key), ThreadLogNotes.version, released, pagesRead) { snapshot, open, _, free, pages -> Seen(snapshot, open, free, pages) }.collect { seen ->
            val now = runtime.inboxResolutionMeta(itemId) ?: return@collect
            val connected = runtime.isConnected(thread.environmentId)
            if (connected && !wasConnected) ask(thread, again = false)
            wasConnected = connected
            if (kept != null && kept == seen.released) {
                kept = null
                leaving = null
                released.value = null
            }
            val requests = LiveInboxThreadRequests.of(thread.threadId, seen.snapshot)
            val keptId = kept
            if (keptId != null && requests.none { it.requestId == keptId }) {
                // It was answered. Another request must not take its place under a finger that is about to tap.
                if (leaving == null) {
                    leaving = launch {
                        delay(SETTLE_MS)
                        released.value = keptId
                    }
                }
                return@collect publish(itemId, watch, InboxRequestLoad(InboxRequestState.LOADING))
            }
            // It is still open, for example after the thread was read again.
            leaving?.cancel()
            leaving = null
            val item = runtime.workspaceFlow.value.inboxItems.firstOrNull { it.id == itemId }
            val match = when {
                keptId != null -> requests.first { it.requestId == keptId }
                // Saved messages can name a request that closed since, so only an exact id counts before the computer answered.
                now.requestId.isNotBlank() || seen.isFresh -> LiveInboxThreadRequests.match(now, item?.title.orEmpty(), item?.summary.orEmpty(), requests)
                else -> null
            }
            if (match != null && match.isComplete) {
                kept = match.requestId
                val load = if (LiveInboxThreadRequests.isOwnerOnly(match.requestId)) InboxRequestLoad(InboxRequestState.OWNER_ONLY) else InboxRequestLoad(InboxRequestState.READY, match)
                return@collect publish(itemId, watch, load)
            }
            val mayBeOlder = match != null || !ThreadLogNotes.knowsOpenRequests(thread.threadId)
            val state = when {
                seen.open?.problem != null || !connected -> InboxRequestState.FAILED
                !seen.isFresh -> InboxRequestState.LOADING
                mayBeOlder && seen.snapshot?.hasMoreHistory == true && seen.pagesRead < MAX_OLDER_PAGES -> {
                    if (pageAsked != seen.pagesRead) {
                        pageAsked = seen.pagesRead
                        launch {
                            runtime.loadOlderThreadHistory(key)
                            pagesRead.update { it + 1 }
                        }
                    }
                    InboxRequestState.LOADING
                }
                else -> InboxRequestState.FAILED
            }
            publish(itemId, watch, InboxRequestLoad(state))
        }
    }

    private class Seen(val snapshot: ThreadDetailSnapshot?, val open: ThreadOpenRecord?, val released: String?, val pagesRead: Int) {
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

    private companion object {
        /** How long the card of an answered request stays closed before the next one of its thread may show. */
        const val SETTLE_MS = 5_000L
        const val MAX_OLDER_PAGES = 3
    }
}
