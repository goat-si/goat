package si.goat.mobile.features.pullrequests.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.prs.thread.threadPullRequestsRef

/** N7-302 review: the split-pane PRs pill names the thread's machine, or is hidden when none is known. */
class ThreadPullRequestsRefTest {
    private fun snapshot(connection: CoreConnectionState, vararg threads: ThreadSummary) = WorkspaceSnapshot(
        connectionState = connection,
        activeEnvironmentName = null,
        accountInitial = "G",
        needsYouCount = 0,
        bots = emptyList(),
        threads = threads.toList(),
        inboxItems = emptyList(),
        librarySections = emptyList(),
    )

    private val connected = CoreConnectionState.Connected(environmentId = "host-mac-lan", environmentName = "Mac Studio", transportLabel = "LAN")
    private val listed = ThreadSummary(
        id = "t1",
        title = "Listed",
        projectName = "goat",
        environmentName = "cc-03",
        updatedRelativeLabel = "2m",
        environmentId = "host-cc03-ts",
    )

    @Test
    fun aListedThreadUsesItsOwnMachine() {
        assertEquals(GoatThreadRef("host-cc03-ts", "t1"), threadPullRequestsRef("t1", snapshot(connected, listed)))
    }

    @Test
    fun aThreadMissingFromTheListUsesTheConnectedMachineAsTheThreadScreenDoes() {
        assertEquals(GoatThreadRef("host-mac-lan", "inbox-only"), threadPullRequestsRef("inbox-only", snapshot(connected, listed)))
    }

    @Test
    fun withNoKnownMachineThereIsNoSheetToOpen() {
        assertNull(threadPullRequestsRef("inbox-only", snapshot(CoreConnectionState.Unbound("no hub"), listed)))
    }
}
