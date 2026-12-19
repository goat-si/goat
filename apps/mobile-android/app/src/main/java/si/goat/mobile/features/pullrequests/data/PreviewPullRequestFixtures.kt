package si.goat.mobile.features.pullrequests.data

import si.goat.mobile.core.HostConnectionSummary

/**
 * Demo data for Preview builds and tests only (PreviewGoatCoreClient). Never used by the live or unbound clients.
 */
internal object PreviewPullRequestFixtures {
    /** The Preview workspace's Mac Studio (PreviewFixtures.initialHosts), where the demo PRs live. */
    const val OFFICE = "host-mac-lan"
    const val VIEWER = "jun"

    /**
     * The PR view of the Preview workspace's machines: same ids, online exactly when the workspace says so, so a
     * thread's machine (ThreadSummary.environmentId) is the machine its PR calls go to.
     */
    fun environmentsFor(hosts: List<HostConnectionSummary>): List<PullRequestEnvironment> = hosts.map { host ->
        PullRequestEnvironment(
            id = host.id,
            name = host.name,
            connected = host.isOnline && !host.authExpired,
            canWriteSourceControl = true,
            canOperate = true,
            canWatch = true,
            linksThreads = true,
            reviewGuidesEnabled = true,
        )
    }

    private val jun = PullRequestActor("jun", "Jun Park")
    private val mina = PullRequestActor("mina", "Mina Choi")
    private val leo = PullRequestActor("leo", "Leo Martin")
    private val renovate = PullRequestActor("renovate", null, isBot = true)
    val actors = listOf(jun, mina, leo, renovate)

    private val android = PullRequestLabel("android", "3DDC84", "Native Android app")
    private val review = PullRequestLabel("needs review", "FBCA04", null)
    private val pen = PullRequestLabel("pen", "1D76DB", "Pen relay")
    private val deps = PullRequestLabel("dependencies", "0366D6", null)
    val labels = listOf(android, review, pen, deps)

    private fun entry(
        project: String,
        repository: String,
        number: Int,
        title: String,
        author: PullRequestActor,
        head: String,
        state: PullRequestState,
        updatedAt: String,
        isDraft: Boolean = false,
        mergeability: PullRequestMergeability = PullRequestMergeability.MERGEABLE,
        additions: Int = 0,
        deletions: Int = 0,
        reviewRequested: Boolean = false,
        labels: List<PullRequestLabel> = emptyList(),
        decision: PullRequestReviewDecision? = null,
        checks: PullRequestChecksState? = null,
    ) = PullRequestListEntry(
        provider = "github",
        host = "github.com",
        projectId = project,
        projectTitle = if (project == "proj-goat") "goat" else "pen",
        repository = repository,
        number = number,
        title = title,
        url = "https://github.com/$repository/pull/$number",
        author = author,
        headBranch = head,
        baseBranch = "main",
        state = state,
        isDraft = isDraft,
        mergeability = mergeability,
        additions = additions,
        deletions = deletions,
        createdAt = "2026-12-1" + (number % 8) + "T09:00:00Z",
        updatedAt = updatedAt,
        viewerReviewRequested = reviewRequested,
        labels = labels,
        reviewDecision = decision,
        checksState = checks,
    )

    val entries = listOf(
        entry(
            "proj-goat", "goat-si/goat", 6537, "Android inline review and decisions", mina, "android/review-decisions",
            PullRequestState.OPEN, "2026-12-19T00:40:00Z", additions = 1240, deletions = 86, reviewRequested = true,
            labels = listOf(android, review), decision = PullRequestReviewDecision.REVIEW_REQUIRED,
            checks = PullRequestChecksState.PASSING,
        ),
        entry(
            "proj-goat", "goat-si/goat", 6550, "Settings: notification privacy copy", jun, "settings/privacy-copy",
            PullRequestState.OPEN, "2026-12-18T22:15:00Z", additions = 42, deletions = 18, labels = listOf(android),
            decision = PullRequestReviewDecision.APPROVED, checks = PullRequestChecksState.PENDING,
        ),
        entry(
            "proj-goat", "goat-si/goat", 6541, "Fix relay reconnect backoff", jun, "pen/reconnect-backoff",
            PullRequestState.OPEN, "2026-12-18T19:02:00Z", isDraft = true, additions = 77, deletions = 31,
            labels = listOf(pen), checks = PullRequestChecksState.FAILING,
        ),
        entry(
            "proj-pen", "goat-si/pen", 812, "Relay: resume streams after sleep", leo, "relay/resume-after-sleep",
            PullRequestState.OPEN, "2026-12-18T11:30:00Z", mergeability = PullRequestMergeability.CONFLICTING,
            additions = 310, deletions = 122, labels = listOf(pen),
            decision = PullRequestReviewDecision.CHANGES_REQUESTED, checks = PullRequestChecksState.FAILING,
        ),
        entry(
            "proj-goat", "goat-si/goat", 6520, "Bump Kotlin to 2.1.20", renovate, "renovate/kotlin-2.x",
            PullRequestState.MERGED, "2026-12-17T08:45:00Z", additions = 6, deletions = 6, labels = listOf(deps),
        ),
        entry(
            "proj-goat", "goat-si/goat", 6499, "Remove the legacy pairing banner", mina, "pairing/drop-banner",
            PullRequestState.CLOSED, "2026-12-16T14:20:00Z", additions = 12, deletions = 140,
        ),
    )

