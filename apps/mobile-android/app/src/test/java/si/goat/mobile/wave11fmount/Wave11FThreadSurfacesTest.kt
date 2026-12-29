package si.goat.mobile.wave11fmount

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.voice.VoiceTranscriptCommit
import si.goat.mobile.features.voice.resolveVoiceTranscriptCommit
import si.goat.mobile.features.liveview.overlay.Wave11FVoiceDraftBinding

/** The revisions of a voice draft (N5-201). */
class Wave11FThreadSurfacesTest {

    // --- Voice draft binding and surfaces state ---

    @Test
    fun voiceDraftBindingTracksRevisionsAndCommitsIntoDraftCallback() {
        var draft = "Hello"
        val binding = Wave11FVoiceDraftBinding("thread:thread-m3b")
        binding.sync(draft) { draft = it }

        val captured = binding.capture()
        // Re-syncing identical text must not invalidate an in-flight dictation revision.
        binding.sync("Hello") { draft = it }
        val commit = resolveVoiceTranscriptCommit(
            captured = captured,
            current = binding.capture(),
            transcript = "world",
            locale = "en-US",
        )
        assertTrue(commit is VoiceTranscriptCommit.Committed)
        val committed = commit as VoiceTranscriptCommit.Committed
        binding.commit(committed.text, committed.caret)
        assertEquals("Hello world", draft)

        // Editing draft externally while recording marks capture stale.
        val capturedBeforeEdit = binding.capture()
        binding.sync("Hello world edited") { draft = it }
        val stale = resolveVoiceTranscriptCommit(
            captured = capturedBeforeEdit,
            current = binding.capture(),
            transcript = "late",
            locale = "en-US",
        )
        assertEquals(VoiceTranscriptCommit.Stale, stale)
    }
}
