package si.goat.mobile.features.pullrequests.list

import si.goat.mobile.features.pullrequests.data.PullRequestChecksFilter
import si.goat.mobile.features.pullrequests.data.PullRequestDraftFilter
import si.goat.mobile.features.pullrequests.data.PullRequestListFilters
import si.goat.mobile.features.pullrequests.data.PullRequestReviewFilter

/** Result of parsing a pull request search query into free text and structured filters. */
data class ParsedPullRequestQuery(
    val text: String,
    val filters: PullRequestListFilters,
)

/** Updated query text and menu filters after a menu filter selection replaces a typed qualifier. */
data class PullRequestFilterChangeResult(
    val query: String,
    val filters: PullRequestListFilters,
)

/**
 * Port of `packages/goat2-client/src/shared/pullRequestQuery.ts` and
 * `packages/contracts/src/pullRequestAuthorFilter.ts`.
 */
object PullRequestQuery {
    private val REVIEW_VALUES: Map<String, PullRequestReviewFilter> = mapOf(
        "approved" to PullRequestReviewFilter.APPROVED,
        "changes_requested" to PullRequestReviewFilter.CHANGES_REQUESTED,
        "changes-requested" to PullRequestReviewFilter.CHANGES_REQUESTED,
        "required" to PullRequestReviewFilter.REVIEW_REQUIRED,
        "review-required" to PullRequestReviewFilter.REVIEW_REQUIRED,
        "none" to PullRequestReviewFilter.NONE,
    )

    private val CHECKS_VALUES: Map<String, PullRequestChecksFilter> = mapOf(
        "success" to PullRequestChecksFilter.PASSING,
        "passing" to PullRequestChecksFilter.PASSING,
        "failure" to PullRequestChecksFilter.FAILING,
        "failing" to PullRequestChecksFilter.FAILING,
    )

    private val IGNORED_SCOPE_QUALIFIERS = setOf(
        "is", "archived", "state", "repo", "org", "user", "sort",
    )

    private val QUERY_TOKEN = Regex("""(?:[^\s"]|"[^"]*")+""")
    private val QUALIFIER_REGEX = Regex("""^(-?)([A-Za-z][A-Za-z0-9_-]*):(.*)$""")
    private val COMMA_SPLIT_REGEX = Regex("""(?:[^,"]|"[^"]*")+""")
    private val AT_ME_REGEX = Regex("""^@?me$""", RegexOption.IGNORE_CASE)

    private const val MAX_QUALIFIER_VALUES = 10
    private const val MAX_QUALIFIER_LENGTH = 200
    private const val MAX_TEXT_LENGTH = 200

    private fun qualifierValue(raw: String): String = raw.replace("\"", "").trim()

    private fun splitQualifierList(raw: String): List<String> =
        COMMA_SPLIT_REGEX.findAll(raw)
            .map { qualifierValue(it.value) }
            .filter { it.isNotEmpty() }
            .toList()

    private fun authorKey(login: String): String =
        login.lowercase().replace(Regex("^@me$"), "me")

    private fun boundedNames(names: List<String>): List<String> =
        names.take(MAX_QUALIFIER_VALUES)
            .map { it.take(MAX_QUALIFIER_LENGTH).trim() }
            .filter { it.isNotEmpty() }

