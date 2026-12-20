package si.goat.mobile.features.adaptive.palette

import java.util.Locale
import java.util.WeakHashMap
import kotlin.math.log2
import kotlin.math.pow

private const val DAY_MS: Long = 24L * 60L * 60L * 1000L

/**
 * Both activity recency and open counts halve every two weeks.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:726`.
 */
const val SEARCH_RECENCY_HALF_LIFE_MS: Long = 14L * DAY_MS

/**
 * Opens closer together than this count once, so flipping between threads is not frequency.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:731`.
 */
const val THREAD_OPEN_DEDUPE_MS: Long = 10L * 60L * 1000L

private const val THREAD_SEARCH_PICK_LIMIT: Int = 3
private const val THREAD_SEARCH_PICK_MAX_LENGTH: Int = 32
private const val PICK_WINDOW_MS: Long = 21L * DAY_MS

// Use reorders matches of about the same quality but never turns a mid-word hit on a busy thread
// into a better result than a whole word on a quiet one.
// Ported from packages/shared/src/paletteSearch.ts:799.
private const val USE_BOOST_LIMIT: Double = 2.5

private const val REFERENCE_PREFIX_MIN: Int = 8

/**
 * Palette result limits shared by web and mobile.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1099-1102`.
 */
const val PALETTE_THREAD_LIMIT: Int = 20
const val PALETTE_MESSAGE_LIMIT: Int = 10
const val PALETTE_SECONDARY_LIMIT: Int = 3

private val PR_PREFIX_REGEX = Regex("^(?:pr|pull request|pull)[$JS_WHITESPACE_CHARS]*(?=#?\\d)")
private val HASH_PREFIX_REGEX = Regex("^#[$JS_WHITESPACE_CHARS]*")

/**
 * Recorded search pick for a thread.
 *
 * Ported from `packages/contracts/src/orchestrationV2.ts:409`.
 */
data class ThreadSearchPick(
    val query: String,
    val at: Long,
)

/**
 * Server-stored open history for a thread (`OrchestrationV2ThreadOpens`).
 *
 * Ported from `packages/shared/src/paletteSearch.ts:751` and
 * `packages/contracts/src/orchestrationV2.ts:405-412`.
 */
data class ThreadOpenStats(
    val openedAt: Long,
    val score: Double,
    val picks: List<ThreadSearchPick> = emptyList(),
)

/**
 * Pull request metadata searchable inside a [ThreadSearchSubject].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:786-791`.
 */
data class ThreadSearchPullRequest(
    val number: Int,
    val title: String? = null,
    val references: List<String> = emptyList(),
)

/**
 * Thread metadata scored by [scoreThreadSearch] and [rankMessageMatches].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:778-795`.
 */
data class ThreadSearchSubject(
    val id: String? = null,
    val title: String,
    val branch: String? = null,
    val projectTitle: String? = null,
    val environmentLabel: String? = null,
    val pullRequests: List<ThreadSearchPullRequest> = emptyList(),
    val activityAt: Long?,
    val opens: ThreadOpenStats? = null,
)

/**
 * Explanation of why a non-title field matched a query, rendered in place of the row detail.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:890-894`.
 */
data class SearchMatchHint(
    val label: String,
    val text: String,
    val ranges: List<SearchRange>,
)

/**
 * Thread scoring result produced by [scoreThreadSearch].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:867-888`.
 */
data class ThreadSearchMatch(
    override val score: Double,
    override val quality: Double,
    override val wholeWords: Boolean,
    override val strong: Boolean,
    val ranges: List<SearchRange>,
    val explain: (() -> SearchMatchHint?)? = null,
    override val pickedAt: Long? = null,
    override val pickedExactly: Boolean = false,
    override val groupQuality: Double,
) : RankableSearchMatch

/**
 * Options for [scoreThreadSearch].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:990-997`.
 */
data class ThreadSearchOptions(
    val typos: Boolean = false,
    val picks: Boolean = true,
)

/**
 * Minimum fields required on a message match passed to [rankMessageMatches].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1052-1056`.
 */
interface RankableMessageMatch {
    val quality: Double? get() = null
    val hits: Int? get() = null
    val messageCreatedAt: String? get() = null
}

/**
 * Options for [rankMessageMatches].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1062`.
 */
data class RankMessageMatchesOptions(
    val picks: Boolean = true,
    val withoutTitleMatches: Boolean = false,
)

/**
 * [query] normalized as a stored pick: folded, cut to 32 UTF-16 code units without splitting a
 * surrogate pair (emoji), and trimmed.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:741-744`.
 */
