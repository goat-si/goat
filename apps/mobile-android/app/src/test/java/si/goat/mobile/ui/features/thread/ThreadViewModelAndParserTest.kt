package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.InlineDecisionState
import si.goat.mobile.core.OutboxStatus
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.SuggestionTrigger
import si.goat.mobile.core.ThreadDetailSnapshot
import si.goat.mobile.core.UnboundGoatCoreClient
import java.util.concurrent.atomic.AtomicInteger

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

        // Return to Thread A -> draft & attachment restored cleanly!
        val scopeA2 = CoroutineScope(SupervisorJob() + dispatcher)
        val vmA2 = ThreadViewModel("thread-m3b", trackedClient, scopeA2, draftStore)
        assertEquals("Unsent draft for A", vmA2.uiState.value.draftText)
        assertEquals(1, vmA2.uiState.value.attachments.size)
        scopeA2.cancel()
        assertEquals(0, trackedFlowA.subscriptionCount.value)

        // Verify LRU bound evicts oldest when exceeding maxEntries
        draftStore.put("thread-c", ThreadDraftEntry(draftText = "C"))
        assertEquals(2, draftStore.size())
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

            // Inline Approval + Inline Ask sync BOTH thread feed AND inbox badge count!
            assertEquals(2, client.workspace.value.needsYouCount)
            vm.respondToApproval("appr-release-1", approve = true)
            assertEquals(1, client.workspace.value.needsYouCount)
            val approvedCard = vm.uiState.value.items.first { it.approval?.approvalId == "appr-release-1" }
            assertEquals(InlineDecisionState.APPROVED, approvedCard.approval?.decisionState)

            vm.submitAskAnswer("ask-privacy-1", explicitAnswer = "Safe generic (Recommended)")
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

            // Queue & cancel offline message
            client.setOfflineMode(true)
            vm.updateDraftText("Cancel this draft")
            vm.sendMessage()
            assertEquals(1, vm.uiState.value.outbox.size)
            vm.cancelOutbox(vm.uiState.value.outbox.first().id)
            assertTrue(vm.uiState.value.outbox.isEmpty())
        }
}