    val githubCapabilities = PullRequestCapabilities(
        diff = true,
        comment = true,
        actions = PullRequestAction.entries.toList(),
        mergeMethods = listOf(PullRequestMergeMethod.MERGE, PullRequestMergeMethod.SQUASH, PullRequestMergeMethod.REBASE),
        search = true,
        review = PullRequestReviewCapabilities(
            inlineComment = true,
            rangeComment = true,
            reply = true,
            resolve = true,
            verdicts = PullRequestReviewVerdict.entries.toList(),
        ),
        reviewers = PullRequestReviewerCapabilities(request = true, listCandidates = true, searchCandidates = true),
        deleteBranch = true,
        updateMethods = PullRequestUpdateMethod.entries.toList(),
        reactions = true,
        viewedFiles = true,
        edit = PullRequestEditCapabilities(changeRequest = true, comment = true, maintainerEdits = true),
        labels = true,
        mentions = true,
    )

    fun bodyFor(number: Int): String = when (number) {
        6537 -> "Ports the inline review and decision history screens.\n\n- Unified diff parser with word diffs\n" +
            "- Decision inbox history per machine\n\nCloses #6401."
        812 -> "Streams now resume from the last acknowledged offset after the laptop sleeps."
        else -> ""
    }

    fun headSha(number: Int): String = "a66bf5f2" + number.toString().padStart(8, '0')

    fun patchFor(number: Int): String = when (number) {
        812 -> RELAY_PATCH
        else -> REVIEW_PATCH
    }

    private val REVIEW_PATCH = listOf(
        "diff --git a/app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt b/app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
        "--- a/app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
        "+++ b/app/src/main/java/si/goat/mobile/review/ReviewWordDiff.kt",
        "@@ -10,7 +10,9 @@ object ReviewWordDiff {",
        "     fun ranges(old: String, new: String): List<IntRange> {",
        "-        if (old == new) return emptyList()",
        "+        if (old == new || old.isEmpty()) return emptyList()",
        "+        val tokens = tokenize(new)",
        "         val prefix = old.commonPrefixWith(new).length",
        "-        return listOf(prefix until new.length)",
        "+        return tokens.filter { it.first >= prefix }",
        "     }",
        " }",
        "diff --git a/app/src/test/java/si/goat/mobile/review/ReviewWordDiffTest.kt b/app/src/test/java/si/goat/mobile/review/ReviewWordDiffTest.kt",
        "new file mode 100644",
        "--- /dev/null",
        "+++ b/app/src/test/java/si/goat/mobile/review/ReviewWordDiffTest.kt",
        "@@ -0,0 +1,6 @@",
        "+class ReviewWordDiffTest {",
        "+    @Test",
        "+    fun emptyOldTextHasNoRanges() {",
        "+        assertEquals(emptyList<IntRange>(), ReviewWordDiff.ranges(\"\", \"a\"))",
        "+    }",
        "+}",
    ).joinToString("\n", postfix = "\n")

    private val RELAY_PATCH = listOf(
        "diff --git a/relay/stream.go b/relay/stream.go",
        "--- a/relay/stream.go",
        "+++ b/relay/stream.go",
        "@@ -40,6 +40,8 @@ func (s *Stream) Resume(offset int64) error {",
        " \tif s.closed {",
        " \t\treturn ErrClosed",
        " \t}",
        "+\t// Resume from the last acknowledged offset.",
        "+\toffset = max(offset, s.acked)",
        " \treturn s.seek(offset)",
        " }",
    ).joinToString("\n", postfix = "\n")
}