fun pickedQuery(query: String): String {
    val folded = foldSearchQuery(query)
    val cut = if (folded.length > THREAD_SEARCH_PICK_MAX_LENGTH) {
        folded.substring(0, THREAD_SEARCH_PICK_MAX_LENGTH)
    } else {
        folded
    }
    val safe = if (cut.isNotEmpty() && Character.isHighSurrogate(cut[cut.length - 1])) {
        cut.substring(0, cut.length - 1)
    } else {
        cut
    }
    return safe.trim()
}

private fun decay(ageMs: Long): Double =
    2.0.pow(-maxOf(0L, ageMs).toDouble() / SEARCH_RECENCY_HALF_LIFE_MS.toDouble())

/**
 * Computes the next [ThreadOpenStats] after opening a thread at [atMs] (epoch ms), optionally
 * recording the palette [query] that picked it.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:757-776`.
 */
fun recordThreadOpen(
    previous: ThreadOpenStats?,
    atMs: Long,
    query: String? = null,
): ThreadOpenStats {
    val pick = pickedQuery(query.orEmpty())
    val earlier = previous?.picks.orEmpty().filter { entry -> atMs - entry.at <= PICK_WINDOW_MS }
    val picks = if (pick.isNotEmpty()) {
        (listOf(ThreadSearchPick(query = pick, at = atMs)) + earlier.filter { it.query != pick })
            .take(THREAD_SEARCH_PICK_LIMIT)
    } else {
        earlier
    }
    if (previous != null && atMs - previous.openedAt < THREAD_OPEN_DEDUPE_MS) {
        return previous.copy(picks = picks)
    }
    val score = if (previous == null) 1.0 else previous.score * decay(atMs - previous.openedAt) + 1.0
    return ThreadOpenStats(openedAt = atMs, score = score, picks = picks)
}

private fun threadUsageBoost(thread: ThreadSearchSubject, nowMs: Long): Double {
    val recency = thread.activityAt?.let { decay(nowMs - it) } ?: 0.0
    val opens = thread.opens?.let { it.score * decay(nowMs - it.openedAt) } ?: 0.0
    return minOf(USE_BOOST_LIMIT, 1.0 + recency + 0.5 * log2(1.0 + opens))
}

private fun notCut(text: String, end: Int): Boolean =
    end >= text.length || !isDigit(Character.codePointAt(text, end))

// Ported from packages/shared/src/paletteSearch.ts:818-837.
private fun matchReference(
    normalizedQuery: String,
    thread: ThreadSearchSubject,
): SearchFieldsMatch? {
    if (normalizedQuery.length < REFERENCE_PREFIX_MIN) return null
    val anywhere = containsDigit(normalizedQuery)
    fun matches(reference: String): Boolean {
        val folded = reference.lowercase(Locale.ROOT)
        val at = folded.indexOf(normalizedQuery)
        return if (anywhere) {
            (at != -1 && notCut(folded, at + normalizedQuery.length)) ||
                (normalizedQuery.startsWith(folded) && notCut(normalizedQuery, folded.length))
        } else {
            at == 0
        }
    }
    val matched =
        (!thread.id.isNullOrEmpty() && matches(thread.id)) ||
            thread.pullRequests.any { pr -> pr.references.any(::matches) }
    return if (matched) {
        SearchFieldsMatch(
            quality = 0.6,
            wholeWords = false,
            strong = true,
            primaryRanges = emptyList(),
        )
    } else {
        null
    }
}

// Ported from packages/shared/src/paletteSearch.ts:847-865.
private fun activePick(
    thread: ThreadSearchSubject,
    normalizedQuery: String,
    nowMs: Long,
): ThreadSearchPick? {
    val query = pickedQuery(normalizedQuery)
    val prefix = query.length >= PICK_PREFIX_MIN_LENGTH
    var exact: ThreadSearchPick? = null
    var latest: ThreadSearchPick? = null
    for (pick in thread.opens?.picks.orEmpty()) {
        if (nowMs - pick.at > PICK_WINDOW_MS) continue
        if (pick.query == query && (exact == null || pick.at > exact.at)) exact = pick
        val matches = pick.query == query || (prefix && pick.query.startsWith(query))
        if (matches && (latest == null || pick.at > latest.at)) latest = pick
    }
    return exact ?: latest
}

private fun searchableBranch(branch: String?): String? =
    branch?.takeIf { it.isNotEmpty() }?.replace(WORKTREE_BRANCH_PREFIX_PATTERN, "")

private class HintCandidate(
    val label: String,
    val text: String?,
)

