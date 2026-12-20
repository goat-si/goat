package si.goat.mobile.wave11fmount

import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.assertNotEquals
import org.junit.Test
import si.goat.mobile.features.voice.VoiceTranscriptCommit
import si.goat.mobile.features.voice.resolveVoiceTranscriptCommit
import si.goat.mobile.features.liveview.overlay.Wave11FStoreVoiceDraftBinding
import si.goat.mobile.features.voice.edgePillBottomOffset
import si.goat.mobile.features.liveview.overlay.wave11fDictationOwnerKey
import si.goat.mobile.features.liveview.overlay.wave11fNavigationFocused
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatStackEntry
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.threads.detail.ThreadDraftStore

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

    /** Parity pass 11 N12-203: RN useIsFocused, so a sheet or a pushed page over the thread shows the edge pill. */
    @Test
    fun dictationIsFocusedOnlyWhenNothingCoversTheThread() {
        val thread = GoatStackEntry(1, GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env", "t1"))))
        val sheet = GoatStackEntry(2, GoatRoute.Settings)
        // The thread as a stack entry (phones): focused only on top.
        assertTrue(wave11fNavigationFocused(listOf(thread), thread.key))
        assertFalse(wave11fNavigationFocused(listOf(thread, sheet), thread.key))
        // The thread in the home pane (tablets): focused only while nothing is pushed over it.
        assertTrue(wave11fNavigationFocused(emptyList(), null))
        assertFalse(wave11fNavigationFocused(listOf(sheet), null))
    }

    /** Parity pass 11 N12-202: RN EdgeDictationPill.tsx:68-71, max(inset, 16) + 16 + fabSize + 12 on every screen. */
    @Test
    fun edgePillSitsAtRnOffset() {
        assertEquals(100.dp, edgePillBottomOffset(0.dp))
        assertEquals(132.dp, edgePillBottomOffset(48.dp))
    }
}
