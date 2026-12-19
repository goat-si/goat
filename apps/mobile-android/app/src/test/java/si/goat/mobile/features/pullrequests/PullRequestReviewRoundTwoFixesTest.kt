package si.goat.mobile.features.pullrequests

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.features.pullrequests.activity.PullRequestActivityStateHolder
import si.goat.mobile.features.pullrequests.data.PullRequestActivity
import si.goat.mobile.features.pullrequests.data.PullRequestLinkedThread
import si.goat.mobile.features.pullrequests.data.PullRequestRef
import si.goat.mobile.features.pullrequests.data.PullRequestReviewDraftStore
import si.goat.mobile.features.pullrequests.data.PullRequestReviewMode
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.data.ReviewDraft
import si.goat.mobile.features.pullrequests.data.ReviewDraftPersistence
import si.goat.mobile.features.pullrequests.detail.PullRequestAgentLogic
import si.goat.mobile.features.pullrequests.detail.PullRequestAgentTask
import si.goat.mobile.features.pullrequests.detail.PullRequestDetailViewModel
import si.goat.mobile.features.pullrequests.sheets.PullRequestReviewStateHolder
import si.goat.mobile.ui.features.thread.ThreadDraftStore

/** Regressions for review round 2: draft saves outlive the sheet, ordered activity reads, agent destinations. */
@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestReviewRoundTwoFixesTest {
    private val target6537 = PullRequestTarget("host-mac-lan", "proj-goat", "goat-si/goat", 6537)
    private val scopes = mutableListOf<CoroutineScope>()

    private fun TestScope.ownScope(): CoroutineScope =
        CoroutineScope(SupervisorJob() + StandardTestDispatcher(testScheduler)).also { scopes += it }

    @After
    fun cancelScopes() {
        scopes.forEach { it.cancel() }
    }

    @Test
    fun closingTheReviewSheetBeforeTheDebounceStillSavesTheDraft() = runTest {
        val saves = mutableListOf<Map<String, ReviewDraft>>()
        val drafts = PullRequestReviewDraftStore(
            object : ReviewDraftPersistence {
                override fun load(): Map<String, ReviewDraft> = emptyMap()
                override fun save(drafts: Map<String, ReviewDraft>): Boolean = saves.add(drafts)
            },
        )
        val dispatcher = StandardTestDispatcher(testScheduler)
        val sheetScope = ownScope()
        val holder = PullRequestReviewStateHolder(
            coreClient = previewClientWithOfflineMachine(),
            drafts = drafts,
            target = target6537,
            mode = PullRequestReviewMode.REVIEW,
            scope = sheetScope,
            dispatcher = dispatcher,
            onDismiss = {},
            persistScope = ownScope(),
        )
        advanceUntilIdle()

        holder.updateBody("Ship it once the tests pass")
        sheetScope.cancel() // the sheet's stack entry is popped inside the 200 ms debounce
        advanceTimeBy(1_000)
        runCurrent()

        assertEquals("Ship it once the tests pass", saves.last()[PullRequestReviewDraftStore.key(target6537)]?.summary)
    }

    /** Holds the first activity read until [release] completes. */
    private class FirstActivityReadHeld(private val inner: PreviewGoatCoreClient) : GoatCoreClient by inner {
        val release = CompletableDeferred<Unit>()
        private var reads = 0

        override suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> {
            reads += 1
            val answer = inner.loadPullRequestActivity(ref)
            if (reads == 1) release.await()
            return answer
        }
    }

    @Test
    fun theActivityTabKeepsTheNewestRead() = runTest {
        val inner = previewClientWithOfflineMachine()
        val client = FirstActivityReadHeld(inner)
        val detail = (inner.loadPullRequestDetail(target6537.ref) as CoreValueResult.Success).value
        val holder = PullRequestActivityStateHolder(
            target = target6537,
            detail = detail,
            environment = null,
            coreClient = client,
            scope = ownScope(),
            dispatcher = StandardTestDispatcher(testScheduler),
        )
        holder.load()
        runCurrent()
        inner.commentOnPullRequest(target6537.ref, "Posted after the first read started")
        holder.load()
        advanceUntilIdle()
        client.release.complete(Unit)
        advanceUntilIdle()

        val bodies = holder.uiState.value.activity?.comments.orEmpty().map { it.body }
        assertTrue(bodies.contains("Posted after the first read started"))
    }

    @Test
    fun agentTasksNeedAThreadThatAcceptsThem() {
        val archived = PullRequestLinkedThread("t-archived", "proj-goat", "Old work", archivedAt = "2026-12-01T00:00:00Z")
        val settled = PullRequestLinkedThread("t-settled", "proj-goat", "Done work", settled = true)
        assertFalse(PullRequestAgentLogic.hasDestination(listOf(archived), PullRequestAgentTask.CONFLICTS, canAskInNewThread = false))
        assertTrue(PullRequestAgentLogic.hasDestination(listOf(archived), PullRequestAgentTask.ASK, canAskInNewThread = false))
        assertTrue(PullRequestAgentLogic.hasDestination(listOf(settled), PullRequestAgentTask.CONFLICTS, canAskInNewThread = false))
        assertTrue(PullRequestAgentLogic.hasDestination(emptyList(), PullRequestAgentTask.EXPLAIN, canAskInNewThread = true))
        assertTrue(PullRequestAgentLogic.needsThreadChooser(listOf(settled)))
    }

    @Test
    fun aRetainedDetailWritesPromptsIntoTheDraftStoreOfTheRecreatedShell() = runTest {
        val before = ThreadDraftStore()
        val after = ThreadDraftStore()
        val vm = PullRequestDetailViewModel(target6537, previewClientWithOfflineMachine(), before, ownScope(), StandardTestDispatcher(testScheduler))
        advanceUntilIdle()

        vm.attachDraftStore(after)
        vm.runAgentTask(PullRequestAgentTask.EXPLAIN)

        assertTrue(after.get("thread-review-6537").draftText.contains("Explain this pull request"))
        assertEquals("", before.get("thread-review-6537").draftText)
    }
}