    /**
     * `parsePullRequestQuery` (packages/goat2-client/src/shared/pullRequestQuery.ts:53-147).
     */
    fun parse(raw: String): ParsedPullRequestQuery {
        val text = mutableListOf<String>()
        val labels = mutableListOf<List<String>>()
        val excludedLabels = mutableListOf<String>()
        var authorSeen = false
        var authorConflict = false
        var authorValue: String? = null
        var draft: PullRequestDraftFilter? = null
        var review: PullRequestReviewFilter? = null
        var checks: PullRequestChecksFilter? = null

        for (match in QUERY_TOKEN.findAll(raw)) {
            val token = match.value
            val qualifier = QUALIFIER_REGEX.matchEntire(token)
            val rawValue = qualifier?.groupValues?.get(3).orEmpty()
            val value = if (qualifier == null) "" else qualifierValue(rawValue)
            val negated = qualifier?.groupValues?.get(1) == "-"
            val qualifierKey = if (value.isEmpty()) "" else qualifier?.groupValues?.get(2)?.lowercase().orEmpty()

            var consumed = false
            when (qualifierKey) {
                "label" -> {
                    val names = boundedNames(splitQualifierList(rawValue))
                    if (names.isNotEmpty()) {
                        if (negated) excludedLabels.addAll(names) else labels.add(names)
                        consumed = true
                    }
                }
                "author" -> {
                    if (!negated) {
                        val login = value.take(MAX_QUALIFIER_LENGTH).trim()
                        if (!authorSeen) {
                            authorSeen = true
                            authorValue = login
                        } else if (authorConflict || authorValue == null || authorKey(authorValue) != authorKey(login)) {
                            authorConflict = true
                            authorValue = null
                        }
                        consumed = true
                    }
                }
                "draft" -> {
                    val lower = value.lowercase()
                    if (lower == "true" || lower == "false") {
                        draft = if ((lower == "true") != negated) {
                            PullRequestDraftFilter.ONLY
                        } else {
                            PullRequestDraftFilter.HIDE
                        }
                        consumed = true
                    }
                }
                "review" -> {
                    val decision = if (!negated) REVIEW_VALUES[value.lowercase()] else null
                    if (decision != null) {
                        review = decision
                        consumed = true
                    }
                }
                "status", "checks" -> {
                    val state = if (!negated) CHECKS_VALUES[value.lowercase()] else null
                    if (state != null) {
                        checks = state
                        consumed = true
                    }
                }
                in IGNORED_SCOPE_QUALIFIERS -> {
                    consumed = true
                }
                "" -> Unit
                else -> {
                    if (!negated && qualifierKey == "type" && value.lowercase() == "pr") {
                        consumed = true
                    } else if (!value.startsWith("/")) {
                        val namespace = "${qualifier?.groupValues?.get(2).orEmpty()}:"
                        val names = boundedNames(
                            splitQualifierList("$namespace$rawValue")
                                .mapIndexed { index, name ->
                                    if (index == 0 || name.contains(":")) name else "$namespace$name"
                                }
                                .filterIndexed { index, name -> index > 0 || name != namespace },
                        )
                        if (names.isNotEmpty()) {
                            if (negated) excludedLabels.addAll(names) else labels.add(names)
                            consumed = true
                        }
                    }
                }
            }
            if (!consumed) text.add(token)
        }

        return ParsedPullRequestQuery(
            text = text.joinToString(" ").take(MAX_TEXT_LENGTH).trim(),
            filters = PullRequestListFilters(
                draft = draft,
                review = review,
                checks = checks,
                labels = labels.take(MAX_QUALIFIER_VALUES).takeIf { it.isNotEmpty() },
                excludedLabels = excludedLabels.take(MAX_QUALIFIER_VALUES).takeIf { it.isNotEmpty() },
                author = if (!authorConflict) authorValue else null,
            ),
        )
    }

    /**
     * `pullRequestMenuFilters` (packages/goat2-client/src/shared/pullRequestQuery.ts:156-166):
     * shows a typed radio qualifier in place of the menu's stored value.
     */
    fun menuFilters(
        typed: PullRequestListFilters,
        menuFilters: PullRequestListFilters,
    ): PullRequestListFilters = menuFilters.copy(
        draft = typed.draft ?: menuFilters.draft,
        review = typed.review ?: menuFilters.review,
        checks = typed.checks ?: menuFilters.checks,
    )

    /**
     * `applyPullRequestFilterChange` (packages/goat2-client/src/shared/pullRequestQuery.ts:172-206):
     * strips replaced typed qualifiers from the query text so the menu selection takes effect.
     */
    fun applyFilterChange(
        query: String,
        menuFilters: PullRequestListFilters,
        next: PullRequestListFilters,
    ): PullRequestFilterChangeResult {
        val typed = parse(query).filters
        val draftChanged = next.draft != (typed.draft ?: menuFilters.draft)
        val reviewChanged = next.review != (typed.review ?: menuFilters.review)
        val checksChanged = next.checks != (typed.checks ?: menuFilters.checks)

        val replaceDraft = typed.draft != null && draftChanged
        val replaceReview = typed.review != null && reviewChanged
        val replaceChecks = typed.checks != null && checksChanged

        val nextQuery = if (!replaceDraft && !replaceReview && !replaceChecks) {
            query
        } else {
            val matches = QUERY_TOKEN.findAll(query).toList()
            var rest = query
            for (index in matches.indices.reversed()) {
                val match = matches[index]
                val tokenFilters = parse(match.value).filters
                val remove = (replaceDraft && tokenFilters.draft != null) ||
                    (replaceReview && tokenFilters.review != null) ||
                    (replaceChecks && tokenFilters.checks != null)
                if (remove) {
                    val start = match.range.first
                    val end = match.range.last + 1
                    rest = rest.substring(0, start) + rest.substring(end).trimStart()
                }
            }
            rest.trim()
        }

        return PullRequestFilterChangeResult(
            query = nextQuery,
            filters = next.copy(
                draft = if (draftChanged) next.draft else menuFilters.draft,
                review = if (reviewChanged) next.review else menuFilters.review,
                checks = if (checksChanged) next.checks else menuFilters.checks,
            ),
        )
    }

    /**
     * `resolvePullRequestAuthorFilter` (packages/contracts/src/pullRequestAuthorFilter.ts:7-14).
     */
    fun resolveAuthorFilter(author: String, viewer: String?): String {
        val trimmed = author.trim()
        if (!AT_ME_REGEX.matches(trimmed)) return trimmed
        return if (viewer.isNullOrBlank()) trimmed else viewer
    }
}
