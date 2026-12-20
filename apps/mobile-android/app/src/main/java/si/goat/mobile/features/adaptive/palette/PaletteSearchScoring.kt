package si.goat.mobile.features.adaptive.palette

import kotlin.math.abs

// Score tiers for token and field matches.
// Ported from packages/shared/src/paletteSearch.ts:179-186.
internal const val WHOLE_WORD: Double = 1.0
internal const val WHOLE_NAME: Double = 1.5
internal const val MID_WORD: Double = 0.3
internal const val TYPO: Double = 0.45
internal const val JOINED_WORDS: Double = 0.6

// Pick prefix length threshold shared with field whole-word qualification.
// Ported from packages/shared/src/paletteSearch.ts:844.
internal const val PICK_PREFIX_MIN_LENGTH: Int = 3

// Keyword cap and minimum query length for prefix matching on hidden keywords.
// Ported from packages/shared/src/paletteSearch.ts:1196-1199.
private const val KEYWORD_QUALITY: Double = 0.65
private const val KEYWORD_QUERY_MIN_LENGTH: Int = 4

// Ported from packages/shared/src/paletteSearch.ts:365.
internal val FILLER_WORDS: Set<String> = setOf(
    "a",
    "an",
    "and",
    "for",
    "in",
    "of",
    "on",
    "the",
    "to",
    "with",
)

/**
 * Common ranking contract shared by [SearchTermsMatch] and [ThreadSearchMatch] for
 * [rankSearchGroups] and [rankSearchItems].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1121-1129`.
 */
interface RankableSearchMatch {
    val score: Double
    val quality: Double
    val strong: Boolean
    val pickedAt: Long? get() = null
    val pickedExactly: Boolean get() = false
    val groupQuality: Double? get() = null
    val wholeWords: Boolean? get() = null
}

/**
 * Options passed to scoring callbacks during ranking passes.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:408, 1132`.
 */
data class SearchScoreOptions(
    val typos: Boolean = false,
)

/**
 * Named group of candidate items for [rankSearchGroups].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1131`.
 */
data class SearchGroupInput<G, T>(
    val group: G,
    val items: List<T>,
)

/**
 * Item paired with its computed match result.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1109-1112`.
 */
data class RankedSearchItem<T, M>(
    val item: T,
    val match: M,
)

/**
 * Ranked group returned by [rankSearchGroups].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1133`.
 */
data class RankedSearchGroup<G, T, M>(
    val group: G,
    val ranked: List<RankedSearchItem<T, M>>,
)

/**
 * Match result for [scoreSearchTerms].
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1187-1194`.
 */
data class SearchTermsMatch(
    override val score: Double,
    override val quality: Double,
    override val groupQuality: Double? = null,
    override val strong: Boolean,
    val ranges: List<SearchRange>,
) : RankableSearchMatch

private data class TokenMatch(
    val score: Double,
    val start: Int,
    val end: Int,
    val letters: List<SearchRange>? = null,
)

internal class WeightedSearchField(
    val value: String,
    val weight: Double,
    val wholeWords: Boolean = false,
    val keyword: Boolean = false,
    val context: Boolean = false,
    val midWord: Boolean = false,
) {
    @Volatile
    var prepared: SearchField? = null
}

internal data class SearchFieldsMatch(
    val quality: Double,
    val wholeWords: Boolean,
    val strong: Boolean,
    val primaryRanges: List<SearchRange>,
)

private fun preparedField(weighted: WeightedSearchField): SearchField {
    weighted.prepared?.let { return it }
    val field = prepareSearchField(weighted.value)
    weighted.prepared = field
    return field
}

// Ported from packages/shared/src/paletteSearch.ts:148-154.
private fun wordEnd(field: SearchField, index: Int): Int {
    var end = index + 1
    while (end < field.text.length && !field.wordStarts[end] && isAlphanumeric(field.text[end].code)) {
        end++
    }
    return end
}

/**
 * One substitution, insertion, deletion, or adjacent swap; with [swapOnly], only a swap.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:158-177`.
 */
internal fun withinOneEdit(left: String, right: String, swapOnly: Boolean): Boolean {
    if (abs(left.length - right.length) > if (swapOnly) 0 else 1) return false
    var index = 0
    while (index < left.length && index < right.length && left[index] == right[index]) index++
    val restLeft = left.substring(index)
    val restRight = right.substring(index)
    val swapped =
        restLeft.length > 1 &&
            restRight.length > 1 &&
            restLeft[0] == restRight[1] &&
            restLeft[1] == restRight[0] &&
            restLeft.substring(2) == restRight.substring(2)
    if (swapOnly) return swapped
    return swapped ||
        restLeft == restRight ||
        restLeft.drop(1) == restRight.drop(1) ||
        restLeft.drop(1) == restRight ||
        restLeft == restRight.drop(1)
}

