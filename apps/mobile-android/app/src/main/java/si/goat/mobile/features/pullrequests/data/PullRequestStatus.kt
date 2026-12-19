package si.goat.mobile.features.pullrequests.data

/**
 * Status wording from apps/mobile/src/features/pull-requests/pullRequestStatus.ts. Screens map [StatusTone] to the
 * theme tokens (success = statusOnline, danger, warning, muted = foregroundMuted).
 */
enum class StatusTone { SUCCESS, DANGER, WARNING, MUTED }

enum class StatusGlyph { PASSED, FAILED, PENDING, MINUS, SKIPPED, REVIEWERS, COMMENT }

data class PullRequestStatusLabel(val label: String, val tone: PullRequestStateTone)

/** PR state tones: the prOpen, prMerged, prClosed and draft (muted) tokens. */
enum class PullRequestStateTone { OPEN, MERGED, CLOSED, DRAFT }

data class CheckStatusLabel(val label: String, val glyph: StatusGlyph, val tone: StatusTone)

data class StatusSummary(
    val label: String,
    val title: String,
    val count: String?,
    val glyph: StatusGlyph,
    val tone: StatusTone,
)

data class ReviewEntry(val comment: PullRequestComment, val state: String, val outdated: Boolean)

data class ReviewSummary(
    val title: String,
    val count: String,
    val glyph: StatusGlyph,
    val tone: StatusTone,
    val reviews: List<ReviewEntry>,
)

object PullRequestStatus {
    /** pullRequestStatus (pullRequestStatus.ts:48-50): Draft only while open. */
    fun state(state: PullRequestState, isDraft: Boolean): PullRequestStatusLabel = when {
        isDraft && state == PullRequestState.OPEN -> PullRequestStatusLabel("Draft", PullRequestStateTone.DRAFT)
        state == PullRequestState.OPEN -> PullRequestStatusLabel("Open", PullRequestStateTone.OPEN)
        state == PullRequestState.MERGED -> PullRequestStatusLabel("Merged", PullRequestStateTone.MERGED)
        else -> PullRequestStatusLabel("Closed", PullRequestStateTone.CLOSED)
    }

    /** pullRequestConflict (pullRequestStatus.ts:52-60). */
    fun conflict(state: PullRequestState, isDraft: Boolean, mergeability: PullRequestMergeability?, baseBranch: String?): String? {
        if (state != PullRequestState.OPEN || isDraft || mergeability != PullRequestMergeability.CONFLICTING) return null
        return if (!baseBranch.isNullOrEmpty()) "Conflicts with $baseBranch" else "Has conflicts"
    }

    /** checkStatus (pullRequestStatus.ts:62-93). */
    fun check(check: PullRequestCheck): CheckStatusLabel = when (check.status) {
        PullRequestCheckStatus.SUCCESS -> CheckStatusLabel("Passed", StatusGlyph.PASSED, StatusTone.SUCCESS)
        PullRequestCheckStatus.FAILURE -> CheckStatusLabel("Failed", StatusGlyph.FAILED, StatusTone.DANGER)
        PullRequestCheckStatus.ACTION_REQUIRED -> CheckStatusLabel("Action required", StatusGlyph.FAILED, StatusTone.WARNING)
        PullRequestCheckStatus.PENDING -> CheckStatusLabel("Pending", StatusGlyph.PENDING, StatusTone.WARNING)
        PullRequestCheckStatus.CANCELLED -> CheckStatusLabel("Cancelled", StatusGlyph.MINUS, StatusTone.MUTED)
        PullRequestCheckStatus.SKIPPED -> CheckStatusLabel("Skipped", StatusGlyph.SKIPPED, StatusTone.MUTED)
        PullRequestCheckStatus.NEUTRAL -> CheckStatusLabel("Neutral", StatusGlyph.MINUS, StatusTone.MUTED)
    }

    fun isFailing(check: PullRequestCheck) =
        check.status == PullRequestCheckStatus.FAILURE || check.status == PullRequestCheckStatus.CANCELLED

    /** pullRequestChecksSummary (pullRequestStatus.ts:99-145). */
    fun checksSummary(checks: List<PullRequestCheck>): StatusSummary {
        val failed = checks.count(::isFailing)
        val required = checks.count { it.status == PullRequestCheckStatus.ACTION_REQUIRED }
        val pending = checks.count { it.status == PullRequestCheckStatus.PENDING }
        val passed = checks.count { it.status == PullRequestCheckStatus.SUCCESS }
        val count = if (checks.isNotEmpty()) "$passed of ${checks.size}" else null
        return when {
            failed > 0 -> {
                val text = "$failed ${if (failed == 1) "check" else "checks"} failing"
                StatusSummary(text, text, count, StatusGlyph.FAILED, StatusTone.DANGER)
            }
            required > 0 -> StatusSummary(
                "$required ${if (required == 1) "needs" else "need"} attention",
                "Checks need attention",
                "$required awaiting action",
                StatusGlyph.FAILED,
                StatusTone.WARNING,
            )
            pending > 0 -> StatusSummary("$pending pending", "Checks running", "$pending pending", StatusGlyph.PENDING, StatusTone.WARNING)
            passed > 0 -> StatusSummary(
                "$passed of ${checks.size} passed",
                if (passed == checks.size) "All checks passed" else "Checks completed",
                count,
                StatusGlyph.PASSED,
                StatusTone.SUCCESS,
            )
            else -> StatusSummary(
                if (checks.isNotEmpty()) "${checks.size} completed" else "No checks reported",
                if (checks.isNotEmpty()) "Checks completed" else "No checks reported",
                count,
                StatusGlyph.MINUS,
                StatusTone.MUTED,
            )
        }
    }

