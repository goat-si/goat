package si.goat.mobile.features.adaptive.palette

import si.goat.mobile.core.models.ThreadSummary
import java.util.WeakHashMap

private const val SEARCHED_PULL_REQUEST_TITLES: Int = 3
private const val DISMISSED_PR_SOURCE: String = "stack-dismissed"

/**
 * Extra rows past the display limit reserved for a slower environment's top message matches.
 *
 * Ported from `packages/client-runtime/src/state/threadSearch.ts:291`.
 */
const val PALETTE_SHOWN_LATE_ROOM: Int = 3

/**
 * Distinction between an older server omitting `latestUserAuthoredMessageAt`, a server explicitly
 * reporting `null` (no user-authored messages yet), and an authored message timestamp in epoch ms.
 *
 * Ported from `packages/goat2-client/src/shared/threadSort.ts:137-174`.
 */
sealed interface AuthoredTimestamp {
    /** Older server omitted the field; fall back to [ThreadSearchShell.latestUserMessageAtMs]. */
    data object Omitted : AuthoredTimestamp

    /** Server reported no user-authored messages; fall back to creation time. */
    data object None : AuthoredTimestamp

    /** Server reported the user's latest authored message timestamp (epoch ms). */
    data class At(val epochMs: Long) : AuthoredTimestamp
}

/**
 * Snapshot metadata attached to a [ThreadPullRequestLink].
 *
 * Ported from `packages/goat2-client/src/shared/threadPullRequests.ts:9`.
 */
data class ThreadPullRequestSnapshot(
    val title: String,
    val updatedAtMs: Long? = null,
)

/**
 * Linked pull request record on a thread shell.
 *
 * Ported from `packages/goat2-client/src/shared/threadPullRequests.ts:3-10`.
 */
data class ThreadPullRequestLink(
    val number: Int,
    val repository: String,
    val url: String,
    val source: String = "",
    val linkedAtMs: Long = 0L,
    val snapshot: ThreadPullRequestSnapshot? = null,
)

/**
 * Minimal pull request reference (branch PR or legacy single linked PR).
 *
 * Ported from `packages/goat2-client/src/shared/threadPullRequests.ts:12-16`.
 */
data class ThreadLinkedPullRequest(
    val number: Int,
    val repository: String,
    val url: String,
)

/**
 * Thread shell fields read by [threadSearchSubject]. Time values are epoch milliseconds.
 *
 * Ported from `packages/client-runtime/src/state/threadSearch.ts:205-217`.
 */
data class ThreadSearchShell(
    val environmentId: String,
    val id: String,
    val title: String,
    val branch: String? = null,
    val createdAtMs: Long? = null,
    val updatedAtMs: Long? = null,
    val latestUserMessageAtMs: Long? = null,
    val latestUserAuthoredMessageAt: AuthoredTimestamp = AuthoredTimestamp.Omitted,
    val opens: ThreadOpenStats? = null,
    val pullRequests: List<ThreadPullRequestLink> = emptyList(),
    val linkedPullRequest: ThreadLinkedPullRequest? = null,
    val branchPullRequest: ThreadLinkedPullRequest? = null,
)

/**
 * Tracks client-side thread opens by this client's clock so quick switches stay ranked locally
 * while server open RPCs are deduplicated within [THREAD_OPEN_DEDUPE_MS].
 *
 * Ported from `packages/client-runtime/src/state/threadSearch.ts:24-46`.
 */
class ThreadOpenTracker {
    private val lock = Any()
    private val sentThreadOpens = HashMap<String, Long>()
    private val localThreadOpens = HashMap<String, Long>()
    private var version: Long = 0L

    /**
     * Records that this client opened `(environmentId, threadId)` at [nowMs] and returns `true`
     * when the open should be sent to the server (i.e. not deduplicated within
     * [THREAD_OPEN_DEDUPE_MS]).
     */
    fun claimThreadOpen(environmentId: String, threadId: String, nowMs: Long): Boolean {
        val key = "$environmentId:$threadId"
        synchronized(lock) {
            localThreadOpens[key] = nowMs
            version += 1L
            val lastSent = sentThreadOpens[key]
            if (lastSent != null && nowMs - lastSent < THREAD_OPEN_DEDUPE_MS) {
                return false
            }
            sentThreadOpens[key] = nowMs
            return true
        }
    }

