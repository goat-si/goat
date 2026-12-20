package si.goat.mobile.ui.features.threads

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadRowAction
import si.goat.mobile.features.threads.list.ThreadsRowActionsController
import si.goat.mobile.features.threads.list.ThreadsViewModel

@OptIn(ExperimentalCoroutinesApi::class)
class ThreadsRowActionsViewModelTest {

    @Test
    fun undoIsHiddenWhenAnyRequiredRestoreCallIsUnavailable() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope)
        val row = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "thread-pen-relay" }
        val partial = object : ThreadsListActionsClient by client {
            override val supportedActionCalls = setOf(ThreadListActionCall.SETTLE)
        }
        val controller = ThreadsRowActionsController(partial, backgroundScope) { 1_800_000_000_000L }
        controller.performAction(ThreadRowAction.Settle, row, null)
        assertNull(controller.state.value.undoNotice)
    }

    @Test
    fun settleSnoozeAndUnpinShowUndoNoticesAndUndoRestoresState() = runTest(UnconfinedTestDispatcher()) {
        val now = 1_800_000_000_000L
        val client = PreviewGoatCoreClient()
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope, clockEpochMs = { now })

        // Pick active row (thread-pen-relay) and pin it first so settle-undo verifies pin restoration too.
        val row = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "thread-pen-relay" }
        vm.performRowAction(ThreadRowAction.Pin, row)
        assertTrue(client.workspace.value.threads.first { it.id == "thread-pen-relay" }.isPinned)

        // 1. Settle moves thread to Settled shelf, clears pin, shows "Settled thread" undo notice.
        val pinnedRow = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "thread-pen-relay" }
        vm.performRowAction(ThreadRowAction.Settle, pinnedRow)
        assertEquals("Settled thread", vm.uiState.value.rowActions.undoNotice?.message)
        assertTrue(client.threadsListMetadata.value["thread-pen-relay"]?.isSettled == true)
        assertFalse(client.workspace.value.threads.first { it.id == "thread-pen-relay" }.isPinned)

        // Undo restores thread out of Settled AND restores pin.
        vm.undoLastAction()
        assertNull(vm.uiState.value.rowActions.undoNotice)
        assertFalse(client.threadsListMetadata.value["thread-pen-relay"]?.isSettled == true)
        assertTrue(client.workspace.value.threads.first { it.id == "thread-pen-relay" }.isPinned)

        // 2. Unpin clears pin and shows "Unpinned thread" undo notice; Undo re-pins.
        val repinnedRow = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "thread-pen-relay" }
        vm.performRowAction(ThreadRowAction.Unpin, repinnedRow)
        assertEquals("Unpinned thread", vm.uiState.value.rowActions.undoNotice?.message)
        assertFalse(client.workspace.value.threads.first { it.id == "thread-pen-relay" }.isPinned)

        vm.undoLastAction()
        assertTrue(client.workspace.value.threads.first { it.id == "thread-pen-relay" }.isPinned)

        // 3. Snooze moves thread to Snoozed shelf and shows "Snoozed thread" undo notice; Undo wakes it.
        val targetRow = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "thread-pen-relay" }
        vm.performRowAction(ThreadRowAction.Snooze(now + 3_600_000L, "1h"), targetRow)
        assertEquals("Snoozed thread", vm.uiState.value.rowActions.undoNotice?.message)
        assertEquals(now + 3_600_000L, client.threadsListMetadata.value["thread-pen-relay"]?.snoozedUntilEpochMs)

        vm.undoLastAction()
        assertNull(client.threadsListMetadata.value["thread-pen-relay"]?.snoozedUntilEpochMs)
    }

    @Test
    fun undoNoticeAutoDismissesAfterFiveSeconds() = runTest(StandardTestDispatcher()) {
        val now = 1_800_000_000_000L
        val client = PreviewGoatCoreClient()
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope, clockEpochMs = { now })
        runCurrent()

        val row = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "thread-pen-relay" }
        vm.performRowAction(ThreadRowAction.Settle, row)
        runCurrent()
        assertEquals("Settled thread", vm.uiState.value.rowActions.undoNotice?.message)

        advanceTimeBy(4_900L)
        runCurrent()
        assertNotNull("Undo notice must remain visible before 5s", vm.uiState.value.rowActions.undoNotice)

        advanceTimeBy(200L)
        runCurrent()
        assertNull("Undo notice must auto-dismiss after 5s", vm.uiState.value.rowActions.undoNotice)
    }

    @Test
    fun renameRejectsEmptyAndUpdatesOnValidTitle() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope)
        val row = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "thread-pen-relay" }
        val original = row.thread.title

        vm.performRowAction(ThreadRowAction.Rename, row)
        assertEquals(original, vm.uiState.value.rowActions.renameDialog?.originalTitle)

        // Empty title rejected without closing or mutating thread.
        vm.submitRename("   ")
        assertEquals("Thread title cannot be empty.", vm.uiState.value.rowActions.renameDialog?.errorMessage)
        assertEquals(original, client.workspace.value.threads.first { it.id == "thread-pen-relay" }.title)

        // Valid title renames and closes dialog.
        vm.submitRename("Pen relay hardened")
        assertNull(vm.uiState.value.rowActions.renameDialog)
        assertEquals("Pen relay hardened", client.workspace.value.threads.first { it.id == "thread-pen-relay" }.title)
    }

    @Test
    fun deleteRequiresConfirmationBeforeRemovingThread() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope)
        val row = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "thread-pen-relay" }

        // Triggering Delete opens confirmation dialog without deleting yet.
        vm.performRowAction(ThreadRowAction.Delete, row)
        assertNotNull(vm.uiState.value.rowActions.deleteDialog)
        assertTrue(client.workspace.value.threads.any { it.id == "thread-pen-relay" })

        // Cancelling keeps the thread intact.
        vm.dismissDelete()
        assertNull(vm.uiState.value.rowActions.deleteDialog)
        assertTrue(client.workspace.value.threads.any { it.id == "thread-pen-relay" })

        // Confirming removes the thread.
        vm.performRowAction(ThreadRowAction.Delete, row)
        vm.confirmDelete()
        assertNull(vm.uiState.value.rowActions.deleteDialog)
        assertFalse(client.workspace.value.threads.any { it.id == "thread-pen-relay" })
    }

    @Test
    fun customSnoozeRejectsPastTimeAndAppliesFutureTime() = runTest(UnconfinedTestDispatcher()) {
        val now = 1_800_000_000_000L
        val client = PreviewGoatCoreClient()
        val vm = ThreadsViewModel(coreClient = client, scope = backgroundScope, clockEpochMs = { now })
        val row = vm.uiState.value.listItems.filterIsInstance<ThreadListV2Entry.ThreadRow>()
            .first { it.thread.id == "thread-pen-relay" }

        // Past snooze triggers error alert and does NOT snooze.
        vm.performRowAction(ThreadRowAction.CustomSnooze, row)
        assertNotNull(vm.uiState.value.rowActions.customSnoozeDialog)
        vm.submitCustomSnooze(now - 60_000L, "now")
        assertEquals("Could not snooze thread", vm.uiState.value.rowActions.alert?.title)
        assertNull(client.threadsListMetadata.value["thread-pen-relay"]?.snoozedUntilEpochMs)

        // Future snooze applies and displays "Snoozed thread" undo notice.
        vm.dismissActionAlert()
        vm.performRowAction(ThreadRowAction.CustomSnooze, row)
        vm.submitCustomSnooze(now + 7_200_000L, "2h")
        assertEquals(now + 7_200_000L, client.threadsListMetadata.value["thread-pen-relay"]?.snoozedUntilEpochMs)
        assertEquals("Snoozed thread", vm.uiState.value.rowActions.undoNotice?.message)
    }

    @Test
    fun unboundClientExposesNoRowActionCalls() = runTest(UnconfinedTestDispatcher()) {
        val vm = ThreadsViewModel(coreClient = UnboundGoatCoreClient(), scope = backgroundScope)
        assertTrue(vm.uiState.value.availableActionCalls.isEmpty())
    }
}
