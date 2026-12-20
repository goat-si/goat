package si.goat.mobile.features.pullrequests.data

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PendingReviewComment
import si.goat.mobile.features.prs.data.PreviewPullRequestFixtures
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.data.PullRequestCheck
import si.goat.mobile.features.prs.data.PullRequestCheckStatus
import si.goat.mobile.features.prs.data.PullRequestComment
import si.goat.mobile.features.prs.data.PullRequestCommentKind
import si.goat.mobile.features.prs.data.PullRequestCommit
import si.goat.mobile.features.prs.data.PullRequestCoreCalls
import si.goat.mobile.features.prs.data.PullRequestDiffSide
import si.goat.mobile.features.prs.data.PullRequestDraftFilter
import si.goat.mobile.features.prs.data.PullRequestEditComment
import si.goat.mobile.features.prs.data.PullRequestEditField
import si.goat.mobile.features.prs.data.PullRequestEditableCommentKind
import si.goat.mobile.features.prs.data.PullRequestFilterOptionKind
import si.goat.mobile.features.prs.data.PullRequestInvolvement
import si.goat.mobile.features.prs.data.PullRequestListFilters
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestListResult
import si.goat.mobile.features.prs.data.PullRequestListState
import si.goat.mobile.features.prs.data.PullRequestMergeability
import si.goat.mobile.features.prs.data.PullRequestPermissions
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.data.PullRequestReviewMode
import si.goat.mobile.features.prs.data.PullRequestReviewPosition
import si.goat.mobile.features.prs.data.PullRequestReviewVerdict
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.PullRequestStatus
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestTime
import si.goat.mobile.features.prs.data.ReviewDraft
import si.goat.mobile.features.prs.data.ReviewDraftPersistence

