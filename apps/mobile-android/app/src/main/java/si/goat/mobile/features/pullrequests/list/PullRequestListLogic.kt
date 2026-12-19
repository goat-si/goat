package si.goat.mobile.features.pullrequests.list

import si.goat.mobile.features.pullrequests.data.PullRequestDiffStat
import si.goat.mobile.features.pullrequests.data.PullRequestInvolvement
import si.goat.mobile.features.pullrequests.data.PullRequestLabel
import si.goat.mobile.features.pullrequests.data.PullRequestListEntry
import si.goat.mobile.features.pullrequests.data.PullRequestListFilters
import si.goat.mobile.features.pullrequests.data.PullRequestListInput
import si.goat.mobile.features.pullrequests.data.PullRequestListResult
import si.goat.mobile.features.pullrequests.data.PullRequestListState
import si.goat.mobile.features.pullrequests.data.PullRequestReviewDecision
import si.goat.mobile.features.pullrequests.data.PullRequestReviewFilter
import si.goat.mobile.features.pullrequests.data.PullRequestDraftFilter
import si.goat.mobile.features.pullrequests.data.PullRequestState
import si.goat.mobile.features.pullrequests.data.PullRequestTime
import si.goat.mobile.features.pullrequests.data.StatusTone

/** One PR list entry scoped to its source environment (`pullRequestList.ts:68-70`). */
data class EnvironmentPullRequestListEntry(
    val environmentId: String,
    val entry: PullRequestListEntry,
    val observedAt: Long = 0L,
)

/** A project option offered in the Project filter menu (`pullRequestList.ts:36-57`). */
data class PullRequestProjectOption(
    val id: String,
    val title: String,
    val environmentId: String,
    val isScratch: Boolean = false,
    val canonicalRepoKey: String? = null,
)

/** Error scoped to an environment (`pullRequestList.ts:72-80`). */
data class EnvironmentPullRequestListError(
    val environmentId: String,
    val projectTitle: String,
    val message: String,
    val unreachable: Boolean = false,
)

/** Paginated PR list accumulator for one environment (`pullRequestList.ts:285-292`). */
data class PullRequestListPages(
    val head: PullRequestListResult,
    val entries: List<PullRequestListEntry>,
    val observedAtByKey: Map<String, Long> = emptyMap(),
    val nextCursors: Map<String, String> = head.nextCursors,
    val truncated: Boolean = head.truncated,
    val limit: Int = PR_LIST_PAGE_SIZE,
    val continued: Boolean = false,
)

/** Merged multi-environment PR list result (`pullRequestList.ts:248-271`). */
data class MergedPullRequestListData(
    val entries: List<EnvironmentPullRequestListEntry> = emptyList(),
    val viewers: Map<String, String> = emptyMap(),
    val localSearchHosts: Set<String> = emptySet(),
    val errors: List<EnvironmentPullRequestListError> = emptyList(),
    val hasProviders: Boolean = false,
    val loadedSourceCount: Int = 0,
    val continued: Boolean = false,
)

/** Facets extracted from loaded PR entries (`pullRequestList.ts:390-400`). */
data class PullRequestFacets(
    val authors: List<String> = emptyList(),
    val labels: List<String> = emptyList(),
    val labelColors: Map<String, String> = emptyMap(),
)

/** Cache of diff stats keyed by PR (`pullRequestList.ts:121-178`). */
data class PullRequestStatsCache(
    val stats: Map<String, PullRequestDiffStat> = emptyMap(),
    val updatedAt: Map<String, String> = emptyMap(),
)

/** Row review status badge model (`pullRequestList.ts:476-507`). */
data class PullRequestListReviewStatus(
    val label: String,
    val accessibleLabel: String,
    val tone: StatusTone,
    val kind: Kind,
) {
    enum class Kind { CHANGES_REQUESTED, APPROVED, YOUR_REVIEW, REVIEW_REQUIRED }
}

const val PR_LIST_PAGE_SIZE = 30
private const val FILTER_CHOICE_LIMIT = 100
private const val MAX_SELECTED_LABELS = 10
private val HEX_COLOR_REGEX = Regex("""^[\da-f]{6}$""", RegexOption.IGNORE_CASE)