// Ported from packages/shared/src/paletteSearch.ts:906-939.
private fun matchHint(
    normalizedQuery: String,
    thread: ThreadSearchSubject,
    typos: Boolean,
): SearchMatchHint? {
    val candidates = ArrayList<HintCandidate>(thread.pullRequests.size + 3)
    for (pr in thread.pullRequests) {
        val prText = if (!pr.title.isNullOrEmpty()) "#${pr.number} ${pr.title}" else "#${pr.number}"
        candidates.add(HintCandidate(label = "PR", text = prText))
    }
    candidates.add(HintCandidate(label = "Branch", text = searchableBranch(thread.branch)))
    candidates.add(HintCandidate(label = "Project", text = thread.projectTitle))
    candidates.add(HintCandidate(label = "Environment", text = thread.environmentLabel))

    fun holds(text: String, query: String): List<SearchRange>? =
        matchSearchFields(query, listOf(WeightedSearchField(value = text, weight = 1.0)), typos = typos)
            ?.primaryRanges

    fun hintFor(query: String): SearchMatchHint? {
        for (candidate in candidates) {
            val text = candidate.text
            if (!text.isNullOrEmpty()) {
                val ranges = holds(text, query)
                if (ranges != null) {
                    return SearchMatchHint(label = candidate.label, text = text, ranges = ranges)
                }
            }
        }
        return null
    }

    val whole = hintFor(normalizedQuery)
    if (whole != null) return whole
    val contexts = listOfNotNull(
        thread.projectTitle?.takeIf { it.isNotEmpty() },
        thread.environmentLabel?.takeIf { it.isNotEmpty() },
    )
    val rest = normalizedQuery
        .split(' ')
        .filter { token -> contexts.none { text -> holds(text, token) != null } }
        .joinToString(" ")
    return if (rest.isNotEmpty() && rest != normalizedQuery) hintFor(rest) else null
}

private val threadFieldsLock = Any()
private val threadFieldsCache = WeakHashMap<ThreadSearchSubject, List<WeightedSearchField>>()

// Ported from packages/shared/src/paletteSearch.ts:942-962.
private fun threadSearchFields(thread: ThreadSearchSubject): List<WeightedSearchField> {
    synchronized(threadFieldsLock) {
        threadFieldsCache[thread]?.let { return it }
    }
    val fields = ArrayList<WeightedSearchField>(thread.pullRequests.size * 2 + 4)
    fields.add(WeightedSearchField(value = thread.title, weight = 1.0, midWord = true))
    for (pr in thread.pullRequests) {
        fields.add(WeightedSearchField(value = "#${pr.number}", weight = 1.0))
        if (!pr.title.isNullOrEmpty()) {
            fields.add(WeightedSearchField(value = pr.title, weight = 0.5))
        }
    }
    val branch = searchableBranch(thread.branch)
    if (!branch.isNullOrEmpty()) {
        fields.add(WeightedSearchField(value = branch, weight = 0.6))
    }
    if (!thread.projectTitle.isNullOrEmpty()) {
        fields.add(WeightedSearchField(value = thread.projectTitle, weight = 0.25, context = true))
    }
    if (!thread.environmentLabel.isNullOrEmpty()) {
        fields.add(WeightedSearchField(value = thread.environmentLabel, weight = 0.25, context = true))
    }
    synchronized(threadFieldsLock) {
        threadFieldsCache[thread]?.let { return it }
        threadFieldsCache[thread] = fields
    }
    return fields
}

private data class CachedFieldQuery(
    val query: String,
    val fieldQuery: String,
)

@Volatile
private var lastFieldQueryCache: CachedFieldQuery? = null

// Ported from packages/shared/src/paletteSearch.ts:964-979.
private fun threadFieldQuery(normalizedQuery: String): String {
    val cached = lastFieldQueryCache
    if (cached != null && cached.query == normalizedQuery) return cached.fieldQuery
    val fieldQuery = normalizedQuery
        .replace(PR_PREFIX_REGEX, "")
        .replace(HASH_PREFIX_REGEX, "")
        .replace(WORKTREE_BRANCH_PREFIX_PATTERN, "")
        .replace(FLAT_BRANCH_QUERY_PREFIX_PATTERN, "\$1")
    lastFieldQueryCache = CachedFieldQuery(query = normalizedQuery, fieldQuery = fieldQuery)
    return fieldQuery
}

/**
 * Scores [thread] for [normalizedQuery] at [nowMs] (epoch ms), or returns `null` when it does
 * not match. Titles and pull request numbers count fully, pull request titles and branches less,
 * project and environment names least.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:986-1034`.
 */
