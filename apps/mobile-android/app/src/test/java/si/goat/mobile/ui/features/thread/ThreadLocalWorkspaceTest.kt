package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.detail.threadLocalWorkspaceAvailable

/** Pass 7 N8-304: "Open git controls" shows only for a thread with a local workspace (RN ThreadHeader.tsx:171-177). */
class ThreadLocalWorkspaceTest {
    private fun snapshot(local: Boolean) = ThreadDetailSnapshot(
        threadId = "t-1",
        title = "Thread",
        environmentName = "Mac",
        modelLabel = "Model",
        isStreaming = false,
        items = emptyList(),
        localWorkspaceAvailable = local,
    )

    @Test
    fun gitControlsFollowTheThreadsLocalWorkspace() {
        assertTrue(threadLocalWorkspaceAvailable(snapshot(local = true)))
        assertFalse(threadLocalWorkspaceAvailable(snapshot(local = false)))
        // Unknown until the thread loads, so the control does not flash in and out.
        assertFalse(threadLocalWorkspaceAvailable(null))
    }
}