    internal fun localOpenedAt(environmentId: String, threadId: String): Long? {
        val key = "$environmentId:$threadId"
        synchronized(lock) {
            return localThreadOpens[key]
        }
    }

    internal fun currentVersion(): Long {
        synchronized(lock) {
            return version
        }
    }

    fun clear() {
        synchronized(lock) {
            sentThreadOpens.clear()
            localThreadOpens.clear()
            version += 1L
        }
    }
}

/**
 * Shared default [ThreadOpenTracker] used when callers omit an explicit tracker.
 */
val DefaultThreadOpenTracker: ThreadOpenTracker = ThreadOpenTracker()

/**
 * Records that this client opened `(environmentId, threadId)` at [nowMs] in
 * [DefaultThreadOpenTracker] and returns whether the open should be sent to the server.
 *
 * Ported from `packages/client-runtime/src/state/threadSearch.ts:37-46`.
 */
fun claimThreadOpen(environmentId: String, threadId: String, nowMs: Long): Boolean =
    DefaultThreadOpenTracker.claimThreadOpen(environmentId, threadId, nowMs)

/**
 * Builds the searchable pull requests list for a thread: every visible PR matches by number and
 * references, while only the newest [SEARCHED_PULL_REQUEST_TITLES] match by title.
 *
 * Ported from `packages/goat2-client/src/shared/threadPullRequests.ts:51-73`.
 */
fun threadSearchPullRequests(
    pullRequests: List<ThreadPullRequestLink>,
    linkedPullRequest: ThreadLinkedPullRequest? = null,
    branchPullRequest: ThreadLinkedPullRequest? = null,
): List<ThreadSearchPullRequest> {
    fun entry(number: Int, repository: String, url: String, title: String?): ThreadSearchPullRequest =
        ThreadSearchPullRequest(
            number = number,
            title = title,
            references = listOf("$repository#$number", url),
        )

    val result = ArrayList<ThreadSearchPullRequest>(pullRequests.size + 2)
    if (branchPullRequest != null) {
        result.add(
            entry(
                number = branchPullRequest.number,
                repository = branchPullRequest.repository,
                url = branchPullRequest.url,
                title = null,
            ),
        )
    }
    if (pullRequests.isNotEmpty()) {
        val visible = pullRequests.filter { it.source != DISMISSED_PR_SOURCE }
        val newestFirst = visible.sortedWith(
            Comparator { left, right ->
                val rightTs = right.snapshot?.updatedAtMs ?: right.linkedAtMs
                val leftTs = left.snapshot?.updatedAtMs ?: left.linkedAtMs
                rightTs.compareTo(leftTs)
            },
        )
        newestFirst.forEachIndexed { index, link ->
            result.add(
                entry(
                    number = link.number,
                    repository = link.repository,
                    url = link.url,
                    title = if (index < SEARCHED_PULL_REQUEST_TITLES) link.snapshot?.title else null,
                ),
            )
        }
        return result
    }
    if (linkedPullRequest != null) {
        result.add(
            entry(
                number = linkedPullRequest.number,
                repository = linkedPullRequest.repository,
                url = linkedPullRequest.url,
                title = null,
            ),
        )
    }
    return result
}

private data class CachedSubjectEntry(
    val projectTitle: String?,
    val environmentLabel: String?,
    val tracker: ThreadOpenTracker,
    val opensVersion: Long,
    val subject: ThreadSearchSubject,
)

private val subjectCacheLock = Any()
private val subjectCache = WeakHashMap<ThreadSearchShell, CachedSubjectEntry>()

private fun resolveThreadActivityAt(thread: ThreadSearchShell): Long? =
    when (val authored = thread.latestUserAuthoredMessageAt) {
        is AuthoredTimestamp.At -> authored.epochMs
        AuthoredTimestamp.None -> thread.createdAtMs ?: thread.updatedAtMs
        AuthoredTimestamp.Omitted ->
            thread.latestUserMessageAtMs ?: thread.updatedAtMs ?: thread.createdAtMs
    }

