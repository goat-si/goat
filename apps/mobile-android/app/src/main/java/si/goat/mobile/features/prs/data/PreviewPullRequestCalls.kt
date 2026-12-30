package si.goat.mobile.features.prs.data

import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.preview.PreviewFixtures
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.data.PreviewPullRequestFixtures as Fx

/**
 * In-memory [PullRequestCoreCalls] for Preview builds and tests. Writes change the demo state so a screen shows
 * the result of its own action; nothing leaves the device.
 */
class PreviewPullRequestCalls(private val hosts: PreviewPullRequestHosts = PreviewPullRequestHosts()) : PullRequestCoreCalls {
    private val lock = Any()
    private val entries = Fx.entries.associateBy { key(it.repository, it.number) }.toMutableMap()
    private val bodies = mutableMapOf<String, String>()
    private val requestedReviewers = mutableMapOf<String, List<PullRequestActor>>()
    private val activity = mutableMapOf<String, PullRequestActivity>()
    private val viewed = mutableMapOf<String, Map<String, PullRequestFileViewedState>>()
    private val threadLinks = mutableMapOf<Pair<String, String>, List<ThreadPullRequestLink>>()
    private var sequence = 1

    private fun key(repository: String, number: Int) = "$repository#$number"
    private fun key(ref: PullRequestRef) = key(ref.repository, ref.number)

    private fun <T> ok(value: T): CoreValueResult<T> = CoreValueResult.Success(value)
    private fun environments(): List<PullRequestEnvironment> = Fx.environmentsFor(hosts.current())

    private fun offline(environmentId: String): CoreValueResult.Failure? {
        val environment = environments().firstOrNull { it.id == environmentId }
        return when {
            environment == null -> CoreValueResult.Failure("This environment is not paired.", isUnavailable = true)
            !environment.connected -> CoreValueResult.Failure("This environment is offline.", isUnavailable = true)
            else -> null
        }
    }

    private inline fun <T> withEntry(ref: PullRequestRef, block: (PullRequestListEntry) -> CoreValueResult<T>): CoreValueResult<T> =
        synchronized(lock) {
            offline(ref.environmentId)?.let { return it }
            // Each demo pull request lives on one machine (Fx.homeOf); other machines do not have it.
            val entry = entries[key(ref)]?.takeIf { ref.environmentId == Fx.homeOf(it) }
                ?: return CoreValueResult.Failure("Pull request #${ref.number} was not found.")
            block(entry)
        }

    private fun activityOf(ref: PullRequestRef, entry: PullRequestListEntry): PullRequestActivity =
        activity.getOrPut(key(ref)) { PreviewPullRequestActivity.initial(entry) }

    private fun reviewersOf(ref: PullRequestRef): List<PullRequestActor> =
        requestedReviewers[key(ref)] ?: listOf(Fx.actors.first { it.login == "leo" })

    override fun mayMovePullRequest(fromEnvironmentId: String, toEnvironmentId: String): Boolean = true

    override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> = ok(environments())

    override suspend fun listPullRequests(environmentId: String, input: PullRequestListInput): CoreValueResult<PullRequestListResult> =
        synchronized(lock) {
            offline(environmentId)?.let { return it }
            val query = input.query?.trim()?.lowercase()
            val filters = input.filters ?: PullRequestListFilters()
            val rows = entries.values.filter { entry ->
                Fx.homeOf(entry) == environmentId &&
                    matchesState(entry, input.state) &&
                    when (input.involvement ?: PullRequestInvolvement.ALL) {
                        PullRequestInvolvement.ALL -> true
                        PullRequestInvolvement.REVIEWING -> entry.viewerReviewRequested
                        PullRequestInvolvement.AUTHORED -> entry.author?.login == Fx.VIEWER
                    } &&
                    (input.projectId == null || entry.projectId == input.projectId) &&
                    (input.projectIds == null || entry.projectId in input.projectIds) &&
                    matchesFilters(entry, filters) &&
                    (query.isNullOrEmpty() || entry.title.lowercase().contains(query) || "#${entry.number}" == query ||
                        entry.number.toString() == query)
            }.sortedByDescending { it.updatedAt }
            ok(
                PullRequestListResult(
                    viewers = mapOf("github.com" to Fx.VIEWER),
                    providers = listOf(
                        PullRequestProviderSummary("github.com", "github", searchesOnHost = true, projectCount = 2, configured = true, detail = null),
                    ),
                    entries = rows,
                    errors = emptyList(),
                    truncated = false,
                    nextCursors = emptyMap(),
                ),
            )
        }