/** The shared pull request layer: route params, time, status wording, permissions, drafts and Preview calls. */
class PullRequestSharedLayerTest {
    private val target = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)

    @Test
    fun childRouteParamsRoundTrip() {
        val position = PullRequestReviewPosition.Context(oldLine = 10, newLine = 12, side = PullRequestDiffSide.LEFT)
        val inline = PullRequestRoutes.inlineComment(target, "a/b.kt", position, "sha1", "val x = 1", oldPath = "a/old.kt")
        assertEquals(target, PullRequestTarget.from(inline.params))
        assertEquals(position, PullRequestRoutes.position(inline.params))
        assertEquals("a/old.kt", PullRequestRoutes.oldPath(inline.params))
        assertEquals("val x = 1", PullRequestRoutes.code(inline.params))

        val added = PullRequestRoutes.inlineComment(target, "a.kt", PullRequestReviewPosition.Added(3), "s", "c")
        assertEquals(PullRequestReviewPosition.Added(3), PullRequestRoutes.position(added.params))

        val search = PullRequestRoutes.filterSearch(
            PullRequestFilterOptionKind.LABELS,
            environmentId = null,
            environmentIds = listOf("host-mac-lan", "host-cc03-ts"),
            suggestions = listOf("android", "needs review"),
            labelColors = mapOf("android" to "3DDC84"),
        )
        assertEquals(PullRequestFilterOptionKind.LABELS, PullRequestRoutes.filterKind(search.params))
        assertNull(PullRequestRoutes.filterEnvironmentId(search.params))
        assertEquals(listOf("host-mac-lan", "host-cc03-ts"), PullRequestRoutes.filterEnvironmentIds(search.params))
        assertEquals(listOf("android", "needs review"), PullRequestRoutes.filterSuggestions(search.params))
        assertEquals(mapOf("android" to "3DDC84"), PullRequestRoutes.filterLabelColors(search.params))

        val edit = PullRequestRoutes.edit(
            target,
            PullRequestEditField.COMMENT,
            PullRequestEditComment("c1", PullRequestEditableCommentKind.REVIEW_COMMENT, "body", "leo"),
        )
        assertEquals(PullRequestEditField.COMMENT, PullRequestRoutes.editField(edit.params))
        assertEquals("c1", PullRequestRoutes.editComment(edit.params)?.id)
        assertEquals(PullRequestReviewMode.COMMENT, PullRequestRoutes.reviewMode(PullRequestRoutes.review(target, PullRequestReviewMode.COMMENT).params))
        assertEquals(12, PullRequestRoutes.line(PullRequestRoutes.file(target, "a.kt", line = 12).params))
    }

    @Test
    fun isoTimestampsParseAndRelativeTimeMatchesRn() {
        assertEquals(1797640800000L, PullRequestTime.epochMillisOrNull("2026-12-19T00:40:00Z"))
        assertEquals(1797631800123L, PullRequestTime.epochMillisOrNull("2026-12-19T00:10:00.123+02:00"))
        assertNull(PullRequestTime.epochMillisOrNull("yesterday"))
        val now = 1797640800000L
        assertEquals("<1m", PullRequestTime.relative("2026-12-19T00:39:30Z", now))
        assertEquals("5m", PullRequestTime.relative("2026-12-19T00:35:00Z", now))
        assertEquals("3h", PullRequestTime.relative("2026-12-18T21:40:00Z", now))
        assertEquals("2d", PullRequestTime.relative("2026-12-17T00:40:00Z", now))
        assertEquals("<1m", PullRequestTime.relative("not a date", now))
    }

    @Test
    fun statusWordingFollowsRn() {
        assertEquals("Draft", PullRequestStatus.state(PullRequestState.OPEN, isDraft = true).label)
        assertEquals("Merged", PullRequestStatus.state(PullRequestState.MERGED, isDraft = true).label)
        assertEquals("Conflicts with main", PullRequestStatus.conflict(PullRequestState.OPEN, false, PullRequestMergeability.CONFLICTING, "main"))
        assertNull(PullRequestStatus.conflict(PullRequestState.OPEN, true, PullRequestMergeability.CONFLICTING, "main"))

        fun check(status: PullRequestCheckStatus) = PullRequestCheck("c", status)
        assertEquals("1 check failing", PullRequestStatus.checksSummary(listOf(check(PullRequestCheckStatus.FAILURE), check(PullRequestCheckStatus.SUCCESS))).label)
        assertEquals("Checks running", PullRequestStatus.checksSummary(listOf(check(PullRequestCheckStatus.PENDING))).title)
        assertEquals("All checks passed", PullRequestStatus.checksSummary(listOf(check(PullRequestCheckStatus.SUCCESS))).title)
        assertEquals("No checks reported", PullRequestStatus.checksSummary(emptyList()).label)
    }

    @Test
    fun approvalBeforeTheNewestCommitIsOutdated() {
        val leo = PullRequestActor("leo")
        fun review(state: String, at: String) =
            PullRequestComment("r-" + state + at, PullRequestCommentKind.REVIEW, leo, "", at, null, null, state)
        val commit = PullRequestCommit("abc", "fix", "2026-12-18T12:00:00Z")
        val activity = PullRequestActivity(
            comments = listOf(review("APPROVED", "2026-12-18T10:00:00Z")),
            commentCount = 1,
            commentsTruncated = false,
            reviewThreads = emptyList(),
            commits = listOf(commit),
        )
        val outdated = PullRequestStatus.reviewSummary(listOf(leo), activity)
        assertEquals("Awaiting review", outdated.title)
        assertTrue(outdated.reviews.single().outdated)

        val fresh = PullRequestStatus.reviewSummary(listOf(leo), activity.copy(comments = listOf(review("approved", "2026-12-18T13:00:00Z"))))
        assertEquals("Approved by leo", fresh.title)
        val requested = PullRequestStatus.reviewSummary(emptyList(), activity.copy(comments = listOf(review("changes-requested", "2026-12-18T13:00:00Z"))))
        assertEquals("Changes requested", requested.title)
        assertEquals("1 reviewer", requested.count)
    }

    @Test
    fun permissionsNeedAConnectedEnvironmentWithWriteScope() = runTest {
        val client = previewClientWithOfflineMachine()
        val detail = (client.loadPullRequestDetail(target.ref) as CoreValueResult.Success).value
        val office = PreviewPullRequestFixtures.environmentsFor(si.goat.mobile.preview.PreviewFixtures.initialHosts).first { it.id == "host-mac-lan" }

        val granted = PullRequestPermissions.of(office, detail)
        assertTrue(granted.canComment && granted.canInlineComment && granted.canReply)
        assertEquals(PullRequestReviewVerdict.entries.toList(), granted.verdicts)
        assertFalse("a review summary is never editable", granted.canEditComment(PullRequestActor("jun"), true, PullRequestCommentKind.REVIEW))
        assertTrue(granted.canEditComment(PullRequestActor("jun"), null, PullRequestCommentKind.ISSUE_COMMENT))
        assertFalse(granted.canEditComment(PullRequestActor("leo"), null, PullRequestCommentKind.ISSUE_COMMENT))

        val offline = PullRequestPermissions.of(office.copy(connected = false), detail)
        assertFalse(offline.canComment || offline.canWrite || offline.canInlineComment)
        assertTrue(offline.verdicts.isEmpty())

        val readOnly = PullRequestPermissions.of(office.copy(canWriteSourceControl = false), detail)
        assertFalse(readOnly.canComment || readOnly.canReact)
    }

    @Test
    fun reviewDraftsWaitForLoadAndKeepEditsMadeWhileSubmitting() {
        var saved: Map<String, ReviewDraft> = emptyMap()
        val persistence = object : ReviewDraftPersistence {
            override fun load(): Map<String, ReviewDraft> = mapOf(PullRequestReviewDraftStore.key(target) to ReviewDraft(summary = "kept"))
            override fun save(drafts: Map<String, ReviewDraft>): Boolean {
                saved = drafts
                return true
            }
        }
        val store = PullRequestReviewDraftStore(persistence)
        store.update(target) { it.copy(summary = "lost") }
        assertEquals("", store.draft(target).summary)
        store.load()
        assertEquals("kept", store.draft(target).summary)

        val comment = PendingReviewComment("d1", "a.kt", PullRequestReviewPosition.Added(1), "nit", "sha", "x")
        store.update(target) { it.copy(summary = "LGTM", comments = listOf(comment)) }
        val submitted = store.draft(target)
        store.update(target) { it.copy(comments = it.comments + comment.copy(id = "d2")) }
        store.update(target) { PullRequestReviewDraftStore.clearSubmitted(it, submitted) }
        assertEquals("", store.draft(target).summary)
        assertEquals(listOf("d2"), store.draft(target).comments.map { it.id })
        assertTrue(store.flush())
        assertEquals(1, saved.size)

        assertEquals("d1", PullRequestReviewDraftStore.replacingDraftId(submitted, headSha = "new", id = "d1"))
        assertNull(PullRequestReviewDraftStore.replacingDraftId(submitted, headSha = "sha", id = "d1"))
    }

    @Test
    fun defaultCallsFailAsNotAttached() = runTest {
        val unattached = object : PullRequestCoreCalls {}
        val result = unattached.listPullRequests("env", PullRequestListInput(PullRequestListState.OPEN))
        assertTrue(result is CoreValueResult.Failure && result.isUnavailable)
    }

    @Test
    fun previewCallsFilterAndApplyWrites() = runTest {
        val client = previewClientWithOfflineMachine()
        fun numbers(result: CoreValueResult<PullRequestListResult>) =
            (result as CoreValueResult.Success).value.entries.map { it.number }

        assertEquals(listOf(6537), numbers(client.listPullRequests("host-mac-lan", PullRequestListInput(PullRequestListState.OPEN, PullRequestInvolvement.REVIEWING))))
        assertEquals(listOf(6541), numbers(client.listPullRequests("host-mac-lan", PullRequestListInput(PullRequestListState.OPEN, filters = PullRequestListFilters(draft = PullRequestDraftFilter.ONLY)))))
        assertEquals(listOf(6541, 812), numbers(client.listPullRequests("host-mac-lan", PullRequestListInput(PullRequestListState.ALL, filters = PullRequestListFilters(labels = listOf(listOf("pen")))))))
        val offline = client.listPullRequests("host-cc03-ts", PullRequestListInput(PullRequestListState.OPEN))
        assertTrue(offline is CoreValueResult.Failure && offline.isUnavailable)

        client.runPullRequestAction(PullRequestActionInput(target.ref, PullRequestAction.MERGE))
        assertEquals(PullRequestState.MERGED, (client.loadPullRequestDetail(target.ref) as CoreValueResult.Success).value.state)

        client.commentOnPullRequest(target.ref, "Thanks!")
        val activity = (client.loadPullRequestActivity(target.ref) as CoreValueResult.Success).value
        assertEquals("Thanks!", activity.comments.last().body)
    }

    @Test
    fun terminologyFollowsTheForge() {
        assertEquals("MR", ChangeRequestTerminology.forProvider("gitlab").shortLabel)
        assertEquals("pull requests", ChangeRequestTerminology.forProvider("github").plural)
        assertEquals("change request", ChangeRequestTerminology.forProvider("something-new").singular)
    }
}