private fun buildThreadSearchSubject(
    thread: ThreadSearchShell,
    projectTitle: String?,
    environmentLabel: String?,
    tracker: ThreadOpenTracker,
): ThreadSearchSubject {
    val activityAt = resolveThreadActivityAt(thread)
    val localOpenedAt = tracker.localOpenedAt(thread.environmentId, thread.id)
    val serverOpenedAt = thread.opens?.openedAt ?: 0L
    val opens = if (localOpenedAt != null && localOpenedAt > serverOpenedAt) {
        val existing = thread.opens
        if (existing != null) {
            existing.copy(openedAt = localOpenedAt)
        } else {
            ThreadOpenStats(openedAt = localOpenedAt, score = 1.0, picks = emptyList())
        }
    } else {
        thread.opens
    }
    return ThreadSearchSubject(
        id = thread.id,
        title = thread.title,
        branch = thread.branch,
        projectTitle = projectTitle,
        environmentLabel = environmentLabel,
        pullRequests = threadSearchPullRequests(
            pullRequests = thread.pullRequests,
            linkedPullRequest = thread.linkedPullRequest,
            branchPullRequest = thread.branchPullRequest,
        ),
        activityAt = activityAt,
        opens = opens,
    )
}

/**
 * Builds and caches the [ThreadSearchSubject] that palettes rank a [ThreadSearchShell] by.
 * Pass [environmentLabel] only when two or more environments are active.
 *
 * Ported from `packages/client-runtime/src/state/threadSearch.ts:223-280`.
 */
fun threadSearchSubject(
    thread: ThreadSearchShell,
    projectTitle: String?,
    environmentLabel: String? = null,
    tracker: ThreadOpenTracker = DefaultThreadOpenTracker,
): ThreadSearchSubject {
    val version = tracker.currentVersion()
    synchronized(subjectCacheLock) {
        val cached = subjectCache[thread]
        if (
            cached != null &&
            cached.projectTitle == projectTitle &&
            cached.environmentLabel == environmentLabel &&
            cached.tracker === tracker &&
            cached.opensVersion == version
        ) {
            return cached.subject
        }
    }
    val subject = buildThreadSearchSubject(thread, projectTitle, environmentLabel, tracker)
    synchronized(subjectCacheLock) {
        subjectCache[thread] = CachedSubjectEntry(
            projectTitle = projectTitle,
            environmentLabel = environmentLabel,
            tracker = tracker,
            opensVersion = version,
            subject = subject,
        )
    }
    return subject
}

/**
 * Convenience builder adapting Android's [ThreadSummary] into a [ThreadSearchSubject].
 * Pass [environmentLabel] only when two or more environments are active.
 *
 * Adapts `packages/client-runtime/src/state/threadSearch.ts:223-280` for [ThreadSummary].
 */
fun threadSearchSubject(
    thread: ThreadSummary,
    projectTitle: String? = thread.projectName.ifBlank { null },
    environmentLabel: String? = null,
    tracker: ThreadOpenTracker = DefaultThreadOpenTracker,
): ThreadSearchSubject {
    val localOpenedAt = if (thread.environmentId.isNotEmpty()) {
        tracker.localOpenedAt(thread.environmentId, thread.id)
    } else {
        null
    }
    val opens = localOpenedAt?.let {
        ThreadOpenStats(openedAt = it, score = 1.0, picks = emptyList())
    }
    val pullRequests = thread.pullRequestNumber?.let { number ->
        listOf(ThreadSearchPullRequest(number = number))
    }.orEmpty()
    return ThreadSearchSubject(
        id = thread.id,
        title = thread.title,
        branch = null,
        projectTitle = projectTitle,
        environmentLabel = environmentLabel,
        pullRequests = pullRequests,
        activityAt = thread.updatedEpochMs.takeIf { it > 0L },
        opens = opens,
    )
}

/**
 * Message result keys in the order a search box last showed them for [query].
 *
 * Ported from `packages/client-runtime/src/state/threadSearch.ts:283-288`.
 */
data class ShownOrder(
    val query: String,
    val keys: List<String>,
    val shown: Int,
)

