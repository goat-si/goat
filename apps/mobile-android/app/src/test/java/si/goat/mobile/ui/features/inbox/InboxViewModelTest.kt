package si.goat.mobile.ui.features.inbox

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.InboxBucket
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.features.inbox.InboxBiometricOutcome
import si.goat.mobile.features.inbox.InboxViewModel

@OptIn(ExperimentalCoroutinesApi::class)
class InboxViewModelTest {

    @Test
    fun priorityBucketsApproveAnswerSnoozeUnsnoozeAndMarkReadSyncBadgeAndThreadCards() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            val vm = InboxViewModel(
                coreClient = client,
                scope = backgroundScope,
                biometricAuthorizer = InboxBiometricAuthorizer { InboxBiometricOutcome.Authorized },
            )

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
            vm.snooze("appr-release-1", "2h")
            assertEquals(1, vm.uiState.value.needsYouCount)
            assertEquals(1, client.workspace.value.needsYouCount)
            assertEquals(2, vm.uiState.value.snoozedCount)

            vm.unsnooze("appr-release-1")
            assertEquals(2, vm.uiState.value.needsYouCount)
            assertEquals(2, client.workspace.value.needsYouCount)
            assertEquals(1, vm.uiState.value.snoozedCount)

            // Approve resolves BOTH inbox item AND pending thread card + decrements badge
            vm.respondApproval("appr-release-1", approve = true)
            assertEquals(1, vm.uiState.value.needsYouCount)
            assertEquals(1, client.workspace.value.needsYouCount)
            assertEquals(
                "Approved",
                client.workspace.value.inboxItems.first { it.id == "appr-release-1" }.resolvedLabel,
            )
            assertTrue(client.observeThread("thread-m3b").value!!.pendingApprovals.none { it.requestId == "appr-release-1" })

            // Duplicate approval on already-resolved item is cleanly rejected
            vm.respondApproval("appr-release-1", approve = false)
            assertNotNull(vm.uiState.value.feedbackMessage)

            // Question blank answer rejected; valid answer resolves BOTH inbox and pending thread question
            vm.submitAnswer("ask-privacy-1", explicitAnswer = "   ")
            assertNotNull(vm.uiState.value.feedbackMessage)
            assertEquals(1, vm.uiState.value.needsYouCount)

            vm.updateDraftAnswer("ask-privacy-1", "Safe generic (Recommended)")
            vm.submitAnswer("ask-privacy-1")
            assertEquals(0, vm.uiState.value.needsYouCount)
            assertEquals(0, client.workspace.value.needsYouCount)
            assertFalse(client.workspace.value.threads.first { it.id == "thread-m3b" }.needsAttention)
            assertTrue(client.observeThread("thread-m3b").value!!.pendingUserInputs.none { it.requestId == "ask-privacy-1" })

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
