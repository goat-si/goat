package si.goat.mobile.features.threads.find

import java.net.URLDecoder
import java.nio.charset.StandardCharsets
import java.text.DateFormat
import java.time.Instant
import java.time.OffsetDateTime
import java.util.Date
import java.util.Locale
import java.util.TimeZone
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.liveview.overlay.Wave11FText

/** Wait after a keystroke before asking the host (RN HistorySearchSheet.tsx:18). */
const val HISTORY_SEARCH_DEBOUNCE_MS = 160L

/** Minimum trimmed Unicode code points before querying the host (RN HistorySearchSheet.tsx:90). */
const val HISTORY_SEARCH_MIN_QUERY_CODE_POINTS = 2

/** Max query length matching RN HistorySearchSheet.tsx:157. */
const val HISTORY_SEARCH_QUERY_MAX_LENGTH = 200

/** Wire pagination defaults from packages/goat2-client/src/appState/historySearch.ts:12-15. */
const val HISTORY_PAGE_SIZE = 30
const val HISTORY_HITS_PER_THREAD = 5
const val HISTORY_CONTEXT_MESSAGES = 1

private const val REMOTE_MACHINE_ID_PREFIX = "goat2-remote:"

/** Scoped chat history tabs matching RN HistorySearchSheet.tsx:19 (`thread`, `subtree`, `all`). */
enum class HistorySearchScope(val wireValue: String) {
    THREAD("thread"),
    SUBTREE("subtree"),
    ALL("all"),
}

val HISTORY_SEARCH_SCOPES: List<HistorySearchScope> = listOf(
    HistorySearchScope.THREAD,
    HistorySearchScope.SUBTREE,
    HistorySearchScope.ALL,
)

/** Author/source of a history search hit matching `ThreadSearchSource` and RN HistorySearchSheet.tsx:44. */
enum class HistoryHitSource(val wireValue: String) {
    USER("user"),
    ASSISTANT("assistant"),
    TITLE("title");

    companion object {
        fun fromWire(value: String): HistoryHitSource = when (value) {
            USER.wireValue -> USER
            ASSISTANT.wireValue -> ASSISTANT
            else -> TITLE
        }
    }
}

/** Input passed to the host history search RPC (`goat2.history.search` / `search_threads`). */
data class HistorySearchRequest(
    val query: String,
    val scope: HistorySearchScope,
    val threadId: String,
)

/** One match returned by the host history search index (matches `Goat2HistoryHit`). */
data class HistorySearchHit(
    val threadId: String,
    val title: String,
    val source: HistoryHitSource,
    val snippet: String,
    val messageId: String? = null,
    val messageCreatedAt: String? = null,
    val hostName: String? = null,
    val environmentId: String? = null,
)

/** Host history search response (matches `Goat2HistorySearchResult`). */
data class HistorySearchResult(
    val hits: List<HistorySearchHit>,
    val localOnly: Boolean = false,
    val truncated: Boolean = false,
    val indexComplete: Boolean = true,
)

/**
 * Host call boundary for W4-1 scoped chat history search (`goat2.history.search` / `search_threads`).
 * No fake implementation lives in main code: the host transport/runtime layer implements this for
 * GOAT 2 (Pen) connections and passes null when the server has no scoped history search.
 */
fun interface HistorySearchClient {
    suspend fun search(request: HistorySearchRequest): HistorySearchResult
}

/** Request lifecycle matching RN HistorySearchSheet.tsx:23-28. */
enum class HistorySearchStatus {
    IDLE,
    SEARCHING,
    DONE,
    FAILED,
}

/** Sheet UI state matching RN HistorySearchSheet.tsx:81-83,125,173-188. */
data class HistorySearchUiState(
    val query: String = "",
    val scope: HistorySearchScope = HistorySearchScope.THREAD,
    val status: HistorySearchStatus = HistorySearchStatus.IDLE,
    val hits: List<HistorySearchHit> = emptyList(),
    val localOnly: Boolean = false,
) {
    /** RN HistorySearchSheet.tsx:125: only Subtree and All chats name each hit's thread. */
    val showTitle: Boolean
        get() = scope != HistorySearchScope.THREAD

    /** RN HistorySearchSheet.tsx:173: shown when done and connected machines were not queried. */
    val showLocalOnlyBanner: Boolean
        get() = localOnly && status == HistorySearchStatus.DONE

    /** RN HistorySearchSheet.tsx:186: shown when a completed search returned zero hits. */
    val showEmptyState: Boolean
        get() = status == HistorySearchStatus.DONE && hits.isEmpty()

    /** RN HistorySearchSheet.tsx:122: trimmed query handed to `onOpenHit`. */
    val trimmedQuery: String
        get() = query.trim()
}

/**
 * Mirrors `decodeRemoteMachineThreadId(id) !== null` (packages/goat2-client/src/threadIdentity.ts:19-31).
 * W4-1 refuses `thread` and `subtree` for another machine's thread, so RN hides Search history there
 * (ConversationFind.tsx:64,169).
 */
