package si.goat.mobile.features.adaptive.palette

import si.goat.mobile.core.i18n.FormerKoreanWords

/**
 * Entry kinds shown in the command palette.
 *
 * Ported from `apps/mobile/src/features/keyboard/commandPaletteItems.ts:17`.
 */
enum class CommandPaletteItemKind {
    ACTION,
    PROJECT,
    THREAD,
}

/**
 * Single row candidate in the command palette (action, project, or thread).
 *
 * Ported from `apps/mobile/src/features/keyboard/commandPaletteItems.ts:15-27`.
 */
data class CommandPaletteItem(
    val key: String,
    val kind: CommandPaletteItemKind,
    val title: String,
    val detail: String? = null,
    val searchTerms: List<String>,
    val threadSearch: ThreadSearchSubject? = null,
    val secondary: Boolean = false,
    val projectKey: String? = null,
    val run: () -> Unit,
)

/**
 * Ranked command palette entry returned by [filterCommandPaletteItems].
 *
 * Ported from `apps/mobile/src/features/keyboard/commandPaletteItems.ts:29-36`.
 */
data class CommandPaletteResult(
    val item: CommandPaletteItem,
    val fromMessages: Boolean = false,
    val titleRanges: List<SearchRange> = emptyList(),
    val matchHint: SearchMatchHint? = null,
)

private data class PaletteItemMatch(
    override val score: Double,
    override val quality: Double,
    override val strong: Boolean,
    override val pickedAt: Long?,
    override val pickedExactly: Boolean,
    override val groupQuality: Double?,
    override val wholeWords: Boolean?,
    val ranges: List<SearchRange>,
    val explain: (() -> SearchMatchHint?)?,
) : RankableSearchMatch

/**
 * Ranks command palette items like the web and RN palettes: a leading `>` restricts results to
 * actions only; non-empty queries rank action, thread, and project groups by their best match
 * class (tie-breaking in that order), placing secondary rows last without letting them decide
 * group position, and appending unshown [messageMatchKeys] thread hits last.
 *
 * Ported from `apps/mobile/src/features/keyboard/commandPaletteItems.ts:44-103`.
 */
fun filterCommandPaletteItems(
    items: List<CommandPaletteItem>,
    query: String,
    messageMatchKeys: List<String>,
    nowMs: Long = System.currentTimeMillis(),
): List<CommandPaletteResult> {
    val actionsOnly = query.startsWith(">")
    val typed = if (actionsOnly) query.substring(1) else query
    val normalizedQuery = foldSearchQuery(typed)
    val currentWords = FormerKoreanWords.inCurrentWords(typed)?.let(::foldSearchQuery)
    val candidates = if (actionsOnly) {
        items.filter { it.kind == CommandPaletteItemKind.ACTION }
    } else {
        items
    }
    if (normalizedQuery.isEmpty()) {
        return candidates
            .filter { it.kind != CommandPaletteItemKind.PROJECT }
            .map { CommandPaletteResult(item = it) }
    }

    // On equal match classes, groups keep this order, as on web and RN.
    val kinds = listOf(
        CommandPaletteItemKind.ACTION,
        CommandPaletteItemKind.THREAD,
        CommandPaletteItemKind.PROJECT,
    )
    val groups = rankSearchGroups(
        groups = kinds.map { kind ->
            SearchGroupInput(
                group = kind,
                items = candidates.filter { it.kind == kind },
            )
        },
        score = { item, options, _ ->
            val raw = scorePaletteItem(item, normalizedQuery, options, nowMs)
                ?: currentWords?.let { scorePaletteItem(item, it, options, nowMs) }
            // The open thread, listed last, does not decide where its group sits.
            if (raw != null && item.secondary) raw.copy(groupQuality = 0.0) else raw
        },
    )

    val threadsMatch = groups.any { it.group == CommandPaletteItemKind.THREAD }
    val ranked = groups.flatMap { (group, entries) ->
        val limit = when {
            group == CommandPaletteItemKind.THREAD -> PALETTE_THREAD_LIMIT
            threadsMatch && !actionsOnly -> PALETTE_SECONDARY_LIMIT
            else -> entries.size
        }
        entries
            .sortedBy { if (it.item.secondary) 1 else 0 }
            .take(limit)
            .map { (item, match) ->
                // Built only for the rows shown.
                val matchHint = match.explain?.invoke()
                CommandPaletteResult(
                    item = item,
                    fromMessages = false,
                    titleRanges = match.ranges,
                    matchHint = matchHint,
                )
            }
    }
    if (actionsOnly) return ranked

    val listed = ranked.mapTo(HashSet(ranked.size)) { it.item.key }
    val threadByKey = items
        .filter { it.kind == CommandPaletteItemKind.THREAD }
        .associateBy { it.key }
    val fromMessages = messageMatchKeys.mapNotNull { key ->
        val item = threadByKey[key]
        if (item != null && key !in listed) {
            CommandPaletteResult(item = item, fromMessages = true)
        } else {
            null
        }
    }
    return ranked + fromMessages
}

private fun scorePaletteItem(
    item: CommandPaletteItem,
    normalizedQuery: String,
    options: SearchScoreOptions,
    nowMs: Long,
): PaletteItemMatch? {
    val threadSubject = item.threadSearch
    return if (threadSubject != null) {
        scoreThreadSearch(
            normalizedQuery = normalizedQuery,
            thread = threadSubject,
            nowMs = nowMs,
            options = ThreadSearchOptions(typos = options.typos),
        )?.let { match ->
            PaletteItemMatch(
                score = match.score,
                quality = match.quality,
                strong = match.strong,
                pickedAt = match.pickedAt,
                pickedExactly = match.pickedExactly,
                groupQuality = match.groupQuality,
                wholeWords = match.wholeWords,
                ranges = match.ranges,
                explain = match.explain,
            )
        }
    } else {
        scoreSearchTerms(
            normalizedQuery = normalizedQuery,
            terms = listOf(item.title) + item.searchTerms,
            options = options,
        )?.let { match ->
            PaletteItemMatch(
                score = match.score,
                quality = match.quality,
                strong = match.strong,
                pickedAt = null,
                pickedExactly = false,
                groupQuality = match.groupQuality,
                wholeWords = null,
                ranges = match.ranges,
                explain = null,
            )
        }
    }
}

/**
 * Wraps keyboard selection index by [direction] within `[0, count)`, returning `0` when empty.
 *
 * Ported from `apps/mobile/src/features/keyboard/commandPaletteItems.ts:105-107`.
 */
fun nextPaletteIndex(index: Int, direction: Int, count: Int): Int {
    if (count <= 0) return 0
    return ((index + direction) % count + count) % count
}

/**
 * Builds the Memory navigation command palette action with all search aliases.
 * Navigation aliases only; destructive work always stays in the Memory screen.
 *
 * Ported from `apps/mobile/src/features/keyboard/commandPaletteItems.ts:109-128`.
 */
fun memoryPaletteItem(title: String, run: () -> Unit): CommandPaletteItem =
    CommandPaletteItem(
        key = "memory",
        kind = CommandPaletteItemKind.ACTION,
        title = title,
        searchTerms = listOf(
            "Open memory",
            "memory",
            "remember",
            "forget",
            "conflict",
            "revert",
            "sync",
            "import",
            "owner",
            "original",
        ),
        run = run,
    )
