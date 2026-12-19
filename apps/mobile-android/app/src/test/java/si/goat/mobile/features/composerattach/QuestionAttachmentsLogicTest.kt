package si.goat.mobile.features.composerattach

import kotlinx.coroutines.CompletableDeferred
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
import si.goat.mobile.core.ComposerAttachHostCalls
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.HOST_CALL_NOT_ATTACHED
import si.goat.mobile.core.InlineAskPayload
import si.goat.mobile.core.PreviewComposerAttachHostCalls
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.ThreadDetailSnapshot
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.core.UnboundGoatCoreClient
import si.goat.mobile.ui.features.thread.ThreadViewModel

class QuestionAttachmentsLogicTest {

    private fun attachment(
        id: String,
        kind: AttachmentKind = AttachmentKind.FILE,
        mimeType: String = "text/plain",
        sizeBytes: Long = 2048L,
    ) = ComposerAttachment(
        id = id,
        name = "$id.${if (kind == AttachmentKind.IMAGE) "png" else "txt"}",
        kind = kind,
        sizeLabel = "2 KB",
        uriString = "content://question/$id",
        mimeType = mimeType,
        sizeBytes = sizeBytes,
    )

    @Test
    fun capabilityGateAndAllowCustomAnswerGateMatchRn() = runTest {
        val unattached = object : ComposerAttachHostCalls {}
        val unattachedResult = unattached.getQuestionAttachmentsCapability("env-1")
        assertTrue(
            unattachedResult is CoreValueResult.Failure &&
                unattachedResult.isUnavailable &&
                unattachedResult.message == HOST_CALL_NOT_ATTACHED,
        )

        val previewDefault = PreviewComposerAttachHostCalls()
        assertEquals(
            CoreValueResult.Success(true),
            previewDefault.getQuestionAttachmentsCapability("host-mac-lan"),
        )

        val previewDisabled = PreviewComposerAttachHostCalls(supportsQuestionAttachments = false)
        assertEquals(
            CoreValueResult.Success(false),
            previewDisabled.getQuestionAttachmentsCapability("host-mac-lan"),
        )

        assertTrue(canShowQuestionAttachments(allowCustomAnswer = true, capabilitySupported = true))
        assertFalse(canShowQuestionAttachments(allowCustomAnswer = false, capabilitySupported = true))
        assertFalse(canShowQuestionAttachments(allowCustomAnswer = true, capabilitySupported = false))
        assertFalse(canShowQuestionAttachments(allowCustomAnswer = false, capabilitySupported = false))
    }

    @Test
    fun questionMenuOmitsMediaStudioAndPersistenceAndGatesChooseFiles() {
        val withFiles = buildQuestionAttachmentMenuItems(supportsFiles = true)
        assertEquals(
            listOf(
                ComposerAttachmentMenuActionId.PHOTOS,
                ComposerAttachmentMenuActionId.CAMERA,
                ComposerAttachmentMenuActionId.FILES,
            ),
            withFiles.map { it.id },
        )
        assertEquals(listOf("Photo Library", "Take Photo", "Choose Files"), withFiles.map { it.title.resolveEnglish() })

        val withoutFiles = buildQuestionAttachmentMenuItems(supportsFiles = false)
        assertEquals(
            listOf(
                ComposerAttachmentMenuActionId.PHOTOS,
                ComposerAttachmentMenuActionId.CAMERA,
            ),
            withoutFiles.map { it.id },
        )
    }

    @Test
    fun sharedRequestLimitCountsOtherQuestionsAndIsolatesSeparateRequests() {
        val q1 = QuestionAttachmentKey(askId = "req-1", questionId = "q-1")
        val q2 = QuestionAttachmentKey(askId = "req-1", questionId = "q-2")
        val otherReq = QuestionAttachmentKey(askId = "req-2", questionId = "q-1")
        val map = mapOf(
            q1 to (1..60).map { attachment("a-$it") },
            q2 to (1..35).map { attachment("b-$it") },
            otherReq to (1..10).map { attachment("c-$it") },
        )

        assertEquals(35, otherQuestionsAttachmentCount(map, askId = "req-1", questionId = "q-1"))
        assertEquals(60, otherQuestionsAttachmentCount(map, askId = "req-1", questionId = "q-2"))
        assertEquals(95, totalRequestQuestionAttachmentCount(map, askId = "req-1"))
        assertEquals(5, remainingQuestionAttachmentSlots(map, askId = "req-1"))
        assertEquals(0, otherQuestionsAttachmentCount(map, askId = "req-2", questionId = "q-1"))
        assertEquals(90, remainingQuestionAttachmentSlots(map, askId = "req-2"))
    }