fun scoreThreadSearch(
    normalizedQuery: String,
    thread: ThreadSearchSubject,
    nowMs: Long,
    options: ThreadSearchOptions = ThreadSearchOptions(),
): ThreadSearchMatch? {
    val fields = threadSearchFields(thread)
    val fieldQuery = threadFieldQuery(normalizedQuery)
    val fieldMatch = matchSearchFields(fieldQuery, fields, typos = options.typos)
    val referenceMatch = if (fieldMatch != null) null else matchReference(normalizedQuery, thread)
    val match = fieldMatch ?: referenceMatch ?: return null

    val titleShowsMatch = match.primaryRanges.isNotEmpty()
    val checkHint = !titleShowsMatch && referenceMatch == null && fieldQuery.contains(' ')
    val checkedHint = if (checkHint) matchHint(fieldQuery, thread, options.typos) else null
    if (checkHint && checkedHint == null) return null

    val explain: (() -> SearchMatchHint?)? = if (titleShowsMatch) {
        null
    } else {
        {
            if (referenceMatch != null) {
                SearchMatchHint(label = "ID or link", text = normalizedQuery, ranges = emptyList())
            } else {
                checkedHint ?: matchHint(fieldQuery, thread, options.typos)
            }
        }
    }
    val pick = if (!options.picks) null else activePick(thread, normalizedQuery, nowMs)
    return ThreadSearchMatch(
        score = match.quality * threadUsageBoost(thread, nowMs),
        quality = match.quality,
        wholeWords = match.wholeWords,
        groupQuality = minOf(match.quality, WHOLE_NAME - 0.01),
        strong = match.strong,
        ranges = match.primaryRanges,
        explain = explain,
        pickedAt = pick?.at,
        pickedExactly = pick != null && pick.query == pickedQuery(normalizedQuery),
    )
}

/**
 * When the user last used a thread: their last activity or their last open (epoch ms).
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1037-1039`.
 */
fun threadRecentUse(thread: ThreadSearchSubject): Long =
    maxOf(thread.activityAt ?: 0L, thread.opens?.openedAt ?: 0L)

private fun messageMatchWeight(hits: Int): Double = 1.0 + log2(1.0 + hits.toDouble())

private class ScoredMessageMatch<T>(
    val match: T,
    val quality: Double,
    val pickedAt: Long,
    val score: Double,
)

/**
 * Ranks message-search matches across environments by word match, picks, quality, hit weight
 * times thread use, and message timestamp. With [RankMessageMatchesOptions.withoutTitleMatches],
 * omits threads that already match via [scoreThreadSearch].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1051-1096`.
 */
fun <T : RankableMessageMatch> rankMessageMatches(
    matches: List<T>,
    subjectOf: (T) -> ThreadSearchSubject?,
    normalizedQuery: String,
    nowMs: Long,
    options: RankMessageMatchesOptions = RankMessageMatchesOptions(),
): List<T> {
    val scored = ArrayList<ScoredMessageMatch<T>>(matches.size)
    for (match in matches) {
        val subject = subjectOf(match) ?: continue
        if (
            options.withoutTitleMatches &&
            scoreThreadSearch(
                normalizedQuery = normalizedQuery,
                thread = subject,
                nowMs = nowMs,
                options = ThreadSearchOptions(picks = false),
            ) != null
        ) {
            continue
        }
        val quality = match.quality ?: 1.0
        val pickedAt = if (!options.picks) {
            0L
        } else {
            activePick(subject, normalizedQuery, nowMs)?.at ?: 0L
        }
        val score = messageMatchWeight(match.hits ?: 1) * threadUsageBoost(subject, nowMs)
        scored.add(
            ScoredMessageMatch(
                match = match,
                quality = quality,
                pickedAt = pickedAt,
                score = score,
            ),
        )
    }

    scored.sortWith(
        Comparator { left, right ->
            val rightWord = if (right.quality >= MESSAGE_PREFIX) 1 else 0
            val leftWord = if (left.quality >= MESSAGE_PREFIX) 1 else 0
            val wordDiff = rightWord.compareTo(leftWord)
            if (wordDiff != 0) return@Comparator wordDiff

            val pickDiff = right.pickedAt.compareTo(left.pickedAt)
            if (pickDiff != 0) return@Comparator pickDiff

            val qualityDiff = right.quality.compareTo(left.quality)
            if (qualityDiff != 0) return@Comparator qualityDiff

            val scoreDiff = right.score.compareTo(left.score)
            if (scoreDiff != 0) return@Comparator scoreDiff

            (right.match.messageCreatedAt ?: "").compareTo(left.match.messageCreatedAt ?: "")
        },
    )
    return scored.map { it.match }
}