/**
 * Matches a single folded token against [field] (word start, mid-word when allowed, joined words
 * on primary fields, or one-edit typo fallback).
 *
 * Ported from `packages/shared/src/paletteSearch.ts:199-277`.
 */
private fun matchToken(
    field: SearchField,
    token: String,
    typos: Boolean,
    isPrimary: Boolean,
    midWord: Boolean,
): TokenMatch? {
    if (token.isEmpty()) return null
    var best: TokenMatch? = null
    var ownBoundary: Boolean? = null
    var index = field.text.indexOf(token)
    while (index != -1) {
        val boundary = field.wordStarts[index] || (ownBoundary ?: run {
            val firstCp = Character.codePointAt(token, 0)
            (!isAlphanumeric(firstCp) && !isSymbol(firstCp)).also { ownBoundary = it }
        })
        if (boundary) {
            val end = index + token.length
            val whole =
                end >= field.text.length ||
                    field.wordStarts[end] ||
                    !isAlphanumeric(field.text[end].code)
            var runEnd = end
            while (runEnd < field.text.length && isAlphanumeric(field.text[runEnd].code)) runEnd++
            val score = if (whole) WHOLE_WORD else 0.7 + (0.2 * token.length) / (runEnd - index)
            if (best == null || score > best.score) {
                best = TokenMatch(score = score, start = index, end = end)
            }
            if (score == WHOLE_WORD) return best
        } else if (midWord && token.length >= 4 && best == null) {
            best = TokenMatch(score = MID_WORD, start = index, end = index + token.length)
        }
        index = field.text.indexOf(token, index + 1)
    }
    if ((best == null || best.score <= MID_WORD) && isPrimary) {
        val joined = matchJoinedWords(field, token)
        if (joined != null) return joined
    }
    if ((best != null && best.score > MID_WORD) || !typos || token.length < 3) return best
    if (containsLetter(token)) {
        val short = token.length <= 4
        val lengths = if (short) {
            intArrayOf(token.length, token.length + 1)
        } else {
            intArrayOf(token.length, token.length - 1, token.length + 1)
        }
        for (pos in 0 until field.text.length) {
            if (!field.wordStarts[pos]) continue
            val first = field.text[pos]
            val firstLetterKept =
                first == token[0] ||
                    (token.length > 3 &&
                        first == token[1] &&
                        pos + 1 < field.text.length &&
                        field.text[pos + 1] == token[0])
            if (!firstLetterKept) continue
            var runEnd = pos + 1
            while (runEnd < field.text.length && isAlphanumeric(field.text[runEnd].code)) runEnd++
            val word = field.text.substring(pos, runEnd)
            for (length in lengths) {
                if (length > word.length) continue
                val prefix = word.substring(0, length)
                if (withinOneEdit(token, prefix, short && length == token.length)) {
                    return TokenMatch(score = TYPO, start = pos, end = pos + length)
                }
            }
        }
    }
    return best
}

/**
 * Matches words typed together without spaces ("vscode" in "VS Code", "fixsid" in "Fix sidebar"),
 * rejecting noisy short-word prefixes unless at the start of the field, followed by >= 3 chars,
 * or ending on a whole word.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:283-319`.
 */
private fun matchJoinedWords(field: SearchField, token: String): TokenMatch? {
    val firstChar = token[0]
    val firstWordStart = field.wordStarts.indexOfFirst { it }
    var start = field.text.indexOf(firstChar)
    while (start != -1) {
        if (field.wordStarts[start]) {
            val runs = ArrayList<SearchRange>(4)
            var at = start
            var rest = token
            while (rest.isNotEmpty() && at < field.text.length) {
                val end = wordEnd(field, at)
                if (rest.length <= end - at && field.text.startsWith(rest, at)) {
                    runs.add(SearchRange(start = at, end = at + rest.length))
                    rest = ""
                } else if (rest.startsWith(field.text.substring(at, end))) {
                    runs.add(SearchRange(start = at, end = end))
                    rest = rest.substring(end - at)
                    at = end
                    while (at < field.text.length && !field.wordStarts[at]) at++
                } else {
                    break
                }
            }
            val last = runs.lastOrNull()
            if (rest.isEmpty() && last != null && runs.size >= 2) {
                val accepted =
                    last.end == wordEnd(field, last.start) ||
                        last.end - last.start >= 3 ||
                        start == firstWordStart ||
                        runs.subList(0, runs.size - 1).all { run -> run.end - run.start >= 3 }
                if (accepted) {
                    return TokenMatch(
                        score = JOINED_WORDS,
                        start = start,
                        end = last.end,
                        letters = runs,
                    )
                }
            }
        }
        start = field.text.indexOf(firstChar, start + 1)
    }
    return null
}

