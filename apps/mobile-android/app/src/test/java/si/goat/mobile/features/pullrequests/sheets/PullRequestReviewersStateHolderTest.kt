package si.goat.mobile.features.pullrequests.sheets

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidate
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidateList
import si.goat.mobile.features.prs.data.PullRequestReviewerKind
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.sheets.PullRequestReviewersStateHolder
import si.goat.mobile.features.prs.sheets.ReviewerTruncation
import si.goat.mobile.features.prs.sheets.reviewerCandidateView

@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestReviewersStateHolderTest {

    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)

    @Test
    fun reviewerCandidateViewHandlesAllTruncationModes() {
        val loaded = PullRequestReviewerCandidateList(
            candidates = listOf(
                PullRequestReviewerCandidate("1", PullRequestReviewerKind.USER, "leo", "Leo", null, true),
            ),
            truncated = true,
        )
        val unsearchable = reviewerCandidateView(
            loaded = loaded,
            searchable = false,
            query = "",
            debouncedQuery = "",
            searchData = null,
            searchPending = false,
            searchError = null,
        )
        assertEquals(ReviewerTruncation.UNSEARCHABLE, unsearchable.truncation)

        val searchableIdle = reviewerCandidateView(
            loaded = loaded,
            searchable = true,
            query = "",
            debouncedQuery = "",
            searchData = null,
            searchPending = false,
            searchError = null,
        )
        assertEquals(ReviewerTruncation.SEARCHABLE, searchableIdle.truncation)

        val searchFailed = reviewerCandidateView(
            loaded = loaded,
            searchable = true,
            query = "sam",
            debouncedQuery = "sam",
            searchData = null,
            searchPending = false,
            searchError = "timeout",
        )
        assertEquals(ReviewerTruncation.SEARCH_FAILED, searchFailed.truncation)
        assertEquals("timeout", searchFailed.searchError)

        val searchTruncated = reviewerCandidateView(
            loaded = loaded,
            searchable = true,
            query = "sam",
            debouncedQuery = "sam",
            searchData = PullRequestReviewerCandidateList(
                candidates = listOf(
                    PullRequestReviewerCandidate("2", PullRequestReviewerKind.USER, "sam", "Sam", null, false),
                ),
                truncated = true,
            ),
            searchPending = false,
            searchError = null,
        )
        assertEquals(ReviewerTruncation.SEARCH_TRUNCATED, searchTruncated.truncation)
        assertEquals(listOf("sam"), searchTruncated.candidates.map { it.login })
    }

    @Test
    fun sortsRequestedFirstAndTogglesUserAndTeamReviewers() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val delegate = previewClientWithOfflineMachine()
        var teamRequested = false
        val client = object : GoatCoreClient by delegate {
            override suspend fun loadPullRequestReviewerCandidates(
                ref: PullRequestRef,
                query: String?,
            ): CoreValueResult<PullRequestReviewerCandidateList> {
                val base = (delegate.loadPullRequestReviewerCandidates(ref, query) as CoreValueResult.Success).value
                return CoreValueResult.Success(
                    base.copy(
                        candidates = base.candidates.map {
                            if (it.kind == PullRequestReviewerKind.TEAM) it.copy(isRequested = teamRequested) else it
                        },
                    ),
                )
            }

            override suspend fun requestPullRequestReviewers(
                ref: PullRequestRef,
                reviewers: List<PullRequestReviewerCandidate>,
                requested: Boolean,
            ): CoreValueResult<Unit> {
                if (reviewers.any { it.kind == PullRequestReviewerKind.TEAM }) {
                    teamRequested = requested
                }
                return delegate.requestPullRequestReviewers(ref, reviewers, requested)
            }
        }
        val holder = PullRequestReviewersStateHolder(
            coreClient = client,
            target = target6537,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        runCurrent()

        val initial = holder.uiState.value
        assertTrue(initial.listCandidates)
        assertTrue(initial.allowed)
        assertEquals("leo", initial.candidates.first().login)
        assertTrue(initial.candidates.first().isRequested)
        assertTrue(initial.candidates.any { it.kind == PullRequestReviewerKind.TEAM })

        val team = initial.candidates.first { it.kind == PullRequestReviewerKind.TEAM }
        holder.toggleReviewer(team)
        runCurrent()
        assertTrue(holder.uiState.value.candidates.first { it.id == team.id }.isRequested)

        val leo = holder.uiState.value.candidates.first { it.login == "leo" }
        holder.toggleReviewer(leo)
        runCurrent()
        assertFalse(holder.uiState.value.candidates.first { it.login == "leo" }.isRequested)
    }

    @Test
    fun debouncedHostSearchRunsWhenCandidatesAreTruncated() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val queries = mutableListOf<String?>()
        val delegate = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by delegate {
            override suspend fun loadPullRequestReviewerCandidates(
                ref: PullRequestRef,
                query: String?,
            ): CoreValueResult<PullRequestReviewerCandidateList> {
                queries += query
                return if (query == null) {
                    CoreValueResult.Success(
                        PullRequestReviewerCandidateList(
                            candidates = listOf(
                                PullRequestReviewerCandidate("1", PullRequestReviewerKind.USER, "leo", "Leo", null, true),
                            ),
                            truncated = true,
                        ),
                    )
                } else {
                    CoreValueResult.Success(
                        PullRequestReviewerCandidateList(
                            candidates = listOf(
                                PullRequestReviewerCandidate("9", PullRequestReviewerKind.USER, "sara", "Sara", null, false),
                            ),
                            truncated = false,
                        ),
                    )
                }
            }
        }
        val holder = PullRequestReviewersStateHolder(
            coreClient = client,
            target = target6537,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        runCurrent()
        assertEquals(ReviewerTruncation.SEARCHABLE, holder.uiState.value.truncation)

        holder.updateQuery("sara")
        runCurrent()
        assertTrue(holder.uiState.value.searchPending)

        advanceTimeBy(250)
        runCurrent()
        assertFalse(holder.uiState.value.searchPending)
        assertNull(holder.uiState.value.truncation)
        assertEquals(listOf("sara"), holder.uiState.value.candidates.map { it.login })
        assertEquals(listOf(null, "sara"), queries)
    }

    @Test
    fun manualFallbackRequestsByIdWhenProviderCannotListCandidates() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val requested = mutableListOf<Pair<String, Boolean>>()
        val delegate = previewClientWithOfflineMachine()
        val client = object : GoatCoreClient by delegate {
            override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> {
                val base = (delegate.loadPullRequestDetail(ref) as CoreValueResult.Success).value
                return CoreValueResult.Success(
                    base.copy(
                        capabilities = base.capabilities.copy(
                            reviewers = base.capabilities.reviewers.copy(listCandidates = false),
                        ),
                    ),
                )
            }

            override suspend fun requestPullRequestReviewers(
                ref: PullRequestRef,
                reviewers: List<PullRequestReviewerCandidate>,
                requestedFlag: Boolean,
            ): CoreValueResult<Unit> {
                requested += reviewers.single().id to requestedFlag
                return CoreValueResult.Success(Unit)
            }
        }
        val holder = PullRequestReviewersStateHolder(
            coreClient = client,
            target = target6537,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        runCurrent()
        assertFalse(holder.uiState.value.listCandidates)

        holder.updateQuery("  alice  ")
        holder.submitManualId(requested = true)
        runCurrent()
        assertEquals(listOf("alice" to true), requested)
        assertEquals("", holder.uiState.value.query)
    }

    @Test
    fun offlineEnvironmentSurfacesDetailErrorInsteadOfEmptyCandidates() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val offlineTarget = PullRequestTarget("host-cc03-ts", "proj-goat", "goat-si/goat", 6537)
        val holder = PullRequestReviewersStateHolder(
            coreClient = previewClientWithOfflineMachine(),
            target = offlineTarget,
            scope = backgroundScope,
            dispatcher = dispatcher,
        )
        runCurrent()

        assertFalse(holder.uiState.value.listCandidates)
        assertNull(holder.uiState.value.detail)
        assertEquals("This environment is offline.", holder.uiState.value.detailError)
    }
}
