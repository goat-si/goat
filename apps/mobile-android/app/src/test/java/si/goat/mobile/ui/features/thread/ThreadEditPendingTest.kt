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
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PreviewGoatCoreClient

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
}
