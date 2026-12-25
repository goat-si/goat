package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.map
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.resolveLiveThreadRuntime

/** The connection to the computer that runs the thread. */
enum class ThreadLink { UP, RECONNECTING, DOWN, SIGN_IN }

/** What the screen says about the connection. [QUIET] says nothing, which is what a healthy thread shows. */
enum class ThreadLinkState { QUIET, LOADING, SYNCING, SLOW, STALE, OFFLINE, RECONNECTING, SIGN_IN, FAILED }

/** [machine] is null when only an id is known. [savedAtMs] is when the messages on screen were last known to be complete. */
data class ThreadLinkPresentation(
    val state: ThreadLinkState = ThreadLinkState.QUIET,
    val machine: String? = null,
    val savedAtMs: Long? = null,
    /** The computer confirmed what shows, and nothing is on its way. */
    val isCurrent: Boolean = true,
)

/** How long the newest page is on its way. */
internal enum class ThreadLoadAge { NONE, FRESH, NOTICEABLE }

internal data class ThreadOpenSignals(
    val link: ThreadLink = ThreadLink.UP,
    /** The connection is gone for longer than a blip. */
    val isDownLong: Boolean = false,
    val load: ThreadLoadAge = ThreadLoadAge.NONE,
    /** The connection itself is slow or gone (`LinkHealth.showSlowNotice`). A list that takes long says nothing about it. */
    val isLinkSlow: Boolean = false,
    val record: ThreadOpenRecord? = null,
    val label: ThreadLinkState = ThreadLinkState.QUIET,
)

/** Blueprint 4.1 and 4.2. */
internal object ThreadOpenTiming {
    const val SKELETON_MS = 150L
    const val SYNCING_MS = 800L
    const val OFFLINE_MS = 5_000L
    const val MIN_LABEL_MS = 600L
}

internal fun threadLink(environmentId: String, thread: ThreadDetailSnapshot?, workspace: WorkspaceSnapshot): ThreadLink {
    val host = workspace.hosts.firstOrNull { it.id == environmentId }
    val connection = workspace.connectionState
    // The app has one connection state, and it is about the active computer. A thread on another one has only its own flag.
    val isActive = host?.isActive ?: (environmentId.isBlank() || connection !is CoreConnectionState.Connected || connection.environmentId == environmentId)
    return when {
        host?.authExpired == true || (isActive && connection is CoreConnectionState.AuthExpired) -> ThreadLink.SIGN_IN
        thread?.isOffline != true && (!isActive || connection is CoreConnectionState.Connected) -> ThreadLink.UP
        isActive && (connection is CoreConnectionState.Connecting || connection is CoreConnectionState.Reconnecting) -> ThreadLink.RECONNECTING
        else -> ThreadLink.DOWN
    }
}

internal fun threadLinkLabel(signals: ThreadOpenSignals, hasContent: Boolean): ThreadLinkState {
    val problem = signals.record?.problem
    return when {
        signals.link == ThreadLink.SIGN_IN || problem == ThreadLoadProblem.SIGN_IN -> ThreadLinkState.SIGN_IN
        problem == ThreadLoadProblem.DELETED -> ThreadLinkState.FAILED
        signals.isDownLong -> if (signals.link == ThreadLink.RECONNECTING) ThreadLinkState.RECONNECTING else ThreadLinkState.OFFLINE
        signals.isLinkSlow -> ThreadLinkState.SLOW
        signals.load != ThreadLoadAge.NONE && !hasContent -> ThreadLinkState.LOADING
        signals.load == ThreadLoadAge.NOTICEABLE -> ThreadLinkState.SYNCING
        signals.load == ThreadLoadAge.FRESH -> ThreadLinkState.QUIET
        // A lost connection says so itself once it is gone long enough. A drop of a second says nothing.
        problem != null && problem != ThreadLoadProblem.CONNECTION_LOST -> if (hasContent) ThreadLinkState.STALE else ThreadLinkState.FAILED
        !hasContent -> ThreadLinkState.LOADING
        else -> ThreadLinkState.QUIET
    }
}

/** Follows one thread: its connection, its load and the label that goes with them, each no sooner than it is worth saying. */
@OptIn(ExperimentalCoroutinesApi::class)
internal fun threadOpenSignals(
    threadKey: String,
    thread: Flow<ThreadDetailSnapshot?>,
    workspace: Flow<WorkspaceSnapshot>,
    isLinkSlow: Flow<Boolean> = flowOf(false),
    nowMs: () -> Long = System::currentTimeMillis,
): Flow<ThreadOpenSignals> {
    val environmentId = HostScopedThreadId.parse(threadKey).environmentId
    val link = combine(thread, workspace) { snapshot, shell -> threadLink(environmentId, snapshot, shell) }.distinctUntilChanged()
    val isDownLong = link.map { it == ThreadLink.DOWN || it == ThreadLink.RECONNECTING }.distinctUntilChanged().flatMapLatest { isDown ->
        if (!isDown) flowOf(false) else flow {
            val down = ThreadLinkClock.downSince(environmentId)?.let { nowMs() - it } ?: ThreadOpenTiming.OFFLINE_MS
            val rest = ThreadOpenTiming.OFFLINE_MS - down.coerceAtLeast(0L)
            if (rest > 0L) {
                emit(false)
                delay(rest)
            }
            emit(true)
        }
    }
    val load = ThreadSyncStore.observe(threadKey).flatMapLatest { isLoading ->
        if (!isLoading) flowOf(ThreadLoadAge.NONE) else flow {
            emit(ThreadLoadAge.FRESH)
            delay(ThreadOpenTiming.SYNCING_MS)
            emit(ThreadLoadAge.NOTICEABLE)
        }
    }
    val signals = combine(link, isDownLong, load, isLinkSlow.distinctUntilChanged(), ThreadOpenStore.observe(threadKey)) { l, down, age, slow, record ->
        ThreadOpenSignals(l, down, age, slow, record)
    }
    val label = combine(signals, thread.map { it.hasContent() }.distinctUntilChanged(), ::threadLinkLabel).distinctUntilChanged().heldLongEnough()
    return combine(signals, label) { now, shown -> now.copy(label = shown) }.distinctUntilChanged()
}