    private fun matchesState(entry: PullRequestListEntry, state: PullRequestListState) = when (state) {
        PullRequestListState.ALL -> true
        PullRequestListState.OPEN -> entry.state == PullRequestState.OPEN
        PullRequestListState.CLOSED -> entry.state == PullRequestState.CLOSED
        PullRequestListState.MERGED -> entry.state == PullRequestState.MERGED
    }

    private fun matchesFilters(entry: PullRequestListEntry, filters: PullRequestListFilters): Boolean {
        val names = entry.labels.map { it.name.lowercase() }.toSet()
        val draft = when (filters.draft) {
            PullRequestDraftFilter.ONLY -> entry.isDraft
            PullRequestDraftFilter.HIDE -> !entry.isDraft
            null -> true
        }
        val review = when (val wanted = filters.review) {
            null -> true
            PullRequestReviewFilter.NONE -> entry.reviewDecision == null
            else -> entry.reviewDecision?.wire == wanted.wire
        }
        val checks = filters.checks.let { it == null || entry.checksState?.wire == it.wire }
        val labels = filters.labels.orEmpty().all { group -> group.any { it.lowercase() in names } } &&
            filters.excludedLabels.orEmpty().none { it.lowercase() in names }
        val author = filters.author.let { it == null || entry.author?.login.equals(it, ignoreCase = true) }
        return draft && review && checks && labels && author
    }

    override suspend fun loadPullRequestListStats(environmentId: String, refs: List<PullRequestRef>): CoreValueResult<List<PullRequestDiffStat>> =
        synchronized(lock) {
            ok(
                refs.mapNotNull { ref ->
                    entries[key(ref)]?.takeIf { Fx.homeOf(it) == environmentId }?.let {
                        PullRequestDiffStat(it.projectId, it.repository, it.number, it.additions, it.deletions)
                    }
                },
            )
        }

    override suspend fun loadPullRequestFilterOptions(
        environmentId: String,
        input: PullRequestFilterOptionsInput,
    ): CoreValueResult<PullRequestFilterOptions> {
        offline(environmentId)?.let { return it }
        val query = input.query?.lowercase().orEmpty()
        return ok(
            PullRequestFilterOptions(
                labels = Fx.labels.filter { it.name.lowercase().contains(query) },
                authors = Fx.actors.filter { it.login.contains(query) || it.name.orEmpty().lowercase().contains(query) },
                truncated = false,
            ),
        )
    }

    override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> = withEntry(ref) { e ->
        val behind = e.mergeability == PullRequestMergeability.CONFLICTING
        ok(
            PullRequestDetail(
                provider = e.provider,
                capabilities = Fx.githubCapabilities,
                viewerPermissions = PullRequestViewerPermissions(
                    actions = PullRequestAction.entries.toList(),
                    comment = true,
                    resolve = true,
                    verdicts = if (e.author?.login == Fx.VIEWER) {
                        listOf(PullRequestReviewVerdict.COMMENT)
                    } else {
                        PullRequestReviewVerdict.entries.toList()
                    },
                    requestReviewers = true,
                ),
                projectId = e.projectId,
                projectTitle = e.projectTitle,
                workspaceRoot = "/Users/jun/Developer/" + e.projectTitle,
                repository = e.repository,
                number = e.number,
                title = e.title,
                body = bodies[key(ref)] ?: Fx.bodyFor(e.number),
                url = e.url,
                author = e.author,
                state = e.state,
                isDraft = e.isDraft,
                mergeability = e.mergeability,
                additions = e.additions,
                deletions = e.deletions,
                changedFiles = 2,
                headBranch = e.headBranch,
                baseBranch = e.baseBranch,
                createdAt = e.createdAt,
                updatedAt = e.updatedAt,
                mergedAt = if (e.state == PullRequestState.MERGED) e.updatedAt else null,
                closedAt = if (e.state != PullRequestState.OPEN) e.updatedAt else null,
                reviewers = reviewersOf(ref),
                labels = e.labels,
                checks = checksFor(e),
                mergeMethodsAllowed = Fx.githubCapabilities.mergeMethods.toSet(),
                headSha = Fx.headSha(e.number),
                viewer = Fx.VIEWER,
                baseComparison = if (behind) PullRequestBaseComparison.BEHIND else PullRequestBaseComparison.UP_TO_DATE,
                behindBy = if (behind) 4 else 0,
                autoMergeEnabled = false,
                maintainerCanModify = true,
            ),
        )
    }