    @Test
    fun pickerErrorDialogsUseRnQuestionAttachmentsCopyVerbatim() {
        assertEquals("Too many attachments.", QUESTION_TOO_MANY_ATTACHMENTS_MESSAGE.resolveEnglish())
        assertEquals("Try again.", QUESTION_TRY_AGAIN_MESSAGE.resolveEnglish())

        val mediaOverflow = questionAttachmentFailureDialog(
            isCamera = false,
            error = null,
            rejectedCount = 2,
        )
        assertNotNull(mediaOverflow)
        assertEquals("Could not attach file", mediaOverflow!!.title.resolveEnglish())
        assertEquals("Too many attachments.", mediaOverflow.message.resolveEnglish())

        val cameraOverflow = questionAttachmentFailureDialog(
            isCamera = true,
            error = null,
            rejectedCount = 1,
        )
        assertNotNull(cameraOverflow)
        assertEquals("Could not take photo", cameraOverflow!!.title.resolveEnglish())
        assertEquals("Too many attachments.", cameraOverflow.message.resolveEnglish())

        val mediaErrorTakesPrecedence = questionAttachmentFailureDialog(
            isCamera = false,
            error = ComposerAttachText.Raw("'big.jpg' exceeds the 10 MB attachment limit."),
            rejectedCount = 1,
        )
        assertNotNull(mediaErrorTakesPrecedence)
        assertEquals("Could not attach file", mediaErrorTakesPrecedence!!.title.resolveEnglish())
        assertEquals("'big.jpg' exceeds the 10 MB attachment limit.", mediaErrorTakesPrecedence.message.resolveEnglish())

        val cameraError = questionAttachmentFailureDialog(
            isCamera = true,
            error = ComposerAttachText.Raw("Failed to read 'shot.jpg'."),
            rejectedCount = 0,
        )
        assertNotNull(cameraError)
        assertEquals("Could not take photo", cameraError!!.title.resolveEnglish())
        assertEquals("Failed to read 'shot.jpg'.", cameraError.message.resolveEnglish())

        assertNull(questionAttachmentFailureDialog(isCamera = false, error = null, rejectedCount = 0))
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun viewModelEnforcesSharedLimitAcrossQuestionsAndAllowCustomAnswerGate() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val baseSnapshot = base.observeThread("thread-m3b").value!!
            val lockedAsk = InlineAskPayload(
                askId = "ask-locked",
                questionId = "q-locked",
                question = "Choose one preset only",
                options = listOf("Alpha", "Beta"),
                allowCustomAnswer = false,
            )
            val snapshotWithLocked = baseSnapshot.copy(
                items = listOf(
                    ThreadFeedItem(
                        id = "msg-locked",
                        kind = ThreadMessageKind.ASK,
                        authorLabel = "Question",
                        body = "Preset only",
                        timestampLabel = "now",
                        ask = lockedAsk,
                    ),
                ) + baseSnapshot.items,
            )
            val flow = kotlinx.coroutines.flow.MutableStateFlow<ThreadDetailSnapshot?>(snapshotWithLocked)
            val client = object : GoatCoreClient by base {
                override fun observeThread(threadId: String) = flow
            }
            val vm = ThreadViewModel("thread-m3b", client, backgroundScope)

            // allowCustomAnswer == false blocks adding question attachments
            val lockedRejected = vm.addQuestionAttachments(
                askId = "ask-locked",
                questionId = "q-locked",
                newAttachments = listOf(attachment("blocked-1")),
            )
            assertEquals(1, lockedRejected)
            assertTrue(vm.uiState.value.questionAttachments("ask-locked", "q-locked").isEmpty())

            // Two questions sharing ask-privacy-1 share one 100-attachment limit
            val firstBatch = (1..60).map { attachment("q1-$it") }
            assertEquals(0, vm.addQuestionAttachments("ask-privacy-1", "q1", firstBatch))
            val secondBatch = (1..45).map { attachment("q2-$it") }
            assertEquals(5, vm.addQuestionAttachments("ask-privacy-1", "q2", secondBatch))
            assertEquals(60, vm.uiState.value.questionAttachments("ask-privacy-1", "q1").size)
            assertEquals(40, vm.uiState.value.questionAttachments("ask-privacy-1", "q2").size)

            // Removing one from q1 frees one slot for q2
            vm.removeQuestionAttachment("ask-privacy-1", "q1", "q1-1")
            assertEquals(59, vm.uiState.value.questionAttachments("ask-privacy-1", "q1").size)
            assertEquals(0, vm.addQuestionAttachments("ask-privacy-1", "q2", listOf(attachment("q2-extra"))))
            assertEquals(41, vm.uiState.value.questionAttachments("ask-privacy-1", "q2").size)
        }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun submitAskAnswerCarriesAttachmentsClearsOnAcceptPreservesOnFailureAndChecksImageLimit() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val calls = mutableListOf<Pair<String, List<ComposerAttachment>>>()
            var shouldFail = true
            val client = object : GoatCoreClient by base {
                override suspend fun answerInlineAsk(
                    threadId: String,
                    askId: String,
                    answer: String,
                    attachments: List<ComposerAttachment>,
                ): CoreActionResult {
                    calls += answer to attachments
                    if (shouldFail) return CoreActionResult.Unavailable("Offline")
                    return base.answerInlineAsk(threadId, askId, answer, attachments)
                }
            }
            val vm = ThreadViewModel("thread-m3b", client, backgroundScope)

