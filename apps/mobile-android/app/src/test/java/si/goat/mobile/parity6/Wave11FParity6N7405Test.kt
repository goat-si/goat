package si.goat.mobile.parity6

import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.R
import si.goat.mobile.features.voiceinput.EdgeDictationTrailingAction
import si.goat.mobile.features.voiceinput.GlobalVoiceInputRegistry
import si.goat.mobile.features.voiceinput.VoiceComposerController
import si.goat.mobile.features.voiceinput.VoiceDraftBinding
import si.goat.mobile.features.voiceinput.VoiceDraftSnapshot
import si.goat.mobile.features.voiceinput.VoiceErrorAction
import si.goat.mobile.features.voiceinput.VoiceInputMessages
import si.goat.mobile.features.voiceinput.VoiceLocation
import si.goat.mobile.features.voiceinput.VoicePermission
import si.goat.mobile.features.voiceinput.VoicePhase
import si.goat.mobile.features.voiceinput.VoiceTranscriber
import si.goat.mobile.features.voiceinput.edgeDictationPillPresentation
import si.goat.mobile.features.wave11f.Wave11FText

@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FParity6N7405Test {

    private class FakeTranscriber(
        var transcript: String = "from pill",
        var permission: VoicePermission = VoicePermission(granted = true, canAskAgain = true),
        var prepareGate: CompletableDeferred<Unit>? = null,
        var transcribeGate: CompletableDeferred<Unit>? = null,
        var recordError: Throwable? = null,
    ) : VoiceTranscriber {
        val released = mutableListOf<String?>()
        var recordCount = 0
        var stopCount = 0

        override suspend fun requestPermission(): VoicePermission = permission

        override suspend fun prepare(locale: String) {
            prepareGate?.await()
        }

        override suspend fun record(forDurationSeconds: Int) {
            recordError?.let { throw it }
            recordCount += 1
        }

        override suspend fun stop(): String? {
            stopCount += 1
            return "rec://hosted-$stopCount"
        }

        override suspend fun transcribe(uri: String, locale: String): String {
            transcribeGate?.await()
            return transcript
        }

        override fun release(uri: String?) {
            released += uri
        }
    }

    private class MutableDraft(
        var text: String = "Hello",
        var caret: Int = text.length,
        var revision: Long = 1L,
        val ownerKey: String = "thread:42",
        var available: Boolean = true,
    ) : VoiceDraftBinding {
        val commits = mutableListOf<Pair<String, Int>>()

        override fun capture(): VoiceDraftSnapshot? {
            if (!available) return null
            return VoiceDraftSnapshot(
                ownerKey = ownerKey,
                text = text,
                selectionStart = caret,
                selectionEnd = caret,
                revision = revision,
            )
        }

        override fun commit(text: String, caret: Int) {
            commits += text to caret
            this.text = text
            this.caret = caret
            this.revision += 1L
        }
    }

    private fun testScope(): TestScope = TestScope(UnconfinedTestDispatcher())

    private fun repoRoot(): File {
        return generateSequence(File(".").canonicalFile) { it.parentFile }
            .firstOrNull { File(it, "docs/design/devlog/2026-12-19-wave11f-android-parity4.md").isFile }
            ?: error("Repo root not found from ${File(".").absolutePath}")
    }

    @Test
    fun n7_405_leavingThreadKeepsRecordingAndEdgePillFinishesIntoRegisteredDraft() {
        val registry = GlobalVoiceInputRegistry(teardownScope = testScope())
        val transcriber = FakeTranscriber(transcript = "shipped")
        val draft42 = MutableDraft("Hello", ownerKey = "thread:42")
        val draft99 = MutableDraft("Other", ownerKey = "thread:99")
        var sends42 = 0

        val composer42 = VoiceComposerController(
            ownerKey = "thread:42",
            draft = draft42,
            transcriber = transcriber,
            locale = "en",
            location = VoiceLocation.ThisDevice,
            onSend = { sends42 += 1 },
            label = "Fix auth flow",
            registry = registry,
        )
        val composer99 = VoiceComposerController(
            ownerKey = "thread:99",
            draft = draft99,
            transcriber = FakeTranscriber(transcript = "other"),
            locale = "en",
            label = "Other thread",
            registry = registry,
        )

        try {
            composer42.attach(focused = true)
            composer42.start()

            assertEquals(VoicePhase.RECORDING, composer42.state.value.phase)
            assertEquals("thread:42", registry.snapshot.value.ownerKey)
            assertFalse(registry.snapshot.value.isEdgePillVisible)

            // User leaves thread 42 while its hoisted draft binding stays registered.
            composer42.detach(unregisterDraft = false)

            assertEquals(0, transcriber.stopCount)
            assertEquals(VoicePhase.RECORDING, registry.snapshot.value.state.phase)
            assertTrue(registry.snapshot.value.isEdgePillVisible)
            val pill = edgeDictationPillPresentation(registry.snapshot.value)
            assertTrue(pill.visible)
            assertEquals(Wave11FText.Raw("Fix auth flow"), pill.label)
            assertEquals(EdgeDictationTrailingAction.Finish, pill.trailingAction)

            // Opening another thread sees IDLE, unavailable mic, and cannot clobber thread 42.
            composer99.attach(focused = true)
            assertEquals(VoicePhase.IDLE, composer99.state.value.phase)
            assertFalse(composer99.isAvailable)
            composer99.start()
            composer99.stopAndCommit()
            composer99.cancel()
            assertEquals(0, transcriber.stopCount)
            assertEquals("thread:42", registry.snapshot.value.ownerKey)
            assertEquals(VoicePhase.RECORDING, registry.snapshot.value.state.phase)
            assertTrue(registry.snapshot.value.isEdgePillVisible)

            // Finishing from the global edge pill commits into thread 42's registered draft without sending.
            registry.stopActive()

            assertEquals(1, transcriber.stopCount)
            assertEquals(listOf("Hello shipped" to 13), draft42.commits)
            assertTrue(draft99.commits.isEmpty())
            assertEquals(0, sends42)
            assertEquals(VoicePhase.IDLE, registry.snapshot.value.state.phase)
            assertFalse(registry.snapshot.value.isEdgePillVisible)
            assertTrue(composer99.isAvailable)
            assertEquals(listOf("rec://hosted-1"), transcriber.released)
        } finally {
            registry.dispose()
        }
    }

    @Test
    fun n7_405_goneComposerUnregisteredDraftStaysRecordingAndFollowsRnStaleAndRetryBehavior() {
        val registry = GlobalVoiceInputRegistry(teardownScope = testScope())
        val transcriber = FakeTranscriber(transcript = "spoken text")
        val goneDraft = MutableDraft("Original", ownerKey = "thread:gone")

        val composer = VoiceComposerController(
            ownerKey = "thread:gone",
            draft = goneDraft,
            transcriber = transcriber,
            locale = "en",
            label = "Ephemeral task",
            registry = registry,
        )

        try {
            composer.attach(focused = true)
            composer.start()
            assertEquals(VoicePhase.RECORDING, registry.snapshot.value.state.phase)
            assertEquals(1, transcriber.recordCount)

            // Composer leaves and unregisters its draft binding (gone composer).
            composer.detach(unregisterDraft = true)

            // Leaving does NOT stop recording; edge pill stays visible and active.
            assertEquals(0, transcriber.stopCount)
            assertEquals(VoicePhase.RECORDING, registry.snapshot.value.state.phase)
            assertTrue(registry.snapshot.value.isEdgePillVisible)

            // Finishing while the composer's draft binding is gone matches RN controller.ts:418-430:
            // resolveTranscriptCommit(..., null, ...) -> Stale error, no commit, recording released.
            registry.stopActive()
            assertEquals(1, transcriber.stopCount)
            assertTrue(goneDraft.commits.isEmpty())
            assertEquals(VoicePhase.ERROR, registry.snapshot.value.state.phase)
            assertEquals(VoiceInputMessages.STALE, registry.snapshot.value.state.error)
            assertEquals(VoiceErrorAction.RETRY, registry.snapshot.value.state.errorAction)
            assertEquals(listOf("rec://hosted-1"), transcriber.released)
            assertTrue(registry.snapshot.value.isEdgePillVisible)
            assertEquals(
                EdgeDictationTrailingAction.Retry,
                edgeDictationPillPresentation(registry.snapshot.value).trailingAction,
            )

            // Retrying from the pill while the composer is still gone matches RN controller.ts:216-220:
            // readDraft() == null -> DRAFT_UNAVAILABLE error, recorder is not restarted.
            registry.retryActive()
            assertEquals(1, transcriber.recordCount)
            assertEquals(VoicePhase.ERROR, registry.snapshot.value.state.phase)
            assertEquals(VoiceInputMessages.DRAFT_UNAVAILABLE, registry.snapshot.value.state.error)
            assertEquals(VoiceErrorAction.RETRY, registry.snapshot.value.state.errorAction)
            assertTrue(registry.snapshot.value.isEdgePillVisible)

            // Dismissing from the pill clears the error and hides the pill.
            registry.cancelActive()
            assertEquals(VoicePhase.IDLE, registry.snapshot.value.state.phase)
            assertFalse(registry.snapshot.value.isEdgePillVisible)
        } finally {
            registry.dispose()
        }
    }

    @Test
    fun n7_405_edgePillCanCancelAndRetryOffScreenSession() {
        val registry = GlobalVoiceInputRegistry(teardownScope = testScope())
        val transcriber = FakeTranscriber(transcript = "retried text")
        val draft = MutableDraft("Prompt", ownerKey = "thread:7")

        val composer = VoiceComposerController(
            ownerKey = "thread:7",
            draft = draft,
            transcriber = transcriber,
            locale = "en",
            location = VoiceLocation.Remote("Mac Studio"),
            label = "Build fix",
            registry = registry,
        )

        try {
            composer.attach(focused = true)
            composer.start()
            composer.detach(unregisterDraft = false)

            // Meter and elapsed updates propagate to the edge pill while off screen.
            composer.onElapsed(65.0)
            composer.onMeter(-18.0)
            val snap = registry.snapshot.value
            assertEquals(65.0, snap.state.elapsedSeconds, 0.0)
            assertTrue(snap.state.level > 0.0)
            assertEquals(
                Wave11FText.Res(R.string.w11f_voice_recording_time, "1:05"),
                edgeDictationPillPresentation(snap).status,
            )

            // Cancel from the pill stops & releases recorder without committing.
            registry.cancelActive()
            assertEquals(1, transcriber.stopCount)
            assertTrue(draft.commits.isEmpty())
            assertEquals(VoicePhase.IDLE, registry.snapshot.value.state.phase)
            assertFalse(registry.snapshot.value.isEdgePillVisible)

            // Retryable error off screen -> retry from pill restarts and finishes into draft.
            transcriber.recordError = IllegalStateException("mic busy")
            composer.attach(focused = true)
            composer.start()
            composer.detach(unregisterDraft = false)
            assertEquals(VoicePhase.ERROR, registry.snapshot.value.state.phase)
            assertEquals(
                EdgeDictationTrailingAction.Retry,
                edgeDictationPillPresentation(registry.snapshot.value).trailingAction,
            )

            transcriber.recordError = null
            registry.retryActive()
            assertEquals(VoicePhase.RECORDING, registry.snapshot.value.state.phase)
            assertTrue(registry.snapshot.value.isEdgePillVisible)

            registry.stopActive()
            assertEquals(listOf("Prompt retried text" to 19), draft.commits)
            assertEquals(VoicePhase.IDLE, registry.snapshot.value.state.phase)
            assertFalse(registry.snapshot.value.isEdgePillVisible)
        } finally {
            registry.dispose()
        }
    }

    @Test
    fun n7_405_returningToOwningThreadReattachesViewAndSupportsStopAndSend() {
        val registry = GlobalVoiceInputRegistry(teardownScope = testScope())
        val transcriber = FakeTranscriber(transcript = "back on screen")
        val initialDraft = MutableDraft("Draft", revision = 3L, ownerKey = "thread:42")
        val returnedDraft = MutableDraft("Draft", revision = 3L, ownerKey = "thread:42")
        val sentPayloads = mutableListOf<String>()

        val firstView = VoiceComposerController(
            ownerKey = "thread:42",
            draft = initialDraft,
            transcriber = transcriber,
            locale = "en",
            label = "Thread 42",
            registry = registry,
        )

        try {
            firstView.attach(focused = true)
            firstView.start()
            firstView.detach(unregisterDraft = true)
            assertTrue(registry.snapshot.value.isEdgePillVisible)
            assertEquals(VoicePhase.RECORDING, registry.snapshot.value.state.phase)

            // Returning to thread 42 creates a fresh composer view backed by the same registry.
            val returnedView = VoiceComposerController(
                ownerKey = "thread:42",
                draft = returnedDraft,
                transcriber = transcriber,
                locale = "en",
                onSend = { sentPayloads += returnedDraft.text },
                label = "Thread 42",
                registry = registry,
            )
            returnedView.attach(focused = true)

            assertFalse(registry.snapshot.value.isEdgePillVisible)
            assertEquals(VoicePhase.RECORDING, returnedView.state.value.phase)
            assertTrue(returnedView.isAvailable)

            returnedView.stopAndSend()
            assertTrue(initialDraft.commits.isEmpty())
            assertEquals(listOf("Draft back on screen" to 20), returnedDraft.commits)
            assertEquals(listOf("Draft back on screen"), sentPayloads)
            assertEquals(VoicePhase.IDLE, returnedView.state.value.phase)

            // Leaving while transcribing after Stop and send commits draft but cancels auto-send
            // (RN useVoiceInputController.ts:48, 107).
            val gate = CompletableDeferred<Unit>()
            transcriber.transcribeGate = gate
            transcriber.transcript = "late"
            returnedView.start()
            returnedView.stopAndSend()
            assertEquals(VoicePhase.TRANSCRIBING, returnedView.state.value.phase)
            returnedView.detach(unregisterDraft = false)
            gate.complete(Unit)

            assertEquals("Draft back on screen late", returnedDraft.text)
            assertEquals(listOf("Draft back on screen"), sentPayloads)
            assertEquals(VoicePhase.IDLE, registry.snapshot.value.state.phase)
        } finally {
            registry.dispose()
        }
    }

    @Test
    fun n7_405_appBackgroundInterruptsAndRootDisposeStopsHostedSession() {
        val registry = GlobalVoiceInputRegistry(teardownScope = testScope())
        val transcriber = FakeTranscriber(transcript = "ignored")
        val draft = MutableDraft("Note", ownerKey = "thread:bg")
        val composer = VoiceComposerController(
            ownerKey = "thread:bg",
            draft = draft,
            transcriber = transcriber,
            locale = "en",
            registry = registry,
        )

        try {
            composer.attach(focused = true)
            composer.start()
            composer.detach(unregisterDraft = false)
            assertEquals(0, transcriber.stopCount)

            // App background via root GlobalVoiceInputControl interrupts recording.
            registry.onAppBackground()
            assertEquals(1, transcriber.stopCount)
            assertEquals(VoicePhase.ERROR, registry.snapshot.value.state.phase)
            assertEquals(VoiceInputMessages.INTERRUPTED, registry.snapshot.value.state.error)

            // Retry from pill restarts, then root dispose stops and releases recorder.
            registry.retryActive()
            assertEquals(VoicePhase.RECORDING, registry.snapshot.value.state.phase)
            registry.dispose()
            assertEquals(2, transcriber.stopCount)
            assertEquals(VoicePhase.IDLE, registry.snapshot.value.state.phase)
            assertFalse(registry.snapshot.value.isEdgePillVisible)
        } finally {
            registry.dispose()
        }
    }

    @Test
    fun n7_405_anotherComposerCanStartAfterErrorAndTakesOverCleanly() {
        val registry = GlobalVoiceInputRegistry(teardownScope = testScope())
        val firstTranscriber = FakeTranscriber(recordError = IllegalStateException("mic busy"))
        val secondTranscriber = FakeTranscriber(transcript = "from second")
        val firstDraft = MutableDraft("One", ownerKey = "thread:1")
        val secondDraft = MutableDraft("Two", ownerKey = "thread:2")

        val first = VoiceComposerController(
            ownerKey = "thread:1",
            draft = firstDraft,
            transcriber = firstTranscriber,
            locale = "en",
            registry = registry,
        )
        val second = VoiceComposerController(
            ownerKey = "thread:2",
            draft = secondDraft,
            transcriber = secondTranscriber,
            locale = "en",
            registry = registry,
        )

        try {
            first.attach(focused = true)
            first.start()
            assertEquals(VoicePhase.ERROR, first.state.value.phase)
            first.detach(unregisterDraft = false)

            // In ERROR phase the session is not busy, so thread 2 can start (RN useVoiceInputController.ts:86-88).
            second.attach(focused = true)
            assertTrue(second.isAvailable)
            second.start()
            assertEquals(VoicePhase.RECORDING, second.state.value.phase)
            assertEquals(VoicePhase.IDLE, first.state.value.phase)
            assertEquals("thread:2", registry.snapshot.value.ownerKey)
            assertFalse(registry.isDraftRegistered("thread:1"))

            second.stopAndCommit()
            assertEquals(listOf("Two from second" to 15), secondDraft.commits)
            assertTrue(firstDraft.commits.isEmpty())
            assertEquals(VoicePhase.IDLE, registry.snapshot.value.state.phase)
        } finally {
            registry.dispose()
        }
    }

    @Test
    fun n7_405_mountTablePlacesAutomationBelowHeaderAndHoistsDictationOwnership() {
        val devlog = File(repoRoot(), "docs/design/devlog/2026-12-19-wave11f-android-parity4.md")
        assertTrue("Missing parity4 devlog", devlog.isFile)
        val lines = devlog.readLines()

        val dictationRow = lines.firstOrNull { it.startsWith("| Dictation in the composer") }
            ?: error("Missing dictation mount table row")
        assertFalse(
            "Dictation mount row must not construct a per-thread VoiceInputViewModel that stops on back",
            dictationRow.contains("viewModel(key = \"voice:\$threadId\")"),
        )
        assertTrue(
            "Dictation mount row must reference hoisted GlobalVoiceInputRegistry ownership",
            dictationRow.contains("GlobalVoiceInputRegistry"),
        )

        val automationRow = lines.firstOrNull { it.contains("RemoteBrowserAutomationStrip(") }
            ?: error("Missing RemoteBrowserAutomationStrip mount table row")
        assertFalse(
            "Automation strip mount row must not place it above ThreadComposerBar",
            automationRow.contains("above `ThreadComposerBar`"),
        )
        assertTrue(
            "Automation strip mount row must place it below the thread header and above the feed",
            automationRow.contains("ThreadDetailHeader") && automationRow.contains("above the feed"),
        )
    }
}
