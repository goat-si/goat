package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import java.io.IOException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import java.util.concurrent.atomic.AtomicInteger
import si.goat.mobile.features.threads.detail.MarkdownBlock
import si.goat.mobile.features.threads.detail.ThreadDraftEntry
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.parseMarkdownBlocks

@OptIn(ExperimentalCoroutinesApi::class)
class ThreadViewModelAndParserTest {

    @Test
    fun markdownParserHandlesHeadingsBulletsParagraphsAndFencedCodeBlocks() {
        val raw = """
            ## Summary
            - Checked `GoatTokens.kt`
            Visit https://github.com/goat-si/goat
            ```kotlin
            val ok = true
            ```
        """.trimIndent()

        val blocks = parseMarkdownBlocks(raw)
        assertEquals(4, blocks.size)
        assertTrue(blocks[0] is MarkdownBlock.Heading)
        assertEquals("Summary", (blocks[0] as MarkdownBlock.Heading).text)
        assertTrue(blocks[1] is MarkdownBlock.Bullet)
        assertTrue(blocks[2] is MarkdownBlock.Paragraph)
        val code = blocks[3] as MarkdownBlock.CodeBlock
        assertEquals("kotlin", code.language)
        assertEquals("val ok = true", code.code)

        // Unclosed streaming code fence parses without throwing
        val streamingBlocks = parseMarkdownBlocks("```bash\n./gradlew check")
        assertEquals(1, streamingBlocks.size)
        assertEquals("./gradlew check", (streamingBlocks.first() as MarkdownBlock.CodeBlock).code)
    }

    @Test
    fun unboundClientNeverCreatesFabricatedThreadOrAttachments() = runTest(UnconfinedTestDispatcher()) {
        val unbound = UnboundGoatCoreClient()
        val (result, createdId) = unbound.createThread()
        assertTrue(result is CoreActionResult.Unavailable)
        assertNull(createdId)

        val vm = ThreadViewModel(
            threadId = "nonexistent",
            coreClient = unbound,
            scope = backgroundScope,
        )
        assertFalse(vm.uiState.value.hasSnapshot)
        assertFalse(vm.uiState.value.canSend)

        vm.openAttachPicker()
        assertFalse(vm.uiState.value.showAttachPickerSheet)
        vm.addAttachment("fake.kt", AttachmentKind.FILE, "1 KB")
        assertTrue(vm.uiState.value.attachments.isEmpty())
        vm.openModelPicker()
        assertFalse(vm.uiState.value.showModelPickerSheet)
    }

    @Test
    fun concurrentSendGuardPreventsDuplicatesAndPreservesSubsequentDraftEdits() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val sendGate = CompletableDeferred<CoreActionResult>()
            val sendCount = AtomicInteger(0)
            val suspendingClient = object : GoatCoreClient by base {
                override suspend fun sendMessageWithOptions(
                    threadId: String,
                    text: String,
                    selection: ComposerSelection,
                    attachments: List<ComposerAttachment>,
                ): CoreActionResult {
                    sendCount.incrementAndGet()
                    return sendGate.await()
                }
            }

            val vm = ThreadViewModel(
                threadId = "thread-m3b",
                coreClient = suspendingClient,
                scope = backgroundScope,
            )

            vm.updateDraftText("First message")
            vm.sendMessage()
            assertTrue(vm.uiState.value.isSending)

            // Second immediate submission is blocked by atomic in-flight guard
            vm.sendMessage()
            assertEquals(1, sendCount.get())

            // User starts typing a second message BEFORE the first request resolves
            vm.updateDraftText("Second message typed while first is in flight")
            sendGate.complete(CoreActionResult.Accepted)