            // Attachments alone (without text) are submittable, matching RN userInputDraft.ts:101
            val att1 = attachment("shot-1", kind = AttachmentKind.IMAGE, mimeType = "image/png", sizeBytes = 1024L)
            val att2 = attachment("spec-1", kind = AttachmentKind.FILE, mimeType = "application/pdf", sizeBytes = 4096L)
            vm.addQuestionAttachments("ask-privacy-1", "ask-privacy-1", listOf(att1))
            vm.addQuestionAttachments("ask-privacy-1", "q-second", listOf(att2))

            // A question card submits its own question's attachments only (review: no unkeyed list across questions).
            vm.submitAskAnswer("ask-privacy-1", questionId = "ask-privacy-1")
            assertEquals(1, calls.size)
            assertEquals("", calls.first().first)
            assertEquals(listOf("shot-1"), calls.first().second.map { it.id })
            // Failed submission preserves question attachment drafts
            assertEquals(1, vm.uiState.value.questionAttachments("ask-privacy-1", "ask-privacy-1").size)
            assertEquals(1, vm.uiState.value.questionAttachments("ask-privacy-1", "q-second").size)

            // Retry once online succeeds and clears only that question's drafts
            shouldFail = false
            vm.retryAskAnswer("ask-privacy-1")
            assertEquals(2, calls.size)
            assertEquals(listOf("shot-1"), calls.last().second.map { it.id })
            assertTrue(vm.uiState.value.questionAttachments("ask-privacy-1", "ask-privacy-1").isEmpty())
            assertEquals(1, vm.uiState.value.questionAttachments("ask-privacy-1", "q-second").size)
        }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun submitAskAnswerEnforcesProviderImageByteCapAndPreservesInFlightEdits() =
        runTest(UnconfinedTestDispatcher()) {
            val base = PreviewGoatCoreClient()
            val gate = CompletableDeferred<CoreActionResult>()
            var callCount = 0
            val client = object : GoatCoreClient by base {
                override suspend fun answerInlineAsk(
                    threadId: String,
                    askId: String,
                    answer: String,
                    attachments: List<ComposerAttachment>,
                ): CoreActionResult {
                    callCount += 1
                    return gate.await()
                }
            }
            val vm = ThreadViewModel(
                threadId = "thread-m3b",
                coreClient = client,
                scope = backgroundScope,
                resolveComposerText = ComposerAttachText::resolveEnglish,
            )

            // 9 x 10 MiB images exceed 80 MiB contract limit
            val tenMib = 10L * 1024L * 1024L
            vm.addQuestionAttachments(
                "ask-privacy-1",
                "ask-privacy-1",
                (1..9).map { attachment("img-$it", kind = AttachmentKind.IMAGE, mimeType = "image/png", sizeBytes = tenMib) },
            )
            vm.submitAskAnswer("ask-privacy-1")
            assertEquals(0, callCount)
            assertEquals(PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE.resolveEnglish(), vm.uiState.value.actionErrors["ask-privacy-1"])

            // Remove two images -> 70 MiB -> submit starts
            vm.removeQuestionAttachment("ask-privacy-1", "ask-privacy-1", "img-8")
            vm.removeQuestionAttachment("ask-privacy-1", "ask-privacy-1", "img-9")
            vm.submitAskAnswer("ask-privacy-1")
            assertEquals(1, callCount)

            // Adding an attachment while in flight bumps revision so late ack doesn't wipe the new draft
            vm.addQuestionAttachments("ask-privacy-1", "ask-privacy-1", listOf(attachment("late-1")))
            gate.complete(CoreActionResult.Accepted)
            assertEquals(8, vm.uiState.value.questionAttachments("ask-privacy-1", "ask-privacy-1").size)
        }

    @Test
    fun unboundClientAcceptsAttachmentsOnlyValidationBeforeReturningUnavailable() = runTest {
        val unbound = UnboundGoatCoreClient()
        val blankNoAtt = unbound.answerInlineAsk("t-1", "ask-1", "   ")
        assertTrue(blankNoAtt is CoreActionResult.Rejected)

        val blankWithAtt = unbound.answerInlineAsk(
            threadId = "t-1",
            askId = "ask-1",
            answer = "",
            attachments = listOf(attachment("a-1")),
        )
        assertTrue(blankWithAtt is CoreActionResult.Unavailable)
    }
}
