package si.goat.mobile.features.pullrequests

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.PrActionKind
import si.goat.mobile.core.PrMergeMethod
import si.goat.mobile.core.PrReviewEvent
import si.goat.mobile.core.PrState
import si.goat.mobile.core.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
class PullRequestsViewModelTest {

    @Test
    fun filtersPrStatesDetailChecksWatchToggleAndMergeConfirmationGuards() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            val vm = PullRequestsViewModel(coreClient = client, scope = backgroundScope)

            vm.load()
            assertEquals(5, vm.uiState.value.snapshot?.items?.size)

            vm.selectStateFilter(PrStateFilterOption.OPEN)
            assertEquals(2, vm.uiState.value.snapshot?.items?.size)
            vm.selectStateFilter(PrStateFilterOption.DRAFT)
            assertEquals(listOf("pr-6437"), vm.uiState.value.snapshot?.items?.map { it.prId })
            vm.selectStateFilter(PrStateFilterOption.MERGED)
            assertEquals(listOf("pr-6435"), vm.uiState.value.snapshot?.items?.map { it.prId })
            vm.selectStateFilter(PrStateFilterOption.CLOSED)
            assertEquals(listOf("pr-6421"), vm.uiState.value.snapshot?.items?.map { it.prId })

            vm.resetFilters()
            vm.toggleWatchedOnly()
            assertEquals(2, vm.uiState.value.snapshot?.items?.size)
            vm.updateSearchQuery("6436")
            assertEquals(listOf("pr-6436"), vm.uiState.value.snapshot?.items?.map { it.prId })

            vm.openDetail("pr-6438")
            assertNotNull(vm.mergeGuardFailureReason(vm.uiState.value.activeDetail!!))
            vm.requestMergeConfirmation()
            assertNull(vm.uiState.value.pendingConfirmation)

            vm.updateReviewFeedbackDraft("   ")
            vm.requestChangesConfirmation()
            assertNull(vm.uiState.value.pendingConfirmation)
            vm.updateReviewFeedbackDraft("Please rebase and rerun soak test.")
            vm.requestChangesConfirmation()
            assertNotNull(vm.uiState.value.pendingConfirmation)
            vm.confirmPendingAction()
            assertEquals(PrReviewEvent.REQUEST_CHANGES, vm.uiState.value.activeDetail?.reviewComments?.last()?.event)

            vm.openDetail("pr-6436")
            assertNull(vm.mergeGuardFailureReason(vm.uiState.value.activeDetail!!))
            assertEquals(4, vm.uiState.value.activeDetail?.checks?.size)
            assertEquals(18, vm.uiState.value.activeDetail?.summary?.changedFilesCount)

            vm.toggleWatch("pr-6436", currentlyWatched = true)
            assertEquals(false, vm.uiState.value.activeDetail?.summary?.watched)
            assertEquals("Unwatched PR #6436.", vm.uiState.value.actionMessage)
            vm.toggleWatch("pr-6436", currentlyWatched = false)
            assertEquals(true, vm.uiState.value.activeDetail?.summary?.watched)
            assertEquals("Watching PR #6436.", vm.uiState.value.actionMessage)

            vm.selectMergeMethod(PrMergeMethod.SQUASH)
            vm.requestMergeConfirmation()
            assertEquals("a1b2c3d", vm.uiState.value.pendingConfirmation?.shortSha)
            vm.confirmPendingAction()
            assertEquals(PrState.MERGED, vm.uiState.value.activeDetail?.summary?.state)
            assertEquals("Updated PR #6436 (Merged).", vm.uiState.value.actionMessage)

            vm.openDetail("pr-6421")
            assertEquals(PrState.CLOSED, vm.uiState.value.activeDetail?.summary?.state)
            vm.requestCloseOrReopenConfirmation()
            assertEquals("Confirm Reopen", vm.uiState.value.pendingConfirmation?.confirmButtonTitle)
            vm.confirmPendingAction()
            assertEquals(PrState.OPEN, vm.uiState.value.activeDetail?.summary?.state)
        }

    @Test
    fun prActionFailsClosedWhenExpectedHeadShaMismatches() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val result = client.performPullRequestAction(
            prId = "pr-6436",
            action = PrActionKind.Merge(PrMergeMethod.SQUASH, expectedHeadSha = "stale0000000"),
        )
        assertTrue(result is CoreValueResult.Failure)
        assertTrue((result as CoreValueResult.Failure).message.contains("Head SHA changed"))
    }
}
