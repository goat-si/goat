package si.goat.mobile.features.pullrequests.sheets

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.pullrequests.data.PendingReviewComment
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestRef
import si.goat.mobile.features.pullrequests.data.PullRequestReviewDraftStore
import si.goat.mobile.features.pullrequests.data.PullRequestReviewMode
import si.goat.mobile.features.pullrequests.data.PullRequestReviewPosition
import si.goat.mobile.features.pullrequests.data.PullRequestReviewVerdict
import si.goat.mobile.features.pullrequests.data.PullRequestSubmitReviewInput
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.data.ReviewDraft
import si.goat.mobile.features.pullrequests.data.ReviewDraftPersistence

@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestReviewStateHolderTest {

    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val target6550 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6550)

    @Test
    fun reviewModeFiltersVerdictsPassesExpectedHeadShaAndClearsSubmittedDraft() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val submittedInputs = mutableListOf<PullRequestSubmitReviewInput>()
        val delegate = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by delegate {
            override suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput): CoreValueResult<Unit> {
                submittedInputs += input
                return delegate.submitPullRequestReview(input)
            }
        }
        val drafts = PullRequestReviewDraftStore()
        val detail = (client.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success).value
        drafts.update(target6537) {
            ReviewDraft(
                summary = "Looks solid",
                comments = listOf(
                    PendingReviewComment(
                        id = "c1",
                        path = "ReviewWordDiff.kt",
                        position = PullRequestReviewPosition.Added(12),
                        body = "Nice guard",
                        headSha = detail.headSha!!,
                        code = "+val tokens = tokenize(new)",
                    ),
                ),
            )
        }
        var dismissed = false
        val holder = PullRequestReviewStateHolder(
            coreClient = client,
            drafts = drafts,
            target = target6537,
            mode = PullRequestReviewMode.REVIEW,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = { dismissed = true },
        )
        runCurrent()

        val loaded = holder.uiState.value
        assertEquals(
            listOf(
                PullRequestReviewVerdict.COMMENT,
                PullRequestReviewVerdict.APPROVE,
                PullRequestReviewVerdict.REQUEST_CHANGES,
            ),
            loaded.offeredVerdicts,
        )
        assertTrue(loaded.canSubmit)
        assertFalse(loaded.stale)

        holder.selectVerdict(PullRequestReviewVerdict.APPROVE)
        holder.submit()
        runCurrent()

        assertTrue(dismissed)
        assertEquals(1, submittedInputs.size)
        assertEquals(PullRequestReviewVerdict.APPROVE, submittedInputs.single().verdict)
        assertEquals(detail.headSha, submittedInputs.single().expectedHeadSha)
        assertEquals(1, submittedInputs.single().comments.size)
        assertEquals("", drafts.draft(target6537).summary)
        assertTrue(drafts.draft(target6537).comments.isEmpty())
    }

    @Test
    fun ownPrOnlyOffersCommentVerdictAndRequiresFeedback() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = previewClientWithOfflineMachine()
        val drafts = PullRequestReviewDraftStore()
        val holder = PullRequestReviewStateHolder(
            coreClient = client,
            drafts = drafts,
            target = target6550,
            mode = PullRequestReviewMode.REVIEW,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = {},
        )
        runCurrent()

        assertEquals(listOf(PullRequestReviewVerdict.COMMENT), holder.uiState.value.offeredVerdicts)
        assertFalse(holder.uiState.value.canSubmit)

        holder.updateBody("Adding context")
        runCurrent()
        assertTrue(holder.uiState.value.canSubmit)
    }

    @Test
    fun forgejoRequestChangesRequiresSummaryEvenWithInlineComments() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val delegate = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by delegate {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                val base = (delegate.loadPullRequestDetail(ref) as CoreValueResult.Success).value
                return CoreValueResult.Success(base.copy(provider = "forgejo"))
            }
        }
        val drafts = PullRequestReviewDraftStore()
        val detail = (client.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success).value
        drafts.update(target6537) {
            ReviewDraft(
                comments = listOf(
                    PendingReviewComment("c1", "a.kt", PullRequestReviewPosition.Added(1), "nit", detail.headSha!!, "+a"),
                ),
            )
        }
        val holder = PullRequestReviewStateHolder(
            coreClient = client,
            drafts = drafts,
            target = target6537,
            mode = PullRequestReviewMode.REVIEW,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = {},
        )
        runCurrent()

        holder.selectVerdict(PullRequestReviewVerdict.REQUEST_CHANGES)
        assertTrue(holder.uiState.value.summaryRequired)
        assertFalse(holder.uiState.value.canSubmit)

        holder.updateBody("Please address the nit.")
        runCurrent()
        assertTrue(holder.uiState.value.canSubmit)
    }

    @Test
    fun staleInlineCommentBlocksReviewSubmission() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = previewClientWithOfflineMachine()
        val drafts = PullRequestReviewDraftStore()
        drafts.update(target6537) {
            ReviewDraft(
                summary = "Ready",
                comments = listOf(
                    PendingReviewComment("c1", "a.kt", PullRequestReviewPosition.Added(1), "old", "outdated-sha", "+a"),
                ),
            )
        }
        val holder = PullRequestReviewStateHolder(
            coreClient = client,
            drafts = drafts,
            target = target6537,
            mode = PullRequestReviewMode.REVIEW,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = {},
        )
        runCurrent()

        assertTrue(holder.uiState.value.stale)
        assertFalse(holder.uiState.value.canSubmit)
    }

    @Test
    fun commentModePostsCommentClearsOnlyCommentDraftAndDebouncesFlush() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val client = previewClientWithOfflineMachine()
        var saves = 0
        val persistence = object : ReviewDraftPersistence {
            override fun load(): Map<String, ReviewDraft> = emptyMap()
            override fun save(drafts: Map<String, ReviewDraft>): Boolean {
                saves += 1
                return true
            }
        }
        val drafts = PullRequestReviewDraftStore(persistence)
        var dismissed = false
        val holder = PullRequestReviewStateHolder(
            coreClient = client,
            drafts = drafts,
            target = target6537,
            mode = PullRequestReviewMode.COMMENT,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = { dismissed = true },
        )
        runCurrent()

        holder.updateBody("Great work!")
        advanceTimeBy(199)
        runCurrent()
        assertEquals(0, saves)
        advanceTimeBy(1)
        runCurrent()
        assertEquals(1, saves)

        holder.submit()
        runCurrent()
        assertTrue(dismissed)
        assertEquals("", drafts.draft(target6537).comment)
        assertNull(holder.uiState.value.submitError)
    }

    @Test
    fun failedSubmitKeepsDraftAndSurfacesError() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val delegate = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by delegate {
            override suspend fun commentOnPullRequest(ref: PullRequestRef, body: String): CoreValueResult<Unit> =
                CoreValueResult.Failure("Rate limit exceeded")
        }
        val drafts = PullRequestReviewDraftStore()
        var dismissed = false
        val holder = PullRequestReviewStateHolder(
            coreClient = client,
            drafts = drafts,
            target = target6537,
            mode = PullRequestReviewMode.COMMENT,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = { dismissed = true },
        )
        runCurrent()

        holder.updateBody("Keep me")
        holder.submit()
        runCurrent()

        assertFalse(dismissed)
        assertEquals("Keep me", drafts.draft(target6537).comment)
        assertNotNull(holder.uiState.value.submitError)
        assertEquals("Rate limit exceeded", holder.uiState.value.submitError)
    }

    @Test
    fun subtitleAndLabelsMatchModeAndVerdictAndInlineCapabilityBlocksPendingComments() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val delegate = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by delegate {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                val base = (delegate.loadPullRequestDetail(ref) as CoreValueResult.Success).value
                return CoreValueResult.Success(
                    base.copy(
                        capabilities = base.capabilities.copy(
                            review = base.capabilities.review.copy(inlineComment = false),
                        ),
                    ),
                )
            }
        }
        val detail = (client.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success).value
        val drafts = PullRequestReviewDraftStore()
        drafts.update(target6537) {
            ReviewDraft(
                summary = "Notes",
                comments = listOf(
                    PendingReviewComment("c1", "a.kt", PullRequestReviewPosition.Added(1), "hi", detail.headSha!!, "+a"),
                ),
            )
        }
        val holder = PullRequestReviewStateHolder(
            coreClient = client,
            drafts = drafts,
            target = target6537,
            mode = PullRequestReviewMode.REVIEW,
            scope = backgroundScope,
            dispatcher = dispatcher,
            onDismiss = {},
        )
        runCurrent()

        assertEquals("#6537 · reviewing ${detail.headSha!!.take(7)}", holder.uiState.value.subtitle)
        assertEquals("Submit review", holder.uiState.value.submitLabel)
        assertFalse(holder.uiState.value.canSubmitComments)
        assertFalse(holder.uiState.value.canSubmit)

        holder.selectVerdict(PullRequestReviewVerdict.APPROVE)
        assertEquals("Approve", holder.uiState.value.submitLabel)
        holder.selectVerdict(PullRequestReviewVerdict.REQUEST_CHANGES)
        assertEquals("Request changes", holder.uiState.value.submitLabel)

        holder.removePendingComment("c1")
        runCurrent()
        assertTrue(holder.uiState.value.canSubmitComments)
        assertTrue(holder.uiState.value.canSubmit)
    }
}