private data class ParsedQueryTokens(
    val query: String,
    val tokens: List<String>,
    val fillerOptional: Boolean,
)

@Volatile
private var lastQueryCache: ParsedQueryTokens? = null

// Ported from packages/shared/src/paletteSearch.ts:381-398.
private fun queryTokens(normalizedQuery: String): ParsedQueryTokens {
    val cached = lastQueryCache
    if (cached != null && cached.query == normalizedQuery) return cached
    val tokens = normalizedQuery.split(' ').filter { it.isNotEmpty() }
    val parsed = ParsedQueryTokens(
        query = normalizedQuery,
        tokens = tokens,
        fillerOptional = tokens.any { it !in FILLER_WORDS },
    )
    lastQueryCache = parsed
    return parsed
}

/**
 * Matches every token in [normalizedQuery] against [fields], returning mean weighted quality plus
 * exact/phrase bonuses on the primary field, or `null` when any required token fails to match.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:405-460`.
 */
internal fun matchSearchFields(
    normalizedQuery: String,
    fields: List<WeightedSearchField>,
    typos: Boolean = false,
): SearchFieldsMatch? {
    if (normalizedQuery.isEmpty()) return null
    val primary = fields.firstOrNull()?.takeIf { it.value.isNotEmpty() }?.let(::preparedField)
    val parsed = queryTokens(normalizedQuery)
    if (parsed.tokens.isEmpty()) return null
    val primaryRanges = ArrayList<SearchRange>()
    var total = 0.0
    var counted = 0
    var notWhole = false
    var strong = true
    for (token in parsed.tokens) {
        var best = 0.0
        var bestPrimary: TokenMatch? = null
        var atWordStart = false
        for (weighted in fields) {
            if (weighted.value.isEmpty()) continue
            val field = preparedField(weighted)
            if (best >= weighted.weight && field !== primary && atWordStart) continue
            val allowTypos = typos && !weighted.keyword
            val match = matchToken(
                field = field,
                token = token,
                typos = allowTypos,
                isPrimary = field === primary,
                midWord = weighted.midWord,
            )
            val floor = when {
                weighted.wholeWords -> WHOLE_WORD
                weighted.keyword -> 0.7
                else -> 0.0
            }
            if (match == null || match.score < floor) continue
            if (field === primary) bestPrimary = match
            if (match.score >= 0.7 && !weighted.context) atWordStart = true
            val weightedScore = match.score * weighted.weight
            if (weightedScore > best) best = weightedScore
        }
        if (best == 0.0) {
            if (parsed.fillerOptional && token in FILLER_WORDS) continue
            return null
        }
        strong = strong && atWordStart
        if (bestPrimary != null) {
            val letters = bestPrimary.letters
            if (letters != null) {
                primaryRanges.addAll(letters)
            } else {
                primaryRanges.add(SearchRange(start = bestPrimary.start, end = bestPrimary.end))
            }
        }
        total += best
        counted += 1
        if (token in FILLER_WORDS) {
            notWhole = notWhole || !parsed.fillerOptional
        } else {
            notWhole = notWhole || token.length < PICK_PREFIX_MIN_LENGTH || best < WHOLE_WORD
        }
    }
    var quality = total / counted
    if (primary != null) {
        if (primary.text == normalizedQuery) {
            quality += WHOLE_NAME - WHOLE_WORD
        } else if (parsed.tokens.size > 1 && primary.text.contains(normalizedQuery)) {
            quality += 0.25
        }
    }
    return SearchFieldsMatch(
        quality = quality,
        wholeWords = !notWhole,
        strong = strong,
        primaryRanges = mergeRanges(primaryRanges),
    )
}

// Whole words and prefixes share a class so "Compact" does not lift settings over "Compaction".
// Ported from packages/shared/src/paletteSearch.ts:1105-1107.
private fun matchClass(quality: Double): Int = when {
    quality >= WHOLE_NAME -> 3
    quality >= 0.7 -> 2
    quality >= 0.4 -> 1
    else -> 0
}

private class ScoredGroup<G, T, M>(
    val group: G,
    val ranked: List<RankedSearchItem<T, M>>,
    val best: Int,
    val order: Int,
)

/**
 * Ranks groups by their best match class, preserving initial group order on ties. Retries with
 * typos enabled only when no item in any group had a strong (word-start, non-typo) match.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1118-1174`.
 */