    private fun checksFor(e: PullRequestListEntry): List<PullRequestCheck> = when (e.checksState) {
        PullRequestChecksState.PASSING -> listOf(
            PullRequestCheck("android / unit tests", PullRequestCheckStatus.SUCCESS, "1,204 tests passed", required = true),
            PullRequestCheck("android / assemble", PullRequestCheckStatus.SUCCESS, null, required = true),
        )
        PullRequestChecksState.FAILING -> listOf(
            PullRequestCheck("unit tests", PullRequestCheckStatus.FAILURE, "2 tests failed", required = true),
            PullRequestCheck("lint", PullRequestCheckStatus.SUCCESS, null),
        )
        PullRequestChecksState.PENDING -> listOf(PullRequestCheck("unit tests", PullRequestCheckStatus.PENDING, "Running", required = true))
        null -> emptyList()
    }

    override suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> =
        withEntry(ref) { e -> ok(activityOf(ref, e)) }

    override suspend fun loadPullRequestChecks(ref: PullRequestRef): CoreValueResult<List<PullRequestCheck>> =
        withEntry(ref) { ok(checksFor(it)) }

    override suspend fun loadPullRequestStack(ref: PullRequestRef): CoreValueResult<PullRequestStack?> = withEntry(ref) { ok(null) }

    override suspend fun loadPullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> =
        withEntry(ref) { e -> ok(PreviewPullRequestActivity.guide(e, Fx.headSha(e.number))) }

    override suspend fun generatePullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> =
        withEntry(ref) { e ->
            val sha = Fx.headSha(e.number)
            ok(PullRequestReviewGuideResult(null, PullRequestReviewGuideRun.Running(sha, e.updatedAt), sha))
        }

    override suspend fun loadPullRequestThreadComments(
        ref: PullRequestRef,
        threadId: String,
        cursor: String,
    ): CoreValueResult<PullRequestThreadCommentsResult> = withEntry(ref) { ok(PullRequestThreadCommentsResult(emptyList(), null)) }

    override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> =
        withEntry(input.ref) { e ->
            val revision = PullRequestDiffRevision("base0001", Fx.headSha(e.number))
            ok(PullRequestDiffResult(Fx.patchFor(e.number), truncated = false, nextCursor = null, revision = revision))
        }

    override suspend fun loadPullRequestFilesViewed(ref: PullRequestRef): CoreValueResult<PullRequestFilesViewedResult> = withEntry(ref) {
        val files = viewed[key(ref)].orEmpty().map { (path, state) -> PullRequestFileViewed(path, state) }
        ok(PullRequestFilesViewedResult(files, truncated = false))
    }

    override suspend fun setPullRequestFilesViewed(ref: PullRequestRef, files: List<PullRequestFileViewedChange>): CoreValueResult<Unit> =
        withEntry(ref) {
            viewed[key(ref)] = viewed[key(ref)].orEmpty() + files.associate {
                it.path to if (it.viewed) PullRequestFileViewedState.VIEWED else PullRequestFileViewedState.UNVIEWED
            }
            ok(Unit)
        }

    override suspend fun loadPullRequestChangeBreakdown(ref: PullRequestRef): CoreValueResult<PullRequestChangeBreakdown?> =
        withEntry(ref) { e ->
            val code = e.additions * 3 / 4
            ok(
                PullRequestChangeBreakdown(
                    code = PullRequestLineCount(code, e.deletions),
                    tests = PullRequestLineCount(e.additions - code, 0),
                    mocks = PullRequestLineCount(0, 0),
                    generated = PullRequestLineCount(0, 0),
                    docs = PullRequestLineCount(0, 0),
                ),
            )
        }

    override suspend fun runPullRequestAction(input: PullRequestActionInput): CoreValueResult<Unit> = withEntry(input.ref) { e ->
        entries[key(input.ref)] = when (input.action) {
            PullRequestAction.MERGE -> e.copy(state = PullRequestState.MERGED)
            PullRequestAction.CLOSE -> e.copy(state = PullRequestState.CLOSED)
            PullRequestAction.REOPEN -> e.copy(state = PullRequestState.OPEN)
            PullRequestAction.READY -> e.copy(isDraft = false)
            PullRequestAction.DRAFT -> e.copy(isDraft = true)
            PullRequestAction.UPDATE_BRANCH -> e.copy(mergeability = PullRequestMergeability.MERGEABLE)
            else -> e
        }
        ok(Unit)
    }

