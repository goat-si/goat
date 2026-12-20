package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadViewModel

@OptIn(ExperimentalCoroutinesApi::class)
class ThreadEditPendingTest {
    @Test fun queuedMessageMergesIntoExistingDraftAndLeavesOutbox() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadViewModel("thread-m3b", client, backgroundScope)
        client.setOfflineMode(true)
        vm.updateDraftText("Queued message")
        vm.addAttachment("queued.txt", AttachmentKind.FILE, "1 B")
        vm.sendMessage()
        val queued = vm.uiState.value.outbox.single()
        vm.updateDraftText("Existing draft")
        vm.addAttachment("existing.txt", AttachmentKind.FILE, "1 B")

        ThreadViewModel::class.java.getMethod("editPending", String::class.java).invoke(vm, queued.id)

        assertEquals("Existing draft\n\nQueued message", vm.uiState.value.draftText)
        assertEquals(setOf("existing.txt", "queued.txt"), vm.uiState.value.attachments.map { it.name }.toSet())
        assertTrue(vm.uiState.value.outbox.isEmpty())
    }

    @Test fun failedRemovalRestoresTheOriginalDraft() = runTest(UnconfinedTestDispatcher()) {
        val preview = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by preview {
            override suspend fun cancelOutboxItem(threadId: String, outboxId: String): CoreActionResult =
                CoreActionResult.Rejected("Could not remove queued message")
        }
        val vm = ThreadViewModel("thread-m3b", client, backgroundScope)
        preview.setOfflineMode(true)
        vm.updateDraftText("Queued message")
        vm.sendMessage()
        val queued = vm.uiState.value.outbox.single()
        vm.updateDraftText("Existing draft")

        ThreadViewModel::class.java.getMethod("editPending", String::class.java).invoke(vm, queued.id)

        assertEquals("Existing draft", vm.uiState.value.draftText)
        assertEquals(queued.id, vm.uiState.value.outbox.single().id)
        assertEquals("Could not remove queued message", vm.uiState.value.feedbackMessage)
    }

    @Test fun scopeCancellationDuringRemovalKeepsTheRestoredDraft() = runTest(UnconfinedTestDispatcher()) {
        val preview = PreviewGoatCoreClient()
        val gate = CompletableDeferred<Unit>()
        val client = object : GoatCoreClient by preview {
            override suspend fun cancelOutboxItem(threadId: String, outboxId: String): CoreActionResult {
                gate.await()
                return preview.cancelOutboxItem(threadId, outboxId)
            }
        }
        val store = ThreadDraftStore()
        val scope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher(testScheduler))
        val vm = ThreadViewModel("thread-m3b", client, scope, store)
        preview.setOfflineMode(true)
        vm.updateDraftText("Queued message")
        vm.sendMessage()
        val queued = vm.uiState.value.outbox.single()

        ThreadViewModel::class.java.getMethod("editPending", String::class.java).invoke(vm, queued.id)
        scope.cancel()
        gate.complete(Unit)
        runCurrent()

        assertEquals("Queued message", store.get("thread-m3b").draftText)
        assertTrue(preview.observeThread("thread-m3b").value!!.outbox.isEmpty())
    }

    @Test fun attachmentLimitKeepsTheOutboxAndDraft() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadViewModel("thread-m3b", client, backgroundScope)
        client.setOfflineMode(true)
        vm.updateDraftText("Queued message")
        vm.addAttachment("queued.txt", AttachmentKind.FILE, "1 B")
        vm.sendMessage()
        val queued = vm.uiState.value.outbox.single()
        repeat(100) { vm.addAttachment("existing-$it.txt", AttachmentKind.FILE, "1 B") }

        ThreadViewModel::class.java.getMethod("editPending", String::class.java).invoke(vm, queued.id)

        assertEquals(100, vm.uiState.value.attachments.size)
        assertEquals(queued.id, vm.uiState.value.outbox.single().id)
        assertEquals(
            "Remove attachments from the composer before editing this message.", vm.uiState.value.feedbackMessage,
        )
    }

    @Test fun restoredAttachmentIdDoesNotCollideWithNextAddedAttachment() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val original = ThreadViewModel("thread-m3b", client, backgroundScope, draftStore = ThreadDraftStore())
        client.setOfflineMode(true)
        original.updateDraftText("Queued message")
        original.addAttachment("queued.txt", AttachmentKind.FILE, "1 B")
        original.sendMessage()
        val queued = original.uiState.value.outbox.single()
        val restored = ThreadViewModel("thread-m3b", client, backgroundScope, draftStore = ThreadDraftStore())

        restored.editPending(queued.id)
        restored.addAttachment("new.txt", AttachmentKind.FILE, "1 B")

        assertEquals(2, restored.uiState.value.attachments.size)
        assertEquals(2, restored.uiState.value.attachments.map { it.id }.toSet().size)
    }

    /** Review round 2 P1: a queued attachment whose id collides with a different draft attachment is kept, re-id'd. */
    @Test fun collidingAttachmentIdsKeepBothAttachments() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val first = ThreadViewModel("thread-m3b", client, backgroundScope, draftStore = ThreadDraftStore())
        client.setOfflineMode(true)
        first.updateDraftText("Queued message")
        first.addAttachment("queued.txt", AttachmentKind.FILE, "1 B")
        first.sendMessage()
        val queued = first.uiState.value.outbox.single()
        // A fresh draft store restarts attachment ids, so the new draft attachment reuses the queued one's id.
        val vm = ThreadViewModel("thread-m3b", client, backgroundScope, draftStore = ThreadDraftStore())
        vm.addAttachment("existing.txt", AttachmentKind.FILE, "1 B")
        assertEquals(queued.attachments.single().id, vm.uiState.value.attachments.single().id)

        vm.editPending(queued.id)

        assertEquals(setOf("existing.txt", "queued.txt"), vm.uiState.value.attachments.map { it.name }.toSet())
        assertEquals(2, vm.uiState.value.attachments.map { it.id }.toSet().size)
        assertTrue(vm.uiState.value.outbox.isEmpty())
    }
}
