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
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.HOST_CALL_NOT_ATTACHED
import si.goat.mobile.features.threads.PreviewComposerAttachHostCalls
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.detail.ThreadFeedController
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.PendingUserInput
import si.goat.mobile.features.threads.attach.ComposerAttachText
import si.goat.mobile.features.threads.attach.ComposerAttachmentMenuActionId
import si.goat.mobile.features.threads.attach.PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE
import si.goat.mobile.features.threads.attach.QUESTION_TOO_MANY_ATTACHMENTS_MESSAGE
import si.goat.mobile.features.threads.attach.QUESTION_TRY_AGAIN_MESSAGE
import si.goat.mobile.features.threads.attach.QuestionAttachmentKey
import si.goat.mobile.features.threads.attach.buildQuestionAttachmentMenuItems
import si.goat.mobile.features.threads.attach.canShowQuestionAttachments
import si.goat.mobile.features.threads.attach.otherQuestionsAttachmentCount
import si.goat.mobile.features.threads.attach.questionAttachmentFailureDialog
import si.goat.mobile.features.threads.attach.remainingQuestionAttachmentSlots
import si.goat.mobile.features.threads.attach.totalRequestQuestionAttachmentCount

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
    fun controllerEnforcesSharedLimitAndCustomAnswerGate() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val original = base.observeThread("thread-m3b").value!!
        val request = PendingUserInput("req", listOf(
            UserInputQuestion("q1", "", "First", emptyList()),
            UserInputQuestion("q2", "", "Second", emptyList()),
            UserInputQuestion("locked", "", "Locked", emptyList(), allowCustomAnswer = false),
        ))
        val flow = kotlinx.coroutines.flow.MutableStateFlow<ThreadDetailSnapshot?>(original.copy(pendingUserInputs = listOf(request)))
        val client = object : GoatCoreClient by base { override fun observeThread(threadId: String) = flow }
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
        assertEquals(1, controller.addQuestionAttachments("req", "locked", listOf(attachment("blocked"))))
        assertTrue(controller.questionAttachments("req", "locked").isEmpty())
        assertEquals(0, controller.addQuestionAttachments("req", "q1", (1..60).map { attachment("q1-$it") }))
        assertEquals(5, controller.addQuestionAttachments("req", "q2", (1..45).map { attachment("q2-$it") }))
        assertEquals(60, controller.questionAttachments("req", "q1").size)
        assertEquals(40, controller.questionAttachments("req", "q2").size)
        controller.removeQuestionAttachment("req", "q1", "q1-1")
        assertEquals(59, controller.questionAttachments("req", "q1").size)
        assertEquals(0, controller.addQuestionAttachments("req", "q2", listOf(attachment("extra"))))
        assertEquals(41, controller.questionAttachments("req", "q2").size)
        assertEquals(1, controller.addQuestionAttachments("missing", "q1", listOf(attachment("stale"))))
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun attachmentOnlySubmissionRetriesAndClearsOnSuccess() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val calls = mutableListOf<Pair<Map<String, List<String>>, Map<String, List<ComposerAttachment>>>>()
        var fail = true
        val client = object : GoatCoreClient by base {
            override suspend fun submitUserInputWithAttachments(threadId: String, requestId: String, answers: Map<String, List<String>>, attachmentsByQuestionId: Map<String, List<ComposerAttachment>>): CoreActionResult {
                calls += answers to attachmentsByQuestionId
                return if (fail) CoreActionResult.Unavailable("Offline") else CoreActionResult.Accepted
            }
        }
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
        val request = controller.uiState.value.question!!
        val q = request.questions.single().id
        val image = attachment("shot", kind = AttachmentKind.IMAGE, mimeType = "image/png")
        controller.addQuestionAttachments(request.requestId, q, listOf(image))
        controller.submitUserInput()
        assertEquals(1, calls.size)
        assertEquals(emptyList<String>(), calls.single().first[q])
        assertEquals(listOf(image), calls.single().second[q])
        assertEquals(listOf(image), controller.questionAttachments(request.requestId, q))
        fail = false
        controller.submitUserInput()
        assertEquals(2, calls.size)
        assertEquals(listOf(image), calls.last().second[q])
        assertTrue(controller.questionAttachments(request.requestId, q).isEmpty())
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun imageLimitAndInFlightDraftEditsArePreserved() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val gate = CompletableDeferred<CoreActionResult>()
        var calls = 0
        val client = object : GoatCoreClient by base {
            override suspend fun submitUserInputWithAttachments(threadId: String, requestId: String, answers: Map<String, List<String>>, attachmentsByQuestionId: Map<String, List<ComposerAttachment>>): CoreActionResult {
                calls++
                return gate.await()
            }
        }
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope, ComposerAttachText::resolveEnglish)
        val request = controller.uiState.value.question!!
        val q = request.questions.single().id
        val tenMib = 10L * 1024L * 1024L
        controller.addQuestionAttachments(request.requestId, q, (1..9).map { attachment("img-$it", AttachmentKind.IMAGE, "image/png", tenMib) })
        controller.submitUserInput()
        assertEquals(0, calls)
        assertEquals(PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE.resolveEnglish(), controller.uiState.value.errorMessage)
        controller.removeQuestionAttachment(request.requestId, q, "img-8")
        controller.removeQuestionAttachment(request.requestId, q, "img-9")
        controller.submitUserInput()
        assertEquals(1, calls)
        controller.addQuestionAttachments(request.requestId, q, listOf(attachment("late")))
        gate.complete(CoreActionResult.Accepted)
        assertEquals(8, controller.questionAttachments(request.requestId, q).size)
    }
    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun submissionsKeepAttachmentsKeyedByQuestionAndRejectMissingRequiredAnswers() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val snapshot = base.observeThread("thread-m3b").value!!
        val request = PendingUserInput("req", listOf(
            UserInputQuestion("q1", "", "First", emptyList()),
            UserInputQuestion("q2", "", "Second", emptyList()),
        ))
        val flow = kotlinx.coroutines.flow.MutableStateFlow<ThreadDetailSnapshot?>(snapshot.copy(pendingUserInputs = listOf(request)))
        val calls = mutableListOf<Map<String, List<ComposerAttachment>>>()
        val client = object : GoatCoreClient by base {
            override fun observeThread(threadId: String) = flow
            override suspend fun submitUserInputWithAttachments(threadId: String, requestId: String, answers: Map<String, List<String>>, attachmentsByQuestionId: Map<String, List<ComposerAttachment>>): CoreActionResult {
                calls += attachmentsByQuestionId
                return CoreActionResult.Accepted
            }
        }
        val controller = ThreadFeedController("thread-m3b", client, backgroundScope)
        val first = attachment("first")
        val second = attachment("second")
        controller.addQuestionAttachments("req", "q1", listOf(first))
        controller.submitUserInput()
        assertTrue(calls.isEmpty())
        controller.addQuestionAttachments("req", "q2", listOf(second))
        controller.submitUserInput()
        assertEquals(mapOf("q1" to listOf(first), "q2" to listOf(second)), calls.single())
        assertTrue(controller.questionAttachments("req", "q1").isEmpty())
        assertTrue(controller.questionAttachments("req", "q2").isEmpty())
    }

    @Test
    fun unboundClientAcceptsAttachmentsOnlyValidationBeforeReturningUnavailable() = runTest {
        val unbound = si.goat.mobile.core.rpc.UnboundGoatCoreClient()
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