fun isRemoteMachineThreadId(threadId: String): Boolean {
    val raw = HostScopedThreadId.parse(threadId).threadId
    if (!raw.startsWith(REMOTE_MACHINE_ID_PREFIX)) return false
    val rest = raw.removePrefix(REMOTE_MACHINE_ID_PREFIX)
    val sep = rest.indexOf(':')
    if (sep <= 0 || sep == rest.lastIndex) return false
    return try {
        val nodeId = URLDecoder.decode(rest.substring(0, sep), StandardCharsets.UTF_8.name())
        val remoteThreadId = rest.substring(sep + 1)
        nodeId.isNotEmpty() && remoteThreadId.isNotEmpty()
    } catch (_: IllegalArgumentException) {
        false
    }
}

/** True when the find bar can open Search history for `threadId` (RN ConversationFind.tsx:64,169). */
fun isHistorySearchEligible(
    threadId: String?,
    client: HistorySearchClient?,
): Boolean {
    if (client == null || threadId.isNullOrEmpty()) return false
    return !isRemoteMachineThreadId(threadId)
}

/**
 * The client Search history may use, or null to hide it: the thread is eligible and the host screen can open a hit
 * (RN ConversationFind.tsx:85 always opens the hit's thread or jumps to it; a hit must never go nowhere).
 */
fun historySearchClientFor(threadId: String?, client: HistorySearchClient?, canOpenHit: Boolean): HistorySearchClient? =
    if (canOpenHit && isHistorySearchEligible(threadId, client)) client else null

/** True when `query.trim()` has at least 2 Unicode code points (RN HistorySearchSheet.tsx:90). */
fun historyQueryMeetsMinimumLength(query: String): Boolean {
    val trimmed = query.trim()
    return trimmed.codePointCount(0, trimmed.length) >= HISTORY_SEARCH_MIN_QUERY_CODE_POINTS
}

/** Tab label matching RN HistorySearchSheet.tsx:120-121. */
fun historyScopeLabel(
    scope: HistorySearchScope,
    thisLabel: Wave11FText,
): Wave11FText = when (scope) {
    HistorySearchScope.THREAD -> thisLabel
    HistorySearchScope.SUBTREE -> Wave11FText.Res(R.string.w11f_find_history_scope_subtree)
    HistorySearchScope.ALL -> Wave11FText.Res(R.string.w11f_find_history_scope_all_chats)
}

/** Author/source label matching RN HistorySearchSheet.tsx:44. */
fun historyHitSourceLabel(source: HistoryHitSource): Wave11FText = when (source) {
    HistoryHitSource.USER -> Wave11FText.Res(R.string.w11f_find_history_source_you)
    HistoryHitSource.ASSISTANT -> Wave11FText.Res(R.string.w11f_find_history_source_assistant)
    HistoryHitSource.TITLE -> Wave11FText.Res(R.string.w11f_find_history_source_title)
}

/** Title line for non-thread tabs matching RN HistorySearchSheet.tsx:53. */
fun historyHitDisplayTitle(hit: HistorySearchHit): String =
    if (!hit.hostName.isNullOrEmpty()) "${hit.title} · ${hit.hostName}" else hit.title

/** Formats an ISO-8601/RFC 3339 timestamp for a hit row, or null if absent/invalid (RN HistorySearchSheet.tsx:30-34). */
fun formatHistoryHitTimestamp(
    messageCreatedAt: String?,
    locale: Locale = Locale.getDefault(),
    timeZone: TimeZone = TimeZone.getDefault(),
): String? {
    if (messageCreatedAt.isNullOrBlank()) return null
    val instant = try {
        Instant.parse(messageCreatedAt)
    } catch (_: Exception) {
        try {
            OffsetDateTime.parse(messageCreatedAt).toInstant()
        } catch (_: Exception) {
            return null
        }
    }
    val formatter = DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT, locale)
    formatter.timeZone = timeZone
    return formatter.format(Date.from(instant))
}

/** Author + optional timestamp line matching RN HistorySearchSheet.tsx:57. */
fun historyHitMetaLine(sourceLabel: String, formattedTimestamp: String?): String =
    if (formattedTimestamp == null) sourceLabel else "$sourceLabel · $formattedTimestamp"

/** Minimal bot chat row projection for mapping history hits (`messageId`) to row ids (RN ConversationFind.tsx:124-135). */
data class BotFindItem(
    val id: String,
    val messageId: String? = null,
)

/** Row index of a history hit in a Bot chat (RN ConversationFind.tsx:133-135). */
fun botRowIndexOfMessage(items: List<BotFindItem>, messageId: String): Int =
    items.indexOfFirst { it.messageId == messageId }

/**
 * Navigation/jump outcome when a user selects a hit in [HistorySearchSheet]
 * (RN ConversationFind.tsx:28-38,85-94,193-204).
 */