    /** normalizedReviewState (pullRequestStatus.ts:148-150). */
    fun normalizedReviewState(reviewState: String?): String? = reviewState?.uppercase()?.replace("-", "_")

    /** pullRequestReviewSummary (pullRequestStatus.ts:152-218). */
    fun reviewSummary(reviewers: List<PullRequestActor>, activity: PullRequestActivity?): ReviewSummary {
        val latest = LinkedHashMap<String, Pair<PullRequestComment, String>>()
        val commented = LinkedHashMap<String, Pair<PullRequestComment, String>>()
        for (review in activity?.comments.orEmpty()) {
            val state = normalizedReviewState(review.reviewState)
            if (review.kind != PullRequestCommentKind.REVIEW || state.isNullOrEmpty()) continue
            val key = review.author?.login ?: review.id
            if (state == "COMMENTED") {
                val previous = commented[key]
                if (previous == null || epoch(review.createdAt) >= epoch(previous.first.createdAt)) commented[key] = review to state
                continue
            }
            if (state !in setOf("APPROVED", "CHANGES_REQUESTED", "DISMISSED")) continue
            val previous = latest[key]
            if (previous == null || epoch(review.createdAt) >= epoch(previous.first.createdAt)) latest[key] = review to state
        }
        val newestCommit = activity?.commits.orEmpty().maxOfOrNull { epoch(it.committedDate) } ?: 0L
        val reviews = (
            latest.values.filter { it.second != "DISMISSED" } +
                commented.filterKeys { it !in latest }.values
            ).map { (comment, state) ->
            ReviewEntry(comment, state, outdated = state == "APPROVED" && epoch(comment.createdAt) < newestCommit)
        }
        val requested = reviews.filter { it.state == "CHANGES_REQUESTED" }
        val approved = reviews.filter { it.state == "APPROVED" && !it.outdated }
        if (requested.isNotEmpty()) {
            val n = requested.size
            return ReviewSummary("Changes requested", "$n ${if (n == 1) "reviewer" else "reviewers"}", StatusGlyph.FAILED, StatusTone.DANGER, reviews)
        }
        if (approved.isNotEmpty()) {
            val author = approved.first().comment.author
            val title = if (approved.size == 1 && author != null) "Approved by ${author.login}" else "Reviews approved"
            return ReviewSummary(title, "${approved.size} approved", StatusGlyph.PASSED, StatusTone.SUCCESS, reviews)
        }
        val comments = reviews.filter { it.state == "COMMENTED" }
        if (comments.isNotEmpty() && reviewers.isEmpty()) {
            return ReviewSummary("Reviews", "${comments.size} commented", StatusGlyph.COMMENT, StatusTone.MUTED, reviews)
        }
        return ReviewSummary(
            title = if (reviewers.isNotEmpty()) "Awaiting review" else "Request a review",
            count = if (reviewers.isNotEmpty()) "${reviewers.size} requested" else "None assigned",
            glyph = StatusGlyph.REVIEWERS,
            tone = StatusTone.MUTED,
            reviews = reviews,
        )
    }

    /** pullRequestBranchSummary (pullRequestStatus.ts:220-227). */
    fun branchSummary(detail: PullRequestDetail): String = when {
        detail.mergeability == PullRequestMergeability.CONFLICTING -> "Has conflicts"
        detail.baseComparison == PullRequestBaseComparison.BEHIND -> "${detail.behindBy ?: ""} behind ${detail.baseBranch}".trim()
        detail.baseComparison == PullRequestBaseComparison.UP_TO_DATE -> "Up to date"
        detail.mergeability == PullRequestMergeability.MERGEABLE -> "No conflicts"
        else -> "Not reported"
    }

    /** pullRequestChecksStatus (pullRequestStatus.ts:229-235). */
    fun checksState(state: PullRequestChecksState): Pair<StatusGlyph, StatusTone> = when (state) {
        PullRequestChecksState.PASSING -> StatusGlyph.PASSED to StatusTone.SUCCESS
        PullRequestChecksState.FAILING -> StatusGlyph.FAILED to StatusTone.DANGER
        PullRequestChecksState.PENDING -> StatusGlyph.PENDING to StatusTone.WARNING
    }

    private fun epoch(iso: String): Long = PullRequestTime.epochMillis(iso)
}