            // Guard releases and newer draft revision is preserved untouched!
            assertFalse(vm.uiState.value.isSending)
            assertEquals("Second message typed while first is in flight", vm.uiState.value.draftText)
        }

    @Test
    fun threadSwitchingCancelsCollectorsAndRestoresPerThreadDrafts() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val trackedFlowA = MutableStateFlow(base.observeThread("thread-m3b").value)
        val trackedFlowB = MutableStateFlow(base.observeThread("thread-pen-relay").value)
        val trackedClient = object : GoatCoreClient by base {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> =
                if (threadId == "thread-m3b") trackedFlowA else trackedFlowB
        }

        val draftStore = ThreadDraftStore(maxEntries = 2)
        val dispatcher = UnconfinedTestDispatcher(testScheduler)

        // Open Thread A, type draft & add attachment
        val scopeA = CoroutineScope(SupervisorJob() + dispatcher)
        val vmA = ThreadViewModel("thread-m3b", trackedClient, scopeA, draftStore)
        assertEquals(1, trackedFlowA.subscriptionCount.value)
        vmA.updateDraftText("Unsent draft for A")
        vmA.addAttachment("Notes.md", AttachmentKind.FILE, "2 KB")

        // Switch to Thread B: cancel scope A -> subscriptionCount on A drops to 0!
        scopeA.cancel()
        assertEquals(0, trackedFlowA.subscriptionCount.value)

        val scopeB = CoroutineScope(SupervisorJob() + dispatcher)
        val vmB = ThreadViewModel("thread-pen-relay", trackedClient, scopeB, draftStore)
        assertEquals(1, trackedFlowB.subscriptionCount.value)
        assertEquals("", vmB.uiState.value.draftText)
        vmB.updateDraftText("Unsent draft for B")
        scopeB.cancel()
        assertEquals(0, trackedFlowB.subscriptionCount.value)

        // Return to Thread A -> draft & attachment restored cleanly, and new attachments get unique IDs!
        val scopeA2 = CoroutineScope(SupervisorJob() + dispatcher)
        val vmA2 = ThreadViewModel("thread-m3b", trackedClient, scopeA2, draftStore)
        assertEquals("Unsent draft for A", vmA2.uiState.value.draftText)
        assertEquals(1, vmA2.uiState.value.attachments.size)
        vmA2.addAttachment("Second.md", AttachmentKind.FILE, "3 KB")
        assertEquals(2, vmA2.uiState.value.attachments.map { it.id }.distinct().size)
        scopeA2.cancel()
        assertEquals(0, trackedFlowA.subscriptionCount.value)

        // The bound forgets threads that were only opened, never unsent text.
        draftStore.put("thread-c", ThreadDraftEntry(expandedRunFoldIds = setOf("fold")))
        draftStore.put("thread-d", ThreadDraftEntry(expandedRunFoldIds = setOf("fold")))
        assertEquals(3, draftStore.size())
        assertEquals("Unsent draft for A", draftStore.get("thread-m3b").draftText)
        assertEquals("Unsent draft for B", draftStore.get("thread-pen-relay").draftText)
    }

    @Test
    fun nonCancellableSendAcrossSwitchBlocksDuplicatesAndNeverClobbersNewerDraft() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val sendGate = CompletableDeferred<CoreActionResult>()
            val sendCount = AtomicInteger(0)
            val nonCancellableClient = object : GoatCoreClient by base {
                override suspend fun sendMessageWithOptions(
                    threadId: String,
                    text: String,
                    selection: ComposerSelection,
                    attachments: List<ComposerAttachment>,
                ): CoreActionResult = withContext(NonCancellable) {
                    sendCount.incrementAndGet()
                    sendGate.await()
                }
            }

            val draftStore = ThreadDraftStore()
            val dispatcher = UnconfinedTestDispatcher(testScheduler)

            // Start suspended non-cancellable send on VM1 for thread A
            val scope1 = CoroutineScope(SupervisorJob() + dispatcher)
            val vm1 = ThreadViewModel("thread-m3b", nonCancellableClient, scope1, draftStore)
            vm1.updateDraftText("First payload")
            vm1.sendMessage()
            assertEquals(1, sendCount.get())
            assertTrue(vm1.uiState.value.isSending)

            // Switch away (dispose VM1) and immediately return (VM2 for thread A)
            scope1.cancel()
            val scope2 = CoroutineScope(SupervisorJob() + dispatcher)
            val vm2 = ThreadViewModel("thread-m3b", nonCancellableClient, scope2, draftStore)

            // VM2 MUST see shared isSending == true and block duplicate submission!
            assertTrue(vm2.uiState.value.isSending)
            vm2.sendMessage()
            assertEquals(1, sendCount.get())

            // User types newer draft on VM2 before VM1's non-cancellable send acknowledges
            vm2.updateDraftText("Newer draft typed on VM2")
            sendGate.complete(CoreActionResult.Accepted)

            // Late acknowledgement releases reservation WITHOUT erasing VM2's newer draft!
            assertFalse(vm2.uiState.value.isSending)
            assertEquals("Newer draft typed on VM2", vm2.uiState.value.draftText)
            scope2.cancel()
        }

    @Test
    fun thrownSendExceptionIsCaughtWithoutUncaughtLeakAndPreservesDraft() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            var shouldThrow = true
            val flakyClient = object : GoatCoreClient by base {
                override suspend fun sendMessageWithOptions(
                    threadId: String,
                    text: String,
                    selection: ComposerSelection,
                    attachments: List<ComposerAttachment>,
                ): CoreActionResult {
                    if (shouldThrow) throw IOException("socket reset")
                    return base.sendMessageWithOptions(threadId, text, selection, attachments)
                }
            }

            var uncaught: Throwable? = null
            val handler = CoroutineExceptionHandler { _, error -> uncaught = error }
            val vmScope = CoroutineScope(SupervisorJob() + UnconfinedTestDispatcher(testScheduler) + handler)
            val vm = ThreadViewModel("thread-m3b", flakyClient, vmScope)

            vm.updateDraftText("Important unsent message")
            vm.sendMessage()

            // Must NOT leak to uncaught handler; draft preserved; guard released!
            assertNull(uncaught)
            assertFalse(vm.uiState.value.isSending)
            assertEquals("Important unsent message", vm.uiState.value.draftText)
            assertEquals("Could not send the message. Your draft is still here.", vm.uiState.value.feedbackMessage)

            // Subsequent send succeeds once network recovers
            shouldThrow = false
            vm.sendMessage()
            assertEquals("", vm.uiState.value.draftText)
            vmScope.cancel()
        }

    @Test
    fun composerTriggersInlineDecisionsSyncInboxAndOutboxPreservesOriginalSelection() =
        runTest(UnconfinedTestDispatcher()) {
            val client = PreviewGoatCoreClient()
            val vm = ThreadViewModel(
                threadId = "thread-m3b",
                coreClient = client,
                scope = backgroundScope,
            )

            // @mention and /slash triggers
            vm.updateDraftText("Please ask @and")
            assertEquals(SuggestionTrigger.MENTION, vm.uiState.value.activeTrigger?.trigger)
            vm.applySuggestion(vm.uiState.value.autocompleteSuggestions.first { it.title == "@android-builder" })
            assertEquals("Please ask @android-builder ", vm.uiState.value.draftText)

            vm.updateDraftText("/rev")
            assertEquals(SuggestionTrigger.SLASH, vm.uiState.value.activeTrigger?.trigger)
            vm.applySuggestion(vm.uiState.value.autocompleteSuggestions.first { it.title == "/review" })
            assertEquals("/review ", vm.uiState.value.draftText)

            assertEquals(CoreActionResult.Accepted, client.respondToApproval("thread-m3b", "appr-release-1", si.goat.mobile.features.threads.ProviderApprovalDecision.ACCEPT))
            assertEquals(CoreActionResult.Accepted, client.submitUserInput("thread-m3b", "ask-privacy-1", mapOf("privacy" to listOf("Safe generic (Recommended)"))))
            assertEquals(0, client.workspace.value.needsYouCount)
            assertFalse(client.workspace.value.threads.first { it.id == "thread-m3b" }.needsAttention)

            // Regression (P2 #7): Sending while streaming settles old streaming row + workspace isRunning
            client.emitStreamingDelta("thread-m3b", "\n- Tail")
            vm.updateDraftText("Follow up during streaming")
            vm.sendMessage()
            assertFalse(vm.uiState.value.isStreaming)
            assertTrue(vm.uiState.value.items.none { it.isStreaming })
            assertFalse(client.workspace.value.threads.first { it.id == "thread-m3b" }.isRunning)

            // Regression (P2 #6): Offline outbox preserves original Claude selection even after switching to GPT!
            client.setOfflineMode(true)
            vm.updateDraftText("Queued on Claude")
            vm.sendMessage()
            assertEquals(1, vm.uiState.value.outbox.size)
            val outboxId = vm.uiState.value.outbox.first().id
            assertEquals("Claude Sonnet 4", vm.uiState.value.outbox.first().selection.modelLabel)

            // Retry while still offline -> FAILED
            vm.retryOutbox(outboxId)
            assertEquals(OutboxStatus.FAILED, vm.uiState.value.outbox.first().status)
            assertNotNull(vm.uiState.value.outbox.first().errorReason)

            // Change model picker to GPT before reconnecting -> retry delivers with original Claude!
            vm.updateComposerSelection(
                ComposerSelection(
                    modelId = "gpt-6.3-astra",
                    modelLabel = "GPT-6.3 Astra",
                    effort = "Extra High",
                    mode = "Review",
                ),
            )
            client.setOfflineMode(false)
            vm.retryOutbox(outboxId)
            assertTrue(vm.uiState.value.outbox.isEmpty())
            assertEquals("Claude Sonnet 4", vm.uiState.value.items.first().authorLabel)
            // Active picker selection stays GPT-6.3 Astra rather than reverting to Claude!
            assertEquals("GPT-6.3 Astra", vm.uiState.value.composerSelection.modelLabel)

            // Queue & cancel offline message
            client.setOfflineMode(true)
            vm.updateDraftText("Cancel this draft")
            vm.sendMessage()
            assertEquals(1, vm.uiState.value.outbox.size)
            vm.cancelOutbox(vm.uiState.value.outbox.first().id)
            assertTrue(vm.uiState.value.outbox.isEmpty())
        }
}
