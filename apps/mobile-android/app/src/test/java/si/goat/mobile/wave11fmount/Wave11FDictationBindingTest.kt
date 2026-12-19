package si.goat.mobile.wave11fmount

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Test
import si.goat.mobile.features.voiceinput.VoiceTranscriptCommit
import si.goat.mobile.features.voiceinput.resolveVoiceTranscriptCommit
import si.goat.mobile.features.wave11f.Wave11FStoreVoiceDraftBinding
import si.goat.mobile.features.wave11f.wave11fDictationOwnerKey
import si.goat.mobile.ui.features.thread.ThreadDraftStore

/**
 * N5-201 review P1: the thread's dictation binds to the shell's draft store (RN composerDraftsAtom,
 * ThreadComposer.tsx:385-398), so a binding made again after the thread screen comes back keeps the same revision and
 * a transcript captured before leaving is never judged stale; the owner is scoped by environment and thread
 * (RN composerDraftKey).
 */
class Wave11FDictationBindingTest {
    @Test
    fun aNewBindingOverTheSameStoreKeepsTheDraftRevision() {
        val store = ThreadDraftStore()
        store.mutate("t1") { it.copy(draftText = "hello", draftRevision = 2L) }
        val key = wave11fDictationOwnerKey("env", "t1")
        val before = Wave11FStoreVoiceDraftBinding(key, "t1", store).capture()

        // The thread screen left and came back: a fresh binding over the same store.
        val after = Wave11FStoreVoiceDraftBinding(key, "t1", store)
        assertEquals(before, after.capture())
        assertEquals(
            VoiceTranscriptCommit.Committed("hello world", 11),
            resolveVoiceTranscriptCommit(before, after.capture(), "world", "en-US"),
        )

        after.commit("hello world", caret = 11)
        assertEquals("hello world", store.get("t1").draftText)
        assertEquals(3L, store.get("t1").draftRevision)
        // A typed edit after the capture still makes the transcript stale.
        assertEquals(VoiceTranscriptCommit.Stale, resolveVoiceTranscriptCommit(before, after.capture(), "world", "en-US"))
    }

    @Test
    fun ownerKeyIsScopedByEnvironmentAndThread() {
        assertNotEquals(wave11fDictationOwnerKey("a", "t1"), wave11fDictationOwnerKey("b", "t1"))
        assertEquals("thread:a:t1", wave11fDictationOwnerKey("a", "t1"))
    }
}