/** A client that says by itself whether a connection is slow. The live one says it through its runtime. */
internal interface SlowLinkSource {
    fun observeSlowLink(environmentId: String): Flow<Boolean>
}

/** Whether the connection to [environmentId] may be called slow. The live client can come later than the screen. */
@OptIn(ExperimentalCoroutinesApi::class)
internal fun observeSlowLink(client: GoatCoreClient, environmentId: String): Flow<Boolean> =
    (client as? SlowLinkSource)?.observeSlowLink(environmentId) ?: client.workspace.map { resolveLiveThreadRuntime(client)?.linkHealth }.distinctUntilChanged()
        .flatMapLatest { it?.observeSlowNotice(environmentId) ?: flowOf(false) }

/** A label that shows stays for [ThreadOpenTiming.MIN_LABEL_MS], so a connection that comes and goes does not flash. */
private fun Flow<ThreadLinkState>.heldLongEnough(): Flow<ThreadLinkState> = flow {
    conflate().collect { state ->
        emit(state)
        if (state != ThreadLinkState.QUIET && state != ThreadLinkState.FAILED) delay(ThreadOpenTiming.MIN_LABEL_MS)
    }
}.distinctUntilChanged()

internal fun threadLinkPresentation(environmentId: String, thread: ThreadDetailSnapshot?, signals: ThreadOpenSignals): ThreadLinkPresentation {
    val record = signals.record
    // Messages the computer confirmed stay current while it is connected, so they are as old as the connection's end.
    val lostAt = if (record?.isUnconfirmed == true || signals.link == ThreadLink.UP) null else ThreadLinkClock.downSince(environmentId)
    val name = thread?.environmentName?.trim()?.takeIf { it.isNotEmpty() && it != environmentId && it != UNNAMED_HOST }
    val isCurrent = signals.link == ThreadLink.UP && signals.load == ThreadLoadAge.NONE && record?.isUnconfirmed != true && record?.problem == null
    return ThreadLinkPresentation(signals.label, name, lostAt ?: record?.savedAtMs, isCurrent)
}

private const val UNNAMED_HOST = "Host"

/** Says each change once. [next] is null when there is nothing new to say. */
internal class ThreadLinkAnnouncer {
    enum class Announcement { LOADING, SLOW, STALE, OFFLINE, UPDATED }

    private var last: Announcement? = null

    /** A load that only starts says nothing for a moment too. Not [isCurrent], that is no update yet. */
    fun next(state: ThreadLinkState, isCurrent: Boolean = true): Announcement? {
        val now = when (state) {
            ThreadLinkState.LOADING -> Announcement.LOADING
            ThreadLinkState.SLOW -> Announcement.SLOW
            ThreadLinkState.STALE -> Announcement.STALE
            ThreadLinkState.OFFLINE -> Announcement.OFFLINE
            ThreadLinkState.QUIET -> Announcement.UPDATED.takeIf { isCurrent && last != null && last != Announcement.UPDATED }
            ThreadLinkState.FAILED -> { last = null; null } // The focus moves to the reason instead.
            ThreadLinkState.SYNCING, ThreadLinkState.RECONNECTING, ThreadLinkState.SIGN_IN -> null
        }
        if (now == null || now == last) return null
        last = now
        return now
    }
}

/**
 * The thread's name while and after it loads: the title of its card, the first prompt, the project, the computer. Null when none
 * of them is known. The core fills a missing title with a plain "Thread", which names nothing.
 */
internal fun threadDisplayTitle(
    title: String, summary: ThreadSummary?, firstPrompt: String?, project: String?, machine: String?,
): String? = sequenceOf(
    summary?.title?.takeUnless { it == UNTITLED },
    title.takeUnless { it == PLACEHOLDER || it == UNTITLED },
    firstPrompt?.lineSequence()?.firstOrNull { it.isNotBlank() }?.trim()?.take(MAX_PROMPT_TITLE),
    project,
    machine?.takeUnless { it == UNNAMED_HOST },
).firstOrNull { !it.isNullOrBlank() }

private const val PLACEHOLDER = "Thread"
private const val UNTITLED = "Untitled thread"
private const val MAX_PROMPT_TITLE = 80
