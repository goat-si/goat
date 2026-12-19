package si.goat.mobile.features.pullrequests.sheets

import java.net.URI
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.pullrequests.data.PullRequestActor
import si.goat.mobile.features.pullrequests.data.PullRequestFilterOptionKind
import si.goat.mobile.features.pullrequests.data.PullRequestFilterOptionsInput

/**
 * `@login` trigger detection, narrowing, and insertion matching RN
 * `packages/goat2-client/src/shared/pullRequestComposerTrigger.ts:30-115` and
 * `apps/mobile/src/features/pull-requests/usePullRequestMentions.ts:19-101`.
 */
data class PullRequestMentionTrigger(
    val query: String,
    val rangeStart: Int,
    val rangeEnd: Int,
)

private val MENTION_TOKEN_REGEX = Regex("^@([\\p{L}\\p{N}_][\\p{L}\\p{M}\\p{N}_.-]*)?$")
private const val COMPLETION_SUGGESTION_LIMIT = 6
private const val COMPLETION_DEBOUNCE_MS = 250L

/** Detects an active `@` mention at [cursor] when [mentionsSupported] is true (`pullRequestComposerTrigger.ts:40-59`). */
fun detectPullRequestMentionTrigger(
    text: String,
    cursor: Int,
    mentionsSupported: Boolean,
): PullRequestMentionTrigger? {
    if (!mentionsSupported) return null
    val end = cursor.coerceIn(0, text.length)
    if (end < text.length && !text[end].isWhitespace()) return null
    var start = end
    while (start > 0 && !text[start - 1].isWhitespace()) {
        start -= 1
    }
    val match = MENTION_TOKEN_REGEX.matchEntire(text.substring(start, end)) ?: return null
    return PullRequestMentionTrigger(
        query = match.groupValues[1],
        rangeStart = start,
        rangeEnd = end,
    )
}

/** Replaces [trigger] with `@login` and advances the cursor past the trailing space (`pullRequestComposerTrigger.ts:62-74`). */
fun insertPullRequestMention(
    text: String,
    trigger: PullRequestMentionTrigger,
    login: String,
): Pair<String, Int> {
    val token = "@$login"
    val nextChar = text.getOrNull(trigger.rangeEnd)
    val followedBySpace = nextChar == ' ' || nextChar == '\t'
    val replacement = if (followedBySpace) token else "$token "
    val nextText = buildString(text.length - (trigger.rangeEnd - trigger.rangeStart) + replacement.length) {
        append(text, 0, trigger.rangeStart)
        append(replacement)
        append(text, trigger.rangeEnd, text.length)
    }
    val nextCursor = trigger.rangeStart + token.length + 1
    return nextText to nextCursor
}

/** Narrows [users] by case-insensitive login or display name substring (`pullRequestComposerTrigger.ts:95-108`). */
fun narrowPullRequestMentions(
    users: List<PullRequestActor>,
    typed: String,
    limit: Int = COMPLETION_SUGGESTION_LIMIT,
): List<PullRequestActor> {
    val needle = typed.lowercase()
    return users.filter { user ->
        user.login.lowercase().contains(needle) ||
            (user.name?.lowercase()?.contains(needle) == true)
    }.take(limit)
}

internal fun hostFromChangeRequestUrl(url: String?): String? =
    url?.let { raw -> runCatching { URI(raw).host }.getOrNull()?.takeIf { it.isNotBlank() } }

data class PullRequestMentionsUiState(
    val active: Boolean = false,
    val candidates: List<PullRequestActor> = emptyList(),
    val isLoading: Boolean = false,
    val failed: Boolean = false,
    val incomplete: Boolean = false,
)

/**
 * Stateful `@` mention suggestion controller mirroring `usePullRequestMentions.ts:22-101`.
 * Queries `loadPullRequestFilterOptions(kind = AUTHORS)` debounced by 250ms while keeping the last
 * loaded list narrowed to the current text.
 */
