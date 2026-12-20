package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.detail.ThreadConnectionPhase
import si.goat.mobile.features.threads.detail.ThreadContentPresentation
import si.goat.mobile.features.threads.detail.ThreadSyncStatus
import si.goat.mobile.features.threads.detail.canRetryThreadContentPresentation
import si.goat.mobile.features.threads.detail.projectThreadContentPresentation
import si.goat.mobile.features.threads.detail.threadSyncStatusLabel

class ThreadContentPresentationTest {
    @Test fun cachedDetailWinsEvenWhenDisconnectedOrDeleted() {
        val state = projectThreadContentPresentation(true, "error", true, ThreadConnectionPhase.DISCONNECTED)
        assertEquals(ThreadContentPresentation.Ready, state)
        assertFalse(canRetryThreadContentPresentation(state))
        assertEquals("Syncing messages…", threadSyncStatusLabel(ThreadSyncStatus.CACHED, state))
    }

    @Test fun deletedThreadCannotRetry() {
        val state = projectThreadContentPresentation(false, "error", true, ThreadConnectionPhase.CONNECTED)
        assertEquals(ThreadContentPresentation.Unavailable("Thread unavailable", "This thread was deleted or is no longer available."), state)
        assertFalse(canRetryThreadContentPresentation(state))
    }

    @Test fun errorAndUncachedStatesOfferRetry() {
        val error = projectThreadContentPresentation(false, "Request timed out", false, ThreadConnectionPhase.CONNECTED)
        assertEquals(ThreadContentPresentation.Unavailable("Could not load conversation", "Request timed out"), error)
        assertTrue(canRetryThreadContentPresentation(error))
        val uncached = projectThreadContentPresentation(false, null, false, ThreadConnectionPhase.DISCONNECTED)
        assertEquals(ThreadContentPresentation.Unavailable("Messages not cached", "Reconnect this environment to load the conversation."), uncached)
        assertTrue(canRetryThreadContentPresentation(uncached))
    }

    @Test fun connectingStatesLoadAndStatusReflectsPresentation() {
        for (phase in listOf(ThreadConnectionPhase.CONNECTED, ThreadConnectionPhase.CONNECTING, ThreadConnectionPhase.RECONNECTING)) {
            val state = projectThreadContentPresentation(false, null, false, phase)
            assertEquals(ThreadContentPresentation.Loading, state)
            assertFalse(canRetryThreadContentPresentation(state))
            assertEquals("Loading messages…", threadSyncStatusLabel(ThreadSyncStatus.SYNCHRONIZING, state))
            assertNull(threadSyncStatusLabel(ThreadSyncStatus.READY, state))
        }
    }
}