/**
 * Pure list logic ported from `apps/mobile/src/features/pull-requests/pullRequestList.ts`
 * and `pullRequestEnvironmentFallback.ts`.
 */
object PullRequestListLogic {

    fun withoutScratchProjectScope(
        controls: PullRequestListControls,
        projects: List<PullRequestProjectOption>,
    ): PullRequestListControls {
        val matchesScratch = projects.any { project ->
            project.isScratch &&
                project.id == controls.projectId &&
                project.environmentId == controls.projectEnvironmentId
        }
        return if (matchesScratch) {
            controls.copy(projectId = null, projectEnvironmentId = null)
        } else {
            controls
        }
    }

    /**
     * `pullRequestProjectChoices` (`pullRequestList.ts:38-60`).
     * Filters out scratch projects, scopes to [environmentId] when set, and disambiguates
     * duplicate project titles across environments using the environment label.
     */
    fun pullRequestProjectChoices(
        projects: List<PullRequestProjectOption>,
        environmentId: String?,
        controls: PullRequestListControls,
        environmentLabels: Map<String, String>,
        servesPullRequests: (String) -> Boolean,
    ): List<PullRequestProjectOption> {
        fun isSelected(project: PullRequestProjectOption): Boolean =
            project.id == controls.projectId && project.environmentId == controls.projectEnvironmentId

        val eligible = projects.filter { project ->
            !project.isScratch &&
                (environmentId == null || project.environmentId == environmentId) &&
                (servesPullRequests(project.environmentId) || isSelected(project))
        }
        val titleCounts = eligible.groupingBy { it.title.lowercase() }.eachCount()
        return eligible.map { project ->
            if ((titleCounts[project.title.lowercase()] ?: 0) > 1) {
                val envLabel = environmentLabels[project.environmentId]
                if (!envLabel.isNullOrBlank()) {
                    project.copy(title = "${project.title} ($envLabel)")
                } else {
                    project
                }
            } else {
                project
            }
        }
    }

    fun pullRequestListKey(entry: PullRequestListEntry): String =
        "${entry.host.lowercase()}:${entry.repository.lowercase()}:${entry.number}"

    fun scopedPullRequestListKey(item: EnvironmentPullRequestListEntry): String =
        "${item.environmentId}:${pullRequestListKey(item.entry)}"

    fun pullRequestStatKey(projectId: String, host: String?, repository: String, number: Int): String =
        "$projectId:${host.orEmpty()}:$repository:$number"

    fun pullRequestStatOf(
        stats: Map<String, PullRequestDiffStat>,
        entry: PullRequestListEntry,
    ): PullRequestDiffStat? =
        stats[pullRequestStatKey(entry.projectId, entry.host, entry.repository, entry.number)]
            ?: stats[pullRequestStatKey(entry.projectId, null, entry.repository, entry.number)]

    /** Invalidates cached diff stats whose entry's `updatedAt` moved (`pullRequestList.ts:137-166`). */
    fun withListedPullRequests(
        cache: PullRequestStatsCache,
        entries: List<PullRequestListEntry>,
    ): PullRequestStatsCache {
        val moved = entries.filter { entry ->
            cache.updatedAt[pullRequestStatKey(entry.projectId, entry.host, entry.repository, entry.number)] !=
                entry.updatedAt
        }
        if (moved.isEmpty()) return cache
        val nextStats = cache.stats.toMutableMap()
        val nextUpdated = cache.updatedAt.toMutableMap()
        for (entry in moved) {
            val keyWithHost = pullRequestStatKey(entry.projectId, entry.host, entry.repository, entry.number)
            val keyWithoutHost = pullRequestStatKey(entry.projectId, null, entry.repository, entry.number)
            nextStats.remove(keyWithHost)
            nextStats.remove(keyWithoutHost)
            nextUpdated[keyWithHost] = entry.updatedAt
        }
        return PullRequestStatsCache(stats = nextStats, updatedAt = nextUpdated)
    }