class PullRequestMentionsStateHolder(
    private val coreClient: GoatCoreClient,
    private val environmentId: String,
    private val projectId: String,
    private val repository: String,
    private val host: String?,
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.Main.immediate,
    private val debounceMs: Long = COMPLETION_DEBOUNCE_MS,
) {
    private val _uiState = MutableStateFlow(PullRequestMentionsUiState())
    val uiState: StateFlow<PullRequestMentionsUiState> = _uiState.asStateFlow()

    private var currentText: String = ""
    private var currentTrigger: PullRequestMentionTrigger? = null
    private var pendingKey: String? = null
    private var settledKey: String? = null
    private var loadedAuthors: List<PullRequestActor> = emptyList()
    private var loadedTruncated: Boolean = false
    private var fetchFailed: Boolean = false
    private var fetchInFlight: Boolean = false
    private var queryJob: Job? = null

    fun update(
        text: String,
        cursor: Int,
        mentionsSupported: Boolean,
        changeRequestUrl: String?,
        selectionCollapsed: Boolean = true,
    ) {
        currentText = text
        val resolvedHost = host ?: hostFromChangeRequestUrl(changeRequestUrl)
        val trigger = if (!selectionCollapsed || resolvedHost == null) {
            null
        } else {
            detectPullRequestMentionTrigger(text, cursor, mentionsSupported)
        }
        currentTrigger = trigger
        if (trigger == null) {
            queryJob?.cancel()
            queryJob = null
            pendingKey = null
            settledKey = null
            fetchInFlight = false
            _uiState.value = PullRequestMentionsUiState()
            return
        }
        val key = "@${trigger.query.take(100)}"
        val keyChanged = key != pendingKey
        pendingKey = key
        emitState()
        if (keyChanged) {
            scheduleFetch(key, resolvedHost)
        }
    }

    fun onBlur() {
        queryJob?.cancel()
        queryJob = null
        currentTrigger = null
        pendingKey = null
        settledKey = null
        fetchInFlight = false
        _uiState.value = PullRequestMentionsUiState()
    }

    /** Returns updated `(text, cursor)` pair if a trigger is active, or null otherwise. */
    fun select(actor: PullRequestActor): Pair<String, Int>? {
        val trigger = currentTrigger ?: return null
        val updated = insertPullRequestMention(currentText, trigger, actor.login)
        onBlur()
        return updated
    }

    private fun scheduleFetch(key: String, resolvedHost: String?) {
        queryJob?.cancel()
        queryJob = scope.launch(dispatcher) {
            delay(debounceMs)
            settledKey = key
            fetchInFlight = true
            fetchFailed = false
            emitState()
            val queryText = key.removePrefix("@").takeIf { it.isNotEmpty() }
            val result = coreClient.loadPullRequestFilterOptions(
                environmentId = environmentId,
                input = PullRequestFilterOptionsInput(
                    kind = PullRequestFilterOptionKind.AUTHORS,
                    projectId = projectId,
                    repository = repository,
                    host = resolvedHost,
                    includeUpstream = true,
                    query = queryText,
                ),
            )
            if (pendingKey != key) return@launch
            fetchInFlight = false
            when (result) {
                is CoreValueResult.Success -> {
                    loadedAuthors = result.value.authors
                    loadedTruncated = result.value.truncated
                    fetchFailed = false
                }
                is CoreValueResult.Failure -> {
                    fetchFailed = true
                }
            }
            emitState()
        }
    }

    private fun emitState() {
        val trigger = currentTrigger
        if (trigger == null) {
            _uiState.value = PullRequestMentionsUiState()
            return
        }
        val candidates = narrowPullRequestMentions(loadedAuthors, trigger.query, COMPLETION_SUGGESTION_LIMIT)
        _uiState.value = PullRequestMentionsUiState(
            active = true,
            candidates = candidates,
            isLoading = fetchInFlight || settledKey != pendingKey,
            failed = fetchFailed,
            incomplete = loadedTruncated,
        )
    }
}