    override suspend fun updatePullRequest(input: PullRequestUpdateInput): CoreValueResult<Unit> = withEntry(input.ref) { e ->
        input.title?.let { entries[key(input.ref)] = e.copy(title = it) }
        input.body?.let { bodies[key(input.ref)] = it }
        ok(Unit)
    }

    override suspend fun commentOnPullRequest(ref: PullRequestRef, body: String): CoreValueResult<Unit> = withEntry(ref) { e ->
        activity[key(ref)] = PreviewPullRequestActivity.withComment(activityOf(ref, e), "c-local-${sequence++}", body)
        ok(Unit)
    }

    override suspend fun updatePullRequestComment(
        ref: PullRequestRef,
        commentId: String,
        kind: PullRequestEditableCommentKind,
        body: String,
    ): CoreValueResult<Unit> = withEntry(ref) { e ->
        activity[key(ref)] = PreviewPullRequestActivity.editComment(activityOf(ref, e), commentId, body)
        ok(Unit)
    }

    override suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput): CoreValueResult<Unit> = withEntry(input.ref) { e ->
        activity[key(input.ref)] = PreviewPullRequestActivity.withReview(activityOf(input.ref, e), "r-local-${sequence++}", input)
        val decision = when (input.verdict) {
            PullRequestReviewVerdict.APPROVE -> PullRequestReviewDecision.APPROVED
            PullRequestReviewVerdict.REQUEST_CHANGES -> PullRequestReviewDecision.CHANGES_REQUESTED
            PullRequestReviewVerdict.COMMENT -> e.reviewDecision
        }
        entries[key(input.ref)] = e.copy(reviewDecision = decision)
        ok(Unit)
    }

    override suspend fun replyToPullRequestThread(ref: PullRequestRef, threadId: String, body: String): CoreValueResult<Unit> =
        withEntry(ref) { e ->
            activity[key(ref)] = PreviewPullRequestActivity.withReply(activityOf(ref, e), threadId, "t-local-${sequence++}", body)
            ok(Unit)
        }

    override suspend fun setPullRequestThreadResolution(ref: PullRequestRef, threadId: String, resolved: Boolean): CoreValueResult<Unit> =
        withEntry(ref) { e ->
            val current = activityOf(ref, e)
            activity[key(ref)] = current.copy(
                reviewThreads = current.reviewThreads.map { if (it.id == threadId) it.copy(isResolved = resolved) else it },
            )
            ok(Unit)
        }

    override suspend fun setPullRequestReaction(input: PullRequestReactionInput): CoreValueResult<Unit> = withEntry(input.ref) { e ->
        activity[key(input.ref)] = PreviewPullRequestActivity.withReaction(activityOf(input.ref, e), input)
        ok(Unit)
    }

    override suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?): CoreValueResult<Unit> =
        offline(environmentId) ?: ok(Unit)

    override suspend fun loadPullRequestReviewerCandidates(
        ref: PullRequestRef,
        query: String?,
    ): CoreValueResult<PullRequestReviewerCandidateList> = withEntry(ref) { e ->
        val requested = reviewersOf(ref).map { it.login }.toSet()
        val q = query?.lowercase().orEmpty()
        val users = Fx.actors.filter { !it.isBot && it.login != e.author?.login && it.login.contains(q) }.map {
            PullRequestReviewerCandidate(it.login, PullRequestReviewerKind.USER, it.login, it.name, null, it.login in requested)
        }
        val team = PullRequestReviewerCandidate("team-mobile", PullRequestReviewerKind.TEAM, "goat-si/mobile", "Mobile", null, false)
        ok(PullRequestReviewerCandidateList(users + team, truncated = false))
    }

    override suspend fun requestPullRequestReviewers(
        ref: PullRequestRef,
        reviewers: List<PullRequestReviewerCandidate>,
        requested: Boolean,
    ): CoreValueResult<Unit> = withEntry(ref) {
        val current = reviewersOf(ref)
        val changed = reviewers.map { PullRequestActor(it.login, it.name) }
        requestedReviewers[key(ref)] = if (requested) {
            (current + changed).distinctBy { it.login }
        } else {
            current.filter { actor -> changed.none { it.login == actor.login } }
        }
        ok(Unit)
    }

    override suspend fun loadPullRequestLabelCandidates(ref: PullRequestRef): CoreValueResult<PullRequestLabelCandidateList> =
        withEntry(ref) { e ->
            val candidates = Fx.labels.map { label ->
                PullRequestLabelCandidate(label.name, label.color, label.description, e.labels.any { it.name == label.name })
            }
            ok(PullRequestLabelCandidateList(candidates, truncated = false))
        }

    override suspend fun setPullRequestLabels(ref: PullRequestRef, labels: List<String>, applied: Boolean): CoreValueResult<Unit> =
        withEntry(ref) { e ->
            val changed = Fx.labels.filter { it.name in labels }
            val next = if (applied) (e.labels + changed).distinctBy { it.name } else e.labels.filter { it.name !in labels }
            entries[key(ref)] = e.copy(labels = next)
            ok(Unit)
        }

    override suspend fun loadPullRequestLinkedThreads(ref: PullRequestRef): CoreValueResult<List<PullRequestLinkedThread>> =
        withEntry(ref) { e ->
            ok(
                if (e.number == 6537) {
                    listOf(PullRequestLinkedThread("thread-review-6537", e.projectId, "Review the Android decisions port"))
                } else {
                    emptyList()
                },
            )
        }

    override suspend fun loadThreadPullRequests(environmentId: String, threadId: String): CoreValueResult<List<ThreadPullRequestLink>> =
        synchronized(lock) {
            offline(environmentId)?.let { return it }
            ok(linksOf(environmentId, threadId))
        }

    private fun linksOf(environmentId: String, threadId: String): List<ThreadPullRequestLink> =
        threadLinks.getOrPut(environmentId to threadId) {
            Fx.initialLinks(environmentId, threadId, entries.values)
        }

    override suspend fun linkThreadPullRequest(environmentId: String, threadId: String, input: String): CoreValueResult<Unit> =
        synchronized(lock) {
            offline(environmentId)?.let { return it }
            val number = input.trim().substringAfterLast('/').trimStart('#').toIntOrNull()
            val entry = entries.values.firstOrNull {
                Fx.homeOf(it) == environmentId && (it.number == number || it.url == input.trim())
            } ?: return CoreValueResult.Failure("Use a pull request URL, 123, or #123.")
            val links = linksOf(environmentId, threadId)
            if (links.none { it.url == entry.url }) {
                threadLinks[environmentId to threadId] = links + PreviewPullRequestActivity.link(entry, ThreadPullRequestLinkSource.MANUAL)
            }
            ok(Unit)
        }

    override suspend fun unlinkThreadPullRequest(environmentId: String, threadId: String, url: String): CoreValueResult<Unit> =
        synchronized(lock) {
            offline(environmentId)?.let { return it }
            threadLinks[environmentId to threadId] = linksOf(environmentId, threadId).filter { it.url != url }
            ok(Unit)
        }

    override suspend fun setThreadPullRequestWatch(
        environmentId: String,
        threadId: String,
        url: String,
        watching: Boolean,
    ): CoreValueResult<Unit> = synchronized(lock) {
        offline(environmentId)?.let { return it }
        threadLinks[environmentId to threadId] = linksOf(environmentId, threadId).map {
            if (it.url == url) it.copy(watching = watching) else it
        }
        ok(Unit)
    }

    override suspend fun loadPullRequestDiffFileContents(
        input: PullRequestDiffFileContentsInput,
    ): CoreValueResult<PullRequestDiffFileContentsResult> = synchronized(lock) {
        offline(input.ref.environmentId)?.let { return it }
        val oldText = if (input.changeType == PullRequestChangeType.NEW) {
            null
        } else {
            "// Previous contents of ${input.oldPath}\n"
        }
        val newText = if (input.changeType == PullRequestChangeType.DELETED) {
            null
        } else {
            "// Updated contents of ${input.newPath}\n"
        }
        ok(
            PullRequestDiffFileContentsResult(
                oldContent = oldText,
                newContent = newText,
                truncated = false,
                binary = false,
            ),
        )
    }
}

/**
 * The machines the Preview PR calls answer for. [PreviewGoatCoreClient] attaches its live workspace hosts, so a
 * machine the demo disconnects is offline for pull requests too; on its own it reads the initial demo machines.
 */
class PreviewPullRequestHosts {
    @Volatile
    private var source: () -> List<HostConnectionSummary> = { PreviewFixtures.initialHosts }

    fun attach(hosts: () -> List<HostConnectionSummary>) {
        source = hosts
    }

    fun current(): List<HostConnectionSummary> = source()
}