    fun withAnsweredPullRequestStats(
        cache: PullRequestStatsCache,
        answered: List<PullRequestDiffStat>,
    ): PullRequestStatsCache {
        if (answered.isEmpty()) return cache
        val nextStats = cache.stats.toMutableMap()
        for (row in answered) {
            nextStats[pullRequestStatKey(row.projectId, row.host, row.repository, row.number)] = row
        }
        return cache.copy(stats = nextStats)
    }

    /** `pullRequestListErrorMessages` (`pullRequestList.ts:72-102`). */
    fun pullRequestListErrorMessages(
        errors: List<EnvironmentPullRequestListError>,
        environmentLabels: Map<String, String>,
        includeErrorLabels: Boolean = true,
    ): List<String> {
        val unreachable = LinkedHashMap<String, String>()
        val messages = mutableListOf<String>()
        for (error in errors) {
            val label = environmentLabels[error.environmentId]?.takeIf { it.isNotEmpty() } ?: "Environment"
            if (error.unreachable) {
                unreachable[error.environmentId] = label
            } else {
                messages.add(
                    if (includeErrorLabels) "${error.projectTitle.ifEmpty { label }}: ${error.message}"
                    else error.message,
                )
            }
        }
        if (unreachable.isNotEmpty()) {
            val labelCounts = unreachable.values.groupingBy { it }.eachCount()
            val names = unreachable.map { (id, label) ->
                if (environmentLabels[id].isNullOrEmpty() || (labelCounts[label] ?: 0) > 1) {
                    "$label ($id)"
                } else {
                    label
                }
            }
            val noun = if (unreachable.size == 1) "environment" else "environments"
            messages.add(0, "Couldn't reach $noun: ${names.joinToString(", ")}")
        }
        return messages
    }

    fun mergePullRequestListEntries(
        previous: List<PullRequestListEntry>,
        previousObservedAt: Map<String, Long>,
        incoming: List<PullRequestListEntry>,
        incomingObservedAt: Long = 0L,
    ): Pair<List<PullRequestListEntry>, Map<String, Long>> {
        val entries = LinkedHashMap<String, PullRequestListEntry>(previous.size + incoming.size)
        val observed = previousObservedAt.toMutableMap()
        for (entry in previous) entries[pullRequestListKey(entry)] = entry
        for (entry in incoming) {
            val key = pullRequestListKey(entry)
            val heldObserved = observed[key] ?: 0L
            if (!entries.containsKey(key) || incomingObservedAt >= heldObserved) {
                entries[key] = entry
                observed[key] = incomingObservedAt
            }
        }
        val sorted = entries.values.sortedWith { a, b ->
            PullRequestTime.epochMillis(b.updatedAt).compareTo(PullRequestTime.epochMillis(a.updatedAt))
        }
        return sorted to observed
    }

    fun pullRequestListHead(
        previous: PullRequestListPages?,
        head: PullRequestListResult,
    ): PullRequestListPages {
        if (previous?.head === head) return previous
        return if (previous?.continued == true) {
            val (merged, observed) = mergePullRequestListEntries(
                previous = previous.entries,
                previousObservedAt = previous.observedAtByKey,
                incoming = head.entries,
            )
            previous.copy(head = head, entries = merged, observedAtByKey = observed)
        } else {
            PullRequestListPages(
                head = head,
                entries = head.entries,
                nextCursors = head.nextCursors,
                truncated = head.truncated,
                limit = PR_LIST_PAGE_SIZE,
                continued = false,
            )
        }
    }

    fun appendPullRequestListPage(
        previous: PullRequestListPages,
        page: PullRequestListResult,
        input: PullRequestListInput,
    ): PullRequestListPages {
        val (merged, observed) = mergePullRequestListEntries(
            previous = previous.entries,
            previousObservedAt = previous.observedAtByKey,
            incoming = page.entries,
        )
        return previous.copy(
            entries = merged,
            observedAtByKey = observed,
            nextCursors = page.nextCursors,
            truncated = page.truncated,
            limit = input.limit ?: PR_LIST_PAGE_SIZE,
            continued = true,
        )
    }

