package si.goat.mobile.parity4

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.TestScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.voiceinput.VoiceDraftBinding
import si.goat.mobile.features.voiceinput.VoiceDraftSnapshot
import si.goat.mobile.features.voiceinput.VoiceErrorAction
import si.goat.mobile.features.voiceinput.VoiceInputMessages
import si.goat.mobile.features.voiceinput.VoiceInputState
import si.goat.mobile.features.voiceinput.VoiceInputViewModel
import si.goat.mobile.features.voiceinput.VoiceLocation
import si.goat.mobile.features.voiceinput.VoicePermission
import si.goat.mobile.features.voiceinput.VoicePhase
import si.goat.mobile.features.voiceinput.VoiceTranscriber
import si.goat.mobile.features.voiceinput.VoiceTranscriptionException
import si.goat.mobile.features.voiceinput.defaultVoiceTranscriber
import si.goat.mobile.features.voiceinput.resolveVoiceInputAvailability
import si.goat.mobile.features.voiceinput.voicePresentation

@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FParity4N5204Test {

    private class FakeTranscriber(
        var transcript: String = "world",
        var permission: VoicePermission = VoicePermission(granted = true, canAskAgain = true),
        var prepareGate: CompletableDeferred<Unit>? = null,
        var transcribeGate: CompletableDeferred<Unit>? = null,
        var transcribeError: Throwable? = null,
        var stopResult: String? = "rec://1",
    ) : VoiceTranscriber {
        val released = mutableListOf<String?>()
        var stopCount = 0

        override suspend fun requestPermission(): VoicePermission = permission
        override suspend fun prepare(locale: String) {
            prepareGate?.await()
        }
        override suspend fun record(forDurationSeconds: Int) = Unit
        override suspend fun stop(): String? {
            stopCount += 1
            return stopResult
        }
        override suspend fun transcribe(uri: String, locale: String): String {
            transcribeGate?.await()
            transcribeError?.let { throw it }
            return transcript
        }
        override fun release(uri: String?) {
            released += uri
        }
    }

    private class MutableDraft(
        var text: String,
        var caret: Int = text.length,
        var revision: Long = 1L,
        val ownerKey: String = "thread-1",
    ) : VoiceDraftBinding {
        val commits = mutableListOf<Pair<String, Int>>()

        override fun capture(): VoiceDraftSnapshot = VoiceDraftSnapshot(
            ownerKey = ownerKey,
            text = text,
            selectionStart = caret,
            selectionEnd = caret,
            revision = revision,
        )

        override fun commit(text: String, caret: Int) {
            commits += text to caret
            this.text = text
            this.caret = caret
            this.revision += 1L
        }
    }

    private fun testScope(): TestScope = TestScope(UnconfinedTestDispatcher())

    @Test
    fun n5_204_availabilityGateHidesMicWithoutTranscriberOrWhenAnotherSessionActive() {
        assertEquals(null, defaultVoiceTranscriber())
        assertFalse(resolveVoiceInputAvailability(hasTranscriber = false, otherSessionActive = false))
        assertFalse(resolveVoiceInputAvailability(hasTranscriber = true, otherSessionActive = true))
        assertTrue(resolveVoiceInputAvailability(hasTranscriber = true, otherSessionActive = false))

        val unavailableVm = VoiceInputViewModel(
            transcriber = defaultVoiceTranscriber(),
            draft = MutableDraft("Hello"),
            teardownScope = testScope(),
        )
        assertFalse(unavailableVm.isAvailable)

        val idleHidden = voicePresentation(VoiceInputState(), isAvailable = false)
        assertFalse(idleHidden.showMic)
        assertTrue(idleHidden.showSend)
        assertFalse(idleHidden.showStopAndSend)

        val errorHidden = voicePresentation(
            VoiceInputState(phase = VoicePhase.ERROR, error = VoiceInputMessages.NOT_AVAILABLE),
            isAvailable = false,
        )
        assertFalse(errorHidden.showMic)

        val first = VoiceInputViewModel(
            transcriber = FakeTranscriber(),
            draft = MutableDraft("One", ownerKey = "thread-1"),
            teardownScope = testScope(),
        )
        val second = VoiceInputViewModel(
            transcriber = FakeTranscriber(),
            draft = MutableDraft("Two", ownerKey = "thread-2"),
            teardownScope = testScope(),
        )
        try {
            assertTrue(first.isAvailable)
            assertTrue(second.isAvailable)
            first.start()
            assertEquals(VoicePhase.RECORDING, first.state.value.phase)
            assertTrue(first.isAvailable)
            assertFalse(second.isAvailable)
            first.cancel()
            assertTrue(second.isAvailable)
        } finally {
            first.cancel()
            second.cancel()
        }
    }

    @Test
    fun n5_204_recordingPresentationShowsStopAndSendOnlyDuringRecordingWhenEnabled() {
        val recording = voicePresentation(
            state = VoiceInputState(phase = VoicePhase.RECORDING, elapsedSeconds = 4.0, location = VoiceLocation.ThisDevice),
            isAvailable = true,
            canStopAndSend = true,
        )
        assertTrue(recording.showStopAndSend)
        assertTrue(recording.showConfirm)
        assertTrue(recording.confirmEnabled)
        assertFalse(recording.showSend)

        val recordingNoSend = voicePresentation(
            state = VoiceInputState(phase = VoicePhase.RECORDING, elapsedSeconds = 4.0),
            isAvailable = true,
            canStopAndSend = false,
        )
        assertFalse(recordingNoSend.showStopAndSend)

        assertFalse(voicePresentation(VoiceInputState(phase = VoicePhase.IDLE), canStopAndSend = true).showStopAndSend)
        assertFalse(voicePresentation(VoiceInputState(phase = VoicePhase.PREPARING), canStopAndSend = true).showStopAndSend)
        assertFalse(voicePresentation(VoiceInputState(phase = VoicePhase.TRANSCRIBING), canStopAndSend = true).showStopAndSend)
        assertFalse(
            voicePresentation(
                VoiceInputState(phase = VoicePhase.ERROR, error = VoiceInputMessages.NO_SPEECH),
                canStopAndSend = true,
            ).showStopAndSend,
        )
    }

    @Test
    fun n5_204_stopAndSendCommitsTranscriptThenInvokesSendWhenIdle() {
        val draft = MutableDraft("Hello")
        val transcriber = FakeTranscriber(transcript = "world")
        val sentDrafts = mutableListOf<String>()
        var phaseAtSend: VoicePhase? = null
        var blocksAtSend: Boolean? = null
        val vm = VoiceInputViewModel(
            transcriber = transcriber,
            draft = draft,
            locale = "en",
            teardownScope = testScope(),
        )
        try {
            vm.start()
            assertEquals(VoicePhase.RECORDING, vm.state.value.phase)

            vm.stopAndSend {
                phaseAtSend = vm.state.value.phase
                blocksAtSend = vm.state.value.blocksSubmission
                sentDrafts += draft.text
            }

            assertEquals(listOf("Hello world" to 11), draft.commits)
            assertEquals(listOf("Hello world"), sentDrafts)
            assertEquals(VoicePhase.IDLE, phaseAtSend)
            assertEquals(false, blocksAtSend)
            assertEquals(VoicePhase.IDLE, vm.state.value.phase)
            assertEquals(listOf("rec://1"), transcriber.released)
        } finally {
            vm.cancel()
        }
    }

    @Test
    fun n5_204_stopAndSendFromEmptyDraftUsesConstructorOnSend() {
        val draft = MutableDraft("")
        val transcriber = FakeTranscriber(transcript = "Ship it")
        val sent = mutableListOf<String>()
        val vm = VoiceInputViewModel(
            transcriber = transcriber,
            draft = draft,
            locale = "en",
            teardownScope = testScope(),
            onSend = { sent += draft.text },
        )
        try {
            vm.start()
            vm.stopAndSend()
            assertEquals(listOf("Ship it"), sent)
            assertEquals(VoicePhase.IDLE, vm.state.value.phase)
        } finally {
            vm.cancel()
        }
    }

    @Test
    fun n5_204_stopAndCommitNeverSendsAndStopAndSendIgnoredOutsideRecording() {
        val draft = MutableDraft("Hello")
        val transcriber = FakeTranscriber(transcript = "world")
        var sends = 0
        val vm = VoiceInputViewModel(
            transcriber = transcriber,
            draft = draft,
            locale = "en",
            teardownScope = testScope(),
            onSend = { sends += 1 },
        )
        try {
            // IDLE: stopAndSend is a no-op
            vm.stopAndSend()
            assertEquals(VoicePhase.IDLE, vm.state.value.phase)
            assertEquals(0, sends)

            // PREPARING: stopAndSend is a no-op
            transcriber.prepareGate = CompletableDeferred()
            vm.start()
            assertEquals(VoicePhase.PREPARING, vm.state.value.phase)
            vm.stopAndSend()
            assertEquals(VoicePhase.PREPARING, vm.state.value.phase)
            assertEquals(0, sends)
            transcriber.prepareGate!!.complete(Unit)
            assertEquals(VoicePhase.RECORDING, vm.state.value.phase)

            // Normal stopAndCommit edits draft without sending
            vm.stopAndCommit()
            assertEquals("Hello world", draft.text)
            assertEquals(VoicePhase.IDLE, vm.state.value.phase)
            assertEquals(0, sends)
        } finally {
            vm.cancel()
        }
    }

    @Test
    fun n5_204_stopAndSendAbortsSendOnEmptyStaleFailureCancelOrBlur() {
        // 1. Empty transcript -> NO_SPEECH, no send
        val emptyDraft = MutableDraft("Hello")
        val emptyTranscriber = FakeTranscriber(transcript = "   ")
        var emptySends = 0
        val emptyVm = VoiceInputViewModel(emptyTranscriber, emptyDraft, "en", teardownScope = testScope())
        try {
            emptyVm.start()
            emptyVm.stopAndSend { emptySends += 1 }
            assertEquals(VoicePhase.ERROR, emptyVm.state.value.phase)
            assertEquals(VoiceInputMessages.NO_SPEECH, emptyVm.state.value.error)
            assertEquals(VoiceErrorAction.RETRY, emptyVm.state.value.errorAction)
            assertEquals(0, emptySends)
            // Ensure failed stopAndSend does not leak into a subsequent stopAndCommit
            emptyTranscriber.transcript = "again"
            emptyVm.start()
            emptyVm.stopAndCommit()
            assertEquals("Hello again", emptyDraft.text)
            assertEquals(0, emptySends)
        } finally {
            emptyVm.cancel()
        }

        // 2. Stale draft -> STALE, no commit, no send
        val staleDraft = MutableDraft("Hello")
        val staleVm = VoiceInputViewModel(FakeTranscriber(transcript = "world"), staleDraft, "en", teardownScope = testScope())
        var staleSends = 0
        try {
            staleVm.start()
            staleDraft.text = "Edited"
            staleDraft.revision += 1
            staleVm.stopAndSend { staleSends += 1 }
            assertEquals(VoicePhase.ERROR, staleVm.state.value.phase)
            assertEquals(VoiceInputMessages.STALE, staleVm.state.value.error)
            assertTrue(staleDraft.commits.isEmpty())
            assertEquals(0, staleSends)
        } finally {
            staleVm.cancel()
        }

        // 3. Transcribe failure -> TRANSCRIBE_FAILED, no send
        val failDraft = MutableDraft("Hello")
        val failTranscriber = FakeTranscriber(transcribeError = VoiceTranscriptionException("boom"))
        val failVm = VoiceInputViewModel(failTranscriber, failDraft, "en", teardownScope = testScope())
        var failSends = 0
        try {
            failVm.start()
            failVm.stopAndSend { failSends += 1 }
            assertEquals(VoicePhase.ERROR, failVm.state.value.phase)
            assertEquals(VoiceInputMessages.TRANSCRIBE_FAILED, failVm.state.value.error)
            assertEquals(0, failSends)
        } finally {
            failVm.cancel()
        }

        // 4. Cancel while transcribing -> IDLE, no commit, no send
        val cancelDraft = MutableDraft("Hello")
        val cancelGate = CompletableDeferred<Unit>()
        val cancelVm = VoiceInputViewModel(
            FakeTranscriber(transcript = "world", transcribeGate = cancelGate),
            cancelDraft,
            "en",
            teardownScope = testScope(),
        )
        var cancelSends = 0
        try {
            cancelVm.start()
            cancelVm.stopAndSend { cancelSends += 1 }
            assertEquals(VoicePhase.TRANSCRIBING, cancelVm.state.value.phase)
            cancelVm.cancel()
            cancelGate.complete(Unit)
            assertEquals(VoicePhase.IDLE, cancelVm.state.value.phase)
            assertTrue(cancelDraft.commits.isEmpty())
            assertEquals(0, cancelSends)
        } finally {
            cancelVm.cancel()
        }

        // 5. Composer blur while transcribing -> commits transcript to draft, does NOT auto-send
        // (RN useVoiceInputController.ts:48, 107)
        val blurDraft = MutableDraft("Hello")
        val blurGate = CompletableDeferred<Unit>()
        val blurVm = VoiceInputViewModel(
            FakeTranscriber(transcript = "world", transcribeGate = blurGate),
            blurDraft,
            "en",
            teardownScope = testScope(),
        )
        var blurSends = 0
        try {
            blurVm.start()
            blurVm.stopAndSend { blurSends += 1 }
            assertEquals(VoicePhase.TRANSCRIBING, blurVm.state.value.phase)
            blurVm.setOwnerFocused(false)
            blurGate.complete(Unit)
            assertEquals(listOf("Hello world" to 11), blurDraft.commits)
            assertEquals(VoicePhase.IDLE, blurVm.state.value.phase)
            assertEquals(0, blurSends)
        } finally {
            blurVm.cancel()
        }
    }
}
