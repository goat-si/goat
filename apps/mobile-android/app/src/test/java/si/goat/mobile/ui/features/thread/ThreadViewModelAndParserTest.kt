package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.InlineDecisionState
import si.goat.mobile.core.OutboxStatus
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.SuggestionTrigger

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
    fun composerTriggersAutocompleteAttachmentsModelPickerAndInlineCardsWork() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadViewModel(
            threadId = "thread-m3b",
            coreClient = client,
            scope = backgroundScope,
        )

        // @mention trigger mid-sentence
        vm.updateDraftText("Please ask @and")
        assertEquals(SuggestionTrigger.MENTION, vm.uiState.value.activeTrigger?.trigger)
        assertTrue(vm.uiState.value.autocompleteSuggestions.any { it.title == "@android-builder" })
        vm.applySuggestion(vm.uiState.value.autocompleteSuggestions.first { it.title == "@android-builder" })
        assertEquals("Please ask @android-builder ", vm.uiState.value.draftText)
        assertNull(vm.uiState.value.activeTrigger)

        // /slash trigger only at start
        vm.updateDraftText("/rev")
        assertEquals(SuggestionTrigger.SLASH, vm.uiState.value.activeTrigger?.trigger)
        assertTrue(vm.uiState.value.autocompleteSuggestions.any { it.title == "/review" })
        vm.applySuggestion(vm.uiState.value.autocompleteSuggestions.first { it.title == "/review" })
        assertEquals("/review ", vm.uiState.value.draftText)

        // Attachment chip queue + Model/Effort/Mode picker
        vm.addAttachment("GoatTokens.kt", AttachmentKind.FILE, "11 KB")
        assertEquals(1, vm.uiState.value.attachments.size)
        vm.updateComposerSelection(
            ComposerSelection(
                modelId = "gpt-6.3-astra",
                modelLabel = "GPT-6.3 Astra",
                effort = "Extra High",
                mode = "Review",
            ),
        )
        assertEquals("GPT-6.3 Astra", vm.uiState.value.modelLabel)
        assertEquals("Review", vm.uiState.value.composerSelection.mode)

        // Tool call expand/collapse toggle
        vm.toggleToolCallExpanded("msg-2")
        assertTrue("msg-2" in vm.uiState.value.expandedToolCallIds)
        vm.toggleToolCallExpanded("msg-2")
        assertFalse("msg-2" in vm.uiState.value.expandedToolCallIds)

        // Inline Approval + Inline Ask cards
        vm.respondToApproval("appr-release-1", approve = true)
        val approvedCard = vm.uiState.value.items.first { it.approval?.approvalId == "appr-release-1" }
        assertEquals(InlineDecisionState.APPROVED, approvedCard.approval?.decisionState)

        vm.submitAskAnswer("ask-privacy-1", explicitAnswer = "Safe generic (Recommended)")
        val answeredCard = vm.uiState.value.items.first { it.ask?.askId == "ask-privacy-1" }
        assertEquals("Safe generic (Recommended)", answeredCard.ask?.selectedAnswer)

        // Clear unread below count
        assertEquals(1, vm.uiState.value.unreadBelowCount)
        vm.markScrolledToBottom()
        assertEquals(0, vm.uiState.value.unreadBelowCount)
    }

    @Test
    fun stopStreamingAndOfflineOutboxQueueRetryAndCancelWorkDeterministically() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val vm = ThreadViewModel(
            threadId = "thread-m3b",
            coreClient = client,
            scope = backgroundScope,
        )

        // Streaming delta & Stop run
        client.emitStreamingDelta("thread-m3b", "\n- Streaming delta line")
        assertEquals("\n- Streaming delta line", vm.streamingDelta.value)
        assertTrue(vm.uiState.value.isStreaming)

        vm.stopRun()
        assertFalse(vm.uiState.value.isStreaming)
        assertEquals("", vm.streamingDelta.value)
        assertTrue(vm.uiState.value.items.first().body.contains("[Run stopped]"))

        // Offline mode -> message queues into outbox and clears draft
        client.setOfflineMode(true)
        assertTrue(vm.uiState.value.isOffline)
        vm.updateDraftText("Run zipalign check when back online")
        vm.sendMessage()
        assertEquals("", vm.uiState.value.draftText)
        assertEquals(1, vm.uiState.value.outbox.size)
        val outboxId = vm.uiState.value.outbox.first().id
        assertEquals(OutboxStatus.QUEUED, vm.uiState.value.outbox.first().status)

        // Retry while still offline -> transitions to FAILED with clear error reason
        vm.retryOutbox(outboxId)
        assertEquals(OutboxStatus.FAILED, vm.uiState.value.outbox.first().status)
        assertNotNull(vm.uiState.value.outbox.first().errorReason)

        // Reconnect and retry -> delivers message and drains outbox
        client.setOfflineMode(false)
        val itemsBeforeDelivery = vm.uiState.value.items.size
        vm.retryOutbox(outboxId)
        assertTrue(vm.uiState.value.outbox.isEmpty())
        assertEquals(itemsBeforeDelivery + 2, vm.uiState.value.items.size)

        // Queue another offline message and cancel it
        client.setOfflineMode(true)
        vm.updateDraftText("Cancel this draft")
        vm.sendMessage()
        assertEquals(1, vm.uiState.value.outbox.size)
        vm.cancelOutbox(vm.uiState.value.outbox.first().id)
        assertTrue(vm.uiState.value.outbox.isEmpty())
    }
}