    fun patchPullRequestListEntry(
        pages: PullRequestListPages,
        target: PullRequestListEntry,
        observedAt: Long,
        transform: (PullRequestListEntry) -> PullRequestListEntry,
    ): PullRequestListPages {
        val targetKey = pullRequestListKey(target)
        val nextObserved = pages.observedAtByKey.toMutableMap()
        nextObserved[targetKey] = observedAt
        return pages.copy(
            entries = pages.entries.map { row ->
                if (pullRequestListKey(row) == targetKey) transform(row) else row
            },
            observedAtByKey = nextObserved,
        )
    }

    fun pullRequestListInput(
        controls: PullRequestListControls,
        query: String,
    ): PullRequestListInput {
        val parsed = PullRequestQuery.parse(query)
        val mergedFilters = mergeFilters(controls.filters, parsed.filters)
        return PullRequestListInput(
            state = controls.state,
            involvement = controls.involvement,
            filters = mergedFilters,
            projectId = controls.projectId,
            includeUpstream = if (controls.includeUpstream) true else null,
            limit = PR_LIST_PAGE_SIZE,
            query = parsed.text.takeIf { it.isNotEmpty() },
        )
    }

    fun nextPullRequestListInput(
        pages: PullRequestListPages,
        input: PullRequestListInput,
    ): PullRequestListInput? {
        if (pages.nextCursors.isNotEmpty()) {
            return input.copy(limit = PR_LIST_PAGE_SIZE, cursors = pages.nextCursors)
        }
        return if (pages.truncated && pages.limit < 500) {
            input.copy(limit = minOf(pages.limit + PR_LIST_PAGE_SIZE, 500), cursors = null)
        } else {
            null
        }
    }

    fun mergeEnvironmentPullRequestPages(
        sources: List<Pair<String, PullRequestListPages>>,
    ): MergedPullRequestListData {
        val viewers = LinkedHashMap<String, String>()
        val localSearchHosts = LinkedHashSet<String>()
        val entries = mutableListOf<EnvironmentPullRequestListEntry>()
        val errors = mutableListOf<EnvironmentPullRequestListError>()
        for ((envId, pages) in sources) {
            for (entry in pages.entries) {
                entries.add(
                    EnvironmentPullRequestListEntry(
                        environmentId = envId,
                        entry = entry,
                        observedAt = pages.observedAtByKey[pullRequestListKey(entry)] ?: 0L,
                    ),
                )
            }
            for ((host, viewer) in pages.head.viewers) {
                viewers["$envId $host"] = viewer
            }
            for (provider in pages.head.providers) {
                if (!provider.searchesOnHost) localSearchHosts.add("$envId ${provider.host}")
            }
            for (err in pages.head.errors) {
                errors.add(EnvironmentPullRequestListError(envId, err.projectTitle, err.message))
            }
        }
        return MergedPullRequestListData(
            entries = entries,
            viewers = viewers,
            localSearchHosts = localSearchHosts,
            errors = errors,
            hasProviders = sources.any { (_, pages) -> pages.head.providers.isNotEmpty() },
            loadedSourceCount = sources.size,
            continued = sources.any { (_, pages) -> pages.continued },
        )
    }

    /** `pullRequestFilterChoices` (`pullRequestList.ts:360-374`). */
    fun pullRequestFilterChoices(
        selected: List<String>,
        suggestions: List<String>,
        hosted: List<String>,
        query: String,
    ): List<String> {
        val needle = query.trim().lowercase()
        val loaded = suggestions.filter { it.lowercase().contains(needle) }
        val half = FILTER_CHOICE_LIMIT / 2
        return distinctIgnoringCase(
            selected + loaded.take(half) + hosted + loaded.drop(half),
        ).take(FILTER_CHOICE_LIMIT)
    }

    fun distinctIgnoringCase(values: List<String>): List<String> {
        val seen = HashSet<String>(values.size)
        return values.filter { seen.add(it.lowercase()) }
    }

    fun includesIgnoringCase(values: List<String>, value: String): Boolean =
        values.any { it.equals(value, ignoreCase = true) }

    fun toggledPullRequestLabels(selected: List<String>, label: String): List<String> =
        if (includesIgnoringCase(selected, label)) {
            selected.filterNot { it.equals(label, ignoreCase = true) }
        } else {
            (selected + label).take(MAX_SELECTED_LABELS)
        }