sealed interface HistoryHitSelectionAction {
    data class JumpInCurrentThread(
        val query: String,
        val startEntryId: String?,
        val jumpMessageId: String?,
        val botRowIndex: Int? = null,
    ) : HistoryHitSelectionAction

    data class OpenOtherThread(
        val threadId: String,
        val query: String,
        val jumpMessageId: String?,
    ) : HistoryHitSelectionAction
}

/** Routes a selected history hit for a thread (RN ConversationFind.tsx:85-94). */
fun resolveThreadHistoryHitAction(
    currentThreadId: String,
    hit: HistorySearchHit,
    query: String,
): HistoryHitSelectionAction = if (hit.threadId == currentThreadId) {
    HistoryHitSelectionAction.JumpInCurrentThread(
        query = query,
        startEntryId = hit.messageId,
        jumpMessageId = hit.messageId,
    )
} else {
    HistoryHitSelectionAction.OpenOtherThread(
        threadId = hit.threadId,
        query = query,
        jumpMessageId = hit.messageId,
    )
}

/** Routes a selected history hit for a GOAT Bot chat (RN ConversationFind.tsx:193-204). */
fun resolveBotHistoryHitAction(
    currentThreadId: String,
    items: List<BotFindItem>,
    hit: HistorySearchHit,
    query: String,
): HistoryHitSelectionAction = if (hit.threadId == currentThreadId) {
    val rowIndex = if (hit.messageId == null) -1 else botRowIndexOfMessage(items, hit.messageId)
    val row = items.getOrNull(rowIndex)
    HistoryHitSelectionAction.JumpInCurrentThread(
        query = query,
        startEntryId = row?.id,
        jumpMessageId = hit.messageId,
        botRowIndex = rowIndex.takeIf { it >= 0 },
    )
} else {
    HistoryHitSelectionAction.OpenOtherThread(
        threadId = hit.threadId,
        query = query,
        jumpMessageId = hit.messageId,
    )
}

/**
 * Debounced, sequence-guarded controller for [HistorySearchSheet]
 * (RN HistorySearchSheet.tsx:81-118).
 */
class HistorySearchController(
    private val client: HistorySearchClient,
    private val threadId: String,
    initialQuery: String,
    private val scope: CoroutineScope,
    private val debounceMs: Long = HISTORY_SEARCH_DEBOUNCE_MS,
) {
    private val _state = MutableStateFlow(
        HistorySearchUiState(
            query = initialQuery.take(HISTORY_SEARCH_QUERY_MAX_LENGTH),
        ),
    )
    val state: StateFlow<HistorySearchUiState> = _state.asStateFlow()

    private var sequence: Long = 0L
    private var activeJob: Job? = null

    /** Runs the opening query once as the sheet opens (RN HistorySearchSheet.tsx:111-112). */
    fun start() {
        val opening = _state.value
        if (opening.query.isNotEmpty()) {
            scheduleSearch(opening.query, opening.scope)
        }
    }

    fun onQueryChange(nextQuery: String) {
        val clamped = nextQuery.take(HISTORY_SEARCH_QUERY_MAX_LENGTH)
        val currentScope = _state.value.scope
        _state.value = _state.value.copy(query = clamped)
        scheduleSearch(clamped, currentScope)
    }

    fun onScopeSelect(nextScope: HistorySearchScope) {
        val currentQuery = _state.value.query
        _state.value = _state.value.copy(scope = nextScope)
        scheduleSearch(currentQuery, nextScope)
    }

    fun retry() {
        val current = _state.value
        scheduleSearch(current.query, current.scope)
    }

    /** Drops any pending debounce timer or in-flight search when the sheet closes (RN HistorySearchSheet.tsx:113-116). */
    fun dispose() {
        sequence += 1L
        activeJob?.cancel()
        activeJob = null
    }

    private fun scheduleSearch(nextQuery: String, nextScope: HistorySearchScope) {
        activeJob?.cancel()
        activeJob = null
        val id = ++sequence
        if (!historyQueryMeetsMinimumLength(nextQuery)) {
            _state.value = _state.value.copy(
                status = HistorySearchStatus.IDLE,
                hits = emptyList(),
                localOnly = false,
            )
            return
        }
        _state.value = _state.value.copy(status = HistorySearchStatus.SEARCHING)
        activeJob = scope.launch {
            if (debounceMs > 0L) {
                delay(debounceMs)
            }
            if (id != sequence) return@launch
            val request = HistorySearchRequest(
                query = nextQuery,
                scope = nextScope,
                threadId = threadId,
            )
            try {
                val result = client.search(request)
                if (id == sequence) {
                    _state.value = _state.value.copy(
                        status = HistorySearchStatus.DONE,
                        hits = result.hits,
                        localOnly = result.localOnly,
                    )
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                if (id == sequence) {
                    _state.value = _state.value.copy(
                        status = HistorySearchStatus.FAILED,
                        hits = emptyList(),
                        localOnly = false,
                    )
                }
            }
        }
    }
}
