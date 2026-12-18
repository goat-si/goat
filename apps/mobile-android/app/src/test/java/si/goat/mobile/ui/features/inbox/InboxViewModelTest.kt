package si.goat.mobile.ui.features.inbox

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.InboxBucket
import si.goat.mobile.core.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
class InboxViewModelTest {

    @Test
    fun priorityBucketsApproveAnswerSnoozeUnsnoozeAndMarkReadSyncBadgeCount() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = InboxViewModel(coreClient = client, scope = backgroundScope)

        // Initial buckets ordered NEEDS_YOU -> RUNNING -> UNREAD_DONE -> SNOOZED
        assertEquals(
            listOf(
                InboxBucket.NEEDS_YOU,
                InboxBucket.RUNNING,
                InboxBucket.UNREAD_DONE,
                InboxBucket.SNOOZED,
            ),
            vm.uiState.value.sections.map { it.bucket },
        )
        assertEquals(2, vm.uiState.value.needsYouCount)
        assertEquals(2, client.workspace.value.needsYouCount)

        // Reverse state: Snooze a NEEDS_YOU item -> decrements needsYouCount; Unsnooze -> restores it!
        vm.snooze("inbox-approve-release", "2h")
        assertEquals(1, vm.uiState.value.needsYouCount)
        assertEquals(1, client.workspace.value.needsYouCount)
        assertEquals(2, vm.uiState.value.snoozedCount)

        vm.unsnooze("inbox-approve-release")
        assertEquals(2, vm.uiState.value.needsYouCount)
        assertEquals(2, client.workspace.value.needsYouCount)
        assertEquals(1, vm.uiState.value.snoozedCount)

        // Approve resolves approval item and decrements badge count
        vm.respondApproval("inbox-approve-release", approve = true)
        assertEquals(1, vm.uiState.value.needsYouCount)
        assertEquals(1, client.workspace.value.needsYouCount)
        assertEquals(
            "Approved",
            client.workspace.value.inboxItems.first { it.id == "inbox-approve-release" }.resolvedLabel,
        )

        // Question blank answer rejected; valid answer resolves and clears NEEDS_YOU badge to 0
        vm.submitAnswer("inbox-ask-channel", explicitAnswer = "   ")
        assertNotNull(vm.uiState.value.feedbackMessage)
        assertEquals(1, vm.uiState.value.needsYouCount)

        vm.updateDraftAnswer("inbox-ask-channel", "Safe generic (Recommended)")
        vm.submitAnswer("inbox-ask-channel")
        assertEquals(0, vm.uiState.value.needsYouCount)
        assertEquals(0, client.workspace.value.needsYouCount)

        // Mark all read clears UNREAD_DONE unread count
        assertTrue(vm.uiState.value.hasUnreadDone)
        vm.markAllRead()
        assertFalse(vm.uiState.value.hasUnreadDone)
        assertEquals(0, vm.uiState.value.unreadDoneCount)

        // Bucket filter narrows visible sections cleanly
        vm.selectBucketFilter(InboxBucket.SNOOZED)
        assertEquals(1, vm.uiState.value.sections.size)
        assertEquals(InboxBucket.SNOOZED, vm.uiState.value.sections.first().bucket)
    }
}