    fun pullRequestListFacets(entries: List<PullRequestListEntry>): PullRequestFacets =
        PullRequestFacets(
            authors = distinctIgnoringCase(entries.mapNotNull { it.author?.login }).sorted(),
            labels = distinctIgnoringCase(entries.flatMap { e -> e.labels.map { it.name } }).sorted(),
            labelColors = pullRequestLabelColors(entries.flatMap { it.labels }),
        )

    fun pullRequestLabelColors(labels: List<PullRequestLabel>): Map<String, String> {
        val colors = LinkedHashMap<String, String>()
        for (label in labels) {
            val key = label.name.lowercase()
            val color = pullRequestLabelColor(label.color)
            if (color != null && !colors.containsKey(key)) {
                colors[key] = color
            }
        }
        return colors
    }

    fun pullRequestLabelColor(color: String?): String? {
        val hex = color?.removePrefix("#") ?: return null
        return if (HEX_COLOR_REGEX.matches(hex)) "#$hex" else null
    }

    /** `filterPullRequestList` (`pullRequestList.ts:414-474`). */
    fun filterPullRequestList(
        entries: List<EnvironmentPullRequestListEntry>,
        controls: PullRequestListControls,
        viewers: Map<String, String>,
        query: String,
        localSearchHosts: Set<String>,
        connectedEnvironmentIds: Set<String>? = null,
    ): List<EnvironmentPullRequestListEntry> {
        val parsed = PullRequestQuery.parse(query)
        val words = parsed.text.lowercase().split(Regex("\\s+")).filter { it.isNotEmpty() }
        val filters = mergeFilters(controls.filters, parsed.filters)

        val filtered = entries.filter { scoped ->
            val entry = scoped.entry
            if (controls.state != PullRequestListState.ALL && entry.state.wire != controls.state.wire) {
                return@filter false
            }
            if (controls.projectId != null && entry.projectId != controls.projectId) {
                return@filter false
            }
            if (controls.projectEnvironmentId != null && scoped.environmentId != controls.projectEnvironmentId) {
                return@filter false
            }
            val viewerKey = "${scoped.environmentId} ${entry.host}"
            val viewer = viewers[viewerKey]
            if (controls.involvement == PullRequestInvolvement.REVIEWING && !entry.viewerReviewRequested) {
                return@filter false
            }
            if (
                controls.involvement == PullRequestInvolvement.AUTHORED &&
                (viewer == null || !entry.author?.login.equals(viewer, ignoreCase = true))
            ) {
                return@filter false
            }
            if (
                (filters.draft == PullRequestDraftFilter.ONLY && !entry.isDraft) ||
                (filters.draft == PullRequestDraftFilter.HIDE && entry.isDraft)
            ) {
                return@filter false
            }
            if (filters.author != null) {
                val resolved = PullRequestQuery.resolveAuthorFilter(filters.author, viewer)
                if (!entry.author?.login.equals(resolved, ignoreCase = true)) return@filter false
            }
            if (filters.review != null) {
                if (filters.review == PullRequestReviewFilter.NONE) {
                    if (entry.reviewDecision != null) return@filter false
                } else if (entry.reviewDecision != null && entry.reviewDecision.wire != filters.review.wire) {
                    return@filter false
                }
            }
            if (filters.checks != null && entry.checksState != null && entry.checksState.wire != filters.checks.wire) {
                return@filter false
            }
            val entryLabels = entry.labels.map { it.name.lowercase() }.toSet()
            if (filters.labels.orEmpty().any { group -> group.none { it.lowercase() in entryLabels } }) {
                return@filter false
            }
            if (filters.excludedLabels.orEmpty().any { it.lowercase() in entryLabels }) {
                return@filter false
            }
            if (words.isNotEmpty() && viewerKey in localSearchHosts) {
                val haystack = buildString {
                    append(entry.repository).append(" #").append(entry.number).append(' ')
                    append(entry.title).append(' ')
                    append(entry.author?.login.orEmpty()).append(' ')
                    append(entry.headBranch).append(' ').append(entry.baseBranch).append(' ')
                    append(entry.labels.joinToString(" ") { it.name })
                }.lowercase()
                if (!words.all { it in haystack }) return@filter false
            }
            true
        }

        fun reachable(item: EnvironmentPullRequestListEntry): Boolean =
            connectedEnvironmentIds == null || item.environmentId in connectedEnvironmentIds

        val unique = LinkedHashMap<String, EnvironmentPullRequestListEntry>(filtered.size)
        for (item in filtered) {
            val key = pullRequestListKey(item.entry)
            val held = unique[key]
            if (held == null || (!reachable(held) && reachable(item))) {
                unique[key] = item
            }
        }

        return unique.values.sortedWith { a, b ->
            when (controls.sort) {
                PullRequestListSort.CREATED ->
                    PullRequestTime.epochMillis(b.entry.createdAt).compareTo(PullRequestTime.epochMillis(a.entry.createdAt))
                PullRequestListSort.OLDEST ->
                    PullRequestTime.epochMillis(a.entry.updatedAt).compareTo(PullRequestTime.epochMillis(b.entry.updatedAt))
                PullRequestListSort.UPDATED ->
                    PullRequestTime.epochMillis(b.entry.updatedAt).compareTo(PullRequestTime.epochMillis(a.entry.updatedAt))
            }
        }
    }