fun <G, T, M : RankableSearchMatch> rankSearchGroups(
    groups: List<SearchGroupInput<G, T>>,
    score: (item: T, options: SearchScoreOptions, group: G) -> M?,
): List<RankedSearchGroup<G, T, M>> {
    fun runPass(typos: Boolean): List<RankedSearchGroup<G, T, M>> {
        val options = SearchScoreOptions(typos = typos)
        return groups.map { input ->
            val matched = ArrayList<RankedSearchItem<T, M>>()
            for (item in input.items) {
                val m = score(item, options, input.group)
                if (m != null) matched.add(RankedSearchItem(item = item, match = m))
            }
            RankedSearchGroup(group = input.group, ranked = matched)
        }
    }

    var ranked = runPass(false)
    if (ranked.none { entry -> entry.ranked.any { it.match.strong } }) {
        ranked = runPass(true)
    }

    val itemComparator = Comparator<RankedSearchItem<T, M>> { left, right ->
        val wordDiff = minOf(matchClass(right.match.quality), 2)
            .compareTo(minOf(matchClass(left.match.quality), 2))
        if (wordDiff != 0) return@Comparator wordDiff

        val rightExactPick = if (right.match.pickedExactly) (right.match.pickedAt ?: 0L) else 0L
        val leftExactPick = if (left.match.pickedExactly) (left.match.pickedAt ?: 0L) else 0L
        val exactPickDiff = rightExactPick.compareTo(leftExactPick)
        if (exactPickDiff != 0) return@Comparator exactPickDiff

        val classDiff = matchClass(right.match.quality).compareTo(matchClass(left.match.quality))
        if (classDiff != 0) return@Comparator classDiff

        val pickDiff = (right.match.pickedAt ?: 0L).compareTo(left.match.pickedAt ?: 0L)
        if (pickDiff != 0) return@Comparator pickDiff

        val rightWhole = if (right.match.wholeWords ?: (right.match.quality >= WHOLE_WORD)) 1 else 0
        val leftWhole = if (left.match.wholeWords ?: (left.match.quality >= WHOLE_WORD)) 1 else 0
        val wholeDiff = rightWhole.compareTo(leftWhole)
        if (wholeDiff != 0) return@Comparator wholeDiff

        right.match.score.compareTo(left.match.score)
    }

    val nonEmpty = ArrayList<ScoredGroup<G, T, M>>(ranked.size)
    for (order in ranked.indices) {
        val entry = ranked[order]
        if (entry.ranked.isEmpty()) continue
        val sorted = entry.ranked.sortedWith(itemComparator)
        var best = Int.MIN_VALUE
        for (item in entry.ranked) {
            val cls = matchClass(item.match.groupQuality ?: item.match.quality)
            if (cls > best) best = cls
        }
        nonEmpty.add(ScoredGroup(group = entry.group, ranked = sorted, best = best, order = order))
    }

    nonEmpty.sortWith(
        Comparator { left, right ->
            val bestDiff = right.best.compareTo(left.best)
            if (bestDiff != 0) bestDiff else left.order.compareTo(right.order)
        },
    )
    return nonEmpty.map { RankedSearchGroup(group = it.group, ranked = it.ranked) }
}

/**
 * [rankSearchGroups] specialized for a single ungrouped list.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1177-1185`.
 */
fun <T, M : RankableSearchMatch> rankSearchItems(
    items: List<T>,
    score: (item: T, options: SearchScoreOptions) -> M?,
): List<RankedSearchItem<T, M>> =
    rankSearchGroups(
        groups = listOf(SearchGroupInput(group = Unit, items = items)),
        score = { item, options, _ -> score(item, options) },
    ).firstOrNull()?.ranked.orEmpty()

/**
 * Scores an item's primary title (`terms[0]`) and hidden keywords (`terms.drop(1)`).
 * Keywords carry lower weight so hidden terms cannot lift a group above a matching name,
 * and short queries require whole keywords to prevent noisy prefix matches.
 *
 * Ported from `packages/shared/src/paletteSearch.ts:1205-1240`.
 */
fun scoreSearchTerms(
    normalizedQuery: String,
    terms: List<String>,
    options: SearchScoreOptions = SearchScoreOptions(),
): SearchTermsMatch? {
    val meaningful = normalizedQuery
        .split(' ')
        .filter { it !in FILLER_WORDS }
        .joinToString(" ")
    val short = (meaningful.ifEmpty { normalizedQuery }).length < KEYWORD_QUERY_MIN_LENGTH
    val fields = terms.mapIndexed { index, value ->
        if (index == 0) {
            WeightedSearchField(value = value, weight = 1.0)
        } else {
            WeightedSearchField(
                value = value,
                weight = if (short) 0.8 else 0.6,
                wholeWords = short,
                keyword = true,
            )
        }
    }
    val match = matchSearchFields(normalizedQuery, fields, typos = options.typos) ?: return null
    return SearchTermsMatch(
        score = match.quality,
        quality = match.quality,
        groupQuality = if (match.primaryRanges.isNotEmpty()) {
            null
        } else {
            minOf(match.quality, KEYWORD_QUALITY)
        },
        strong = match.strong,
        ranges = match.primaryRanges,
    )
}