/**
 * Keeps already-shown message rows in place so late-arriving environments cannot jump the
 * pointer or keyboard target, while allowing up to [PALETTE_SHOWN_LATE_ROOM] extra rows past
 * [limit] for late best matches. Returns [previous] unchanged (same reference) when nothing moved.
 *
 * Ported from `packages/client-runtime/src/state/threadSearch.ts:298-324`.
 */
fun nextShownOrder(
    previous: ShownOrder?,
    query: String,
    ranked: List<String>,
    limit: Int,
): ShownOrder {
    val clampedLimit = maxOf(0, limit)
    if (previous == null || previous.query != query) {
        return ShownOrder(
            query = query,
            keys = ranked,
            shown = minOf(clampedLimit, ranked.size),
        )
    }
    val listed = ranked.toHashSet()
    val previouslyShown = previous.shown.coerceIn(0, previous.keys.size)
    val kept = previous.keys.subList(0, previouslyShown).filter { it in listed }
    val held = kept.toHashSet()
    val seen = previous.keys.toHashSet()
    val rest = ranked.filter { it !in held }
    val arrived = rest.count { it !in seen }
    val keys = ArrayList<String>(kept.size + rest.size).apply {
        addAll(kept)
        addAll(rest)
    }
    val maxWithLateRoom = if (clampedLimit > Int.MAX_VALUE - PALETTE_SHOWN_LATE_ROOM) {
        Int.MAX_VALUE
    } else {
        clampedLimit + PALETTE_SHOWN_LATE_ROOM
    }
    val grown = kept.size + minOf(arrived, PALETTE_SHOWN_LATE_ROOM)
    val shown = minOf(keys.size, minOf(maxWithLateRoom, maxOf(clampedLimit, grown)))
    val unchanged =
        shown == previous.shown &&
            keys.size == previous.keys.size &&
            keys == previous.keys
    return if (unchanged) previous else ShownOrder(query = query, keys = keys, shown = shown)
}

/**
 * Settled message-search results for [query].
 *
 * Ported from `packages/client-runtime/src/state/threadSearch.ts:326-329`.
 */
data class SettledThreadSearch<T>(
    val query: String,
    val matches: List<T>,
)

/**
 * Keeps [previous] results visible while a refined or widened [query] is still loading, clearing
 * on unrelated queries and switching immediately once [ready] arrives.
 *
 * Ported from `packages/client-runtime/src/state/threadSearch.ts:337-351`.
 */
fun <T> visibleThreadSearch(
    query: String,
    ready: SettledThreadSearch<T>?,
    previous: SettledThreadSearch<T>?,
): SettledThreadSearch<T> {
    if (ready != null) return ready
    val current = foldSearchQuery(query)
    val before = foldSearchQuery(previous?.query.orEmpty())
    return if (
        previous != null &&
        current.isNotEmpty() &&
        before.isNotEmpty() &&
        (current.startsWith(before) || before.startsWith(current))
    ) {
        previous
    } else {
        SettledThreadSearch(query = "", matches = emptyList())
    }
}

/**
 * Encodes `(environmentId, threadId)` as a collision-free JSON string array (`["env","thread"]`).
 *
 * Ported from `packages/client-runtime/src/state/threadSearch.ts:106-110`.
 */
fun threadSearchMatchKey(environmentId: String, threadId: String): String =
    "[${escapeJsonString(environmentId)},${escapeJsonString(threadId)}]"

private fun escapeJsonString(value: String): String {
    val out = StringBuilder(value.length + 2)
    out.append('"')
    for (index in 0 until value.length) {
        when (val ch = value[index]) {
            '"' -> out.append("\\\"")
            '\\' -> out.append("\\\\")
            '\b' -> out.append("\\b")
            '\u000C' -> out.append("\\f")
            '\n' -> out.append("\\n")
            '\r' -> out.append("\\r")
            '\t' -> out.append("\\t")
            else -> if (ch.code < 0x20) {
                out.append("\\u")
                out.append(ch.code.toString(16).padStart(4, '0'))
            } else {
                out.append(ch)
            }
        }
    }
    out.append('"')
    return out.toString()
}