    /** `pullRequestListReviewStatus` (`pullRequestList.ts:476-507`). */
    fun pullRequestListReviewStatus(entry: PullRequestListEntry): PullRequestListReviewStatus? = when {
        entry.reviewDecision == PullRequestReviewDecision.CHANGES_REQUESTED -> PullRequestListReviewStatus(
            label = "Changes",
            accessibleLabel = "Changes requested",
            tone = StatusTone.DANGER,
            kind = PullRequestListReviewStatus.Kind.CHANGES_REQUESTED,
        )
        entry.reviewDecision == PullRequestReviewDecision.APPROVED -> PullRequestListReviewStatus(
            label = "Approved",
            accessibleLabel = "Reviews approved",
            tone = StatusTone.SUCCESS,
            kind = PullRequestListReviewStatus.Kind.APPROVED,
        )
        entry.viewerReviewRequested -> PullRequestListReviewStatus(
            label = "Your review",
            accessibleLabel = "Your review requested",
            tone = StatusTone.WARNING,
            kind = PullRequestListReviewStatus.Kind.YOUR_REVIEW,
        )
        entry.reviewDecision == PullRequestReviewDecision.REVIEW_REQUIRED -> PullRequestListReviewStatus(
            label = "Review",
            accessibleLabel = "Review required",
            tone = StatusTone.MUTED,
            kind = PullRequestListReviewStatus.Kind.REVIEW_REQUIRED,
        )
        else -> null
    }

    /** `pullRequestListDiffStatsLabel` (`pullRequestList.ts:509-513`). */
    fun pullRequestListDiffStatsLabel(additions: Int, deletions: Int): String {
        val addWord = if (additions == 1) "addition" else "additions"
        val delWord = if (deletions == 1) "deletion" else "deletions"
        return "$additions $addWord, $deletions $delWord"
    }

    /** Delegates to [si.goat.mobile.features.pullrequests.list.pullRequestFallbackEnvironment]. */
    fun pullRequestFallbackEnvironment(
        target: PullRequestEnvironmentTarget,
        projects: List<PullRequestProjectOption>,
        environments: List<PullRequestFallbackEnvironmentInfo>,
    ): PullRequestFallbackMatch? =
        si.goat.mobile.features.pullrequests.list.pullRequestFallbackEnvironment(target, projects, environments)

    private fun mergeFilters(
        base: PullRequestListFilters,
        override: PullRequestListFilters,
    ): PullRequestListFilters = PullRequestListFilters(
        draft = override.draft ?: base.draft,
        review = override.review ?: base.review,
        checks = override.checks ?: base.checks,
        labels = override.labels ?: base.labels,
        excludedLabels = override.excludedLabels ?: base.excludedLabels,
        author = override.author ?: base.author,
    )
}
