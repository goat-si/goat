package si.goat.mobile.features.pullrequests.thread

import si.goat.mobile.features.pullrequests.previewClientWithOfflineMachine
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestStackMembership
import si.goat.mobile.features.prs.data.PullRequestState
import si.goat.mobile.features.prs.data.ThreadPullRequestLink
import si.goat.mobile.features.prs.data.ThreadPullRequestLinkSource
import si.goat.mobile.features.prs.data.ThreadPullRequestSnapshot
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.prs.thread.ThreadPullRequestsStateHolder
import si.goat.mobile.features.prs.thread.orderThreadPullRequestLines

@OptIn(ExperimentalCoroutinesApi::class)
class ThreadPullRequestsStateHolderTest {

    private val officeThread = GoatThreadRef("host-mac-lan", "thread-1")
    private val offlineThread = GoatThreadRef("host-cc03-ts", "thread-1")

    @Test
    fun loadsOrdersOpenFirstAndComputesHeaderCountsAndTerminology() = runTest(UnconfinedTestDispatcher()) {
        val client = previewClientWithOfflineMachine()
        val holder = ThreadPullRequestsStateHolder(officeThread, client, backgroundScope)
        holder.load()

        val state = holder.uiState.value
        assertFalse(state.isLoading)
        assertNull(state.error)
        assertEquals("Linked pull requests", state.title)
        assertEquals("1 open · 2 linked", state.headerCountLabel)
        assertEquals(2, state.lines.size)
        assertEquals(6537, state.lines[0].link.number)
        assertEquals(6520, state.lines[1].link.number)
        assertTrue(state.canLink)
        assertTrue(state.canWatch)
    }

    @Test
    fun ordersStackedLinksByPositionWithDepthAndOpenChainsFirst() {
        val mergedSolo = ThreadPullRequestLink(
            url = "https://github.com/org/repo/pull/10",
            provider = "github",
            repository = "org/repo",
            number = 10,
            projectId = "p1",
            source = ThreadPullRequestLinkSource.MANUAL,
            watching = false,
            snapshot = ThreadPullRequestSnapshot("Merged solo", PullRequestState.MERGED, isDraft = false),
        )
        val stackLayer2 = ThreadPullRequestLink(
            url = "https://github.com/org/repo/pull/22",
            provider = "github",
            repository = "org/repo",
            number = 22,
            projectId = "p1",
            source = ThreadPullRequestLinkSource.STACK,
            watching = false,
            snapshot = ThreadPullRequestSnapshot(
                "Layer 2",
                PullRequestState.OPEN,
                isDraft = false,
                stack = PullRequestStackMembership(number = 5, position = 2, size = 2, base = "main"),
            ),
        )
        val stackLayer1 = ThreadPullRequestLink(
            url = "https://github.com/org/repo/pull/21",
            provider = "github",
            repository = "org/repo",
            number = 21,
            projectId = "p1",
            source = ThreadPullRequestLinkSource.STACK,
            watching = false,
            snapshot = ThreadPullRequestSnapshot(
                "Layer 1",
                PullRequestState.MERGED,
                isDraft = false,
                stack = PullRequestStackMembership(number = 5, position = 1, size = 2, base = "main"),
            ),
        )

        val ordered = orderThreadPullRequestLines(listOf(mergedSolo, stackLayer2, stackLayer1))
        assertEquals(listOf(21, 22, 10), ordered.map { it.link.number })
        assertEquals(listOf(0, 1, 0), ordered.map { it.depth })
        assertEquals(2, ordered[0].stack?.size)
    }

    @Test
    fun gatesLinkAndWatchOnEnvironmentAndBuildsRowMenuActions() = runTest(UnconfinedTestDispatcher()) {
        val base = previewClientWithOfflineMachine()
        val readOnlyClient = object : GoatCoreClient by base {
            override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> =
                CoreValueResult.Success(
                    listOf(
                        PullRequestEnvironment(
                            id = "host-mac-lan",
                            name = "Office",
                            connected = true,
                            canWriteSourceControl = false,
                            canOperate = false,
                            canWatch = true,
                            linksThreads = true,
                            reviewGuidesEnabled = false,
                        ),
                    ),
                )
        }
        val holder = ThreadPullRequestsStateHolder(officeThread, readOnlyClient, backgroundScope)
        holder.load()
        assertFalse(holder.uiState.value.canLink)
        assertFalse(holder.uiState.value.canWatch)

        val openLink = holder.uiState.value.lines.first().link
        val readOnlyMenu = holder.menuActionsFor(openLink)
        assertEquals(listOf("copy", "browser"), readOnlyMenu.map { it.id })

        // Connected + canOperate exposes watch & unlink/dismiss.
        val fullHolder = ThreadPullRequestsStateHolder(officeThread, base, backgroundScope)
        fullHolder.load()
        val watchingOpen = fullHolder.uiState.value.lines[0].link
        val mergedManual = fullHolder.uiState.value.lines[1].link
        assertEquals(
            listOf("Copy link", "Open in browser", "Stop watching", "Unlink from thread"),
            fullHolder.menuActionsFor(watchingOpen).map { it.title },
        )
        assertEquals(
            listOf("Copy link", "Open in browser", "Unlink from thread"),
            fullHolder.menuActionsFor(mergedManual).map { it.title },
        )
        val stackLink = watchingOpen.copy(source = ThreadPullRequestLinkSource.STACK, watching = false)
        assertEquals(
            listOf("Copy link", "Open in browser", "Watch for changes", "Dismiss from thread"),
            fullHolder.menuActionsFor(stackLink).map { it.title },
        )
    }

    @Test
    fun linkWatchAndUnlinkMutationsUpdateStateAndSurfaceErrors() = runTest(UnconfinedTestDispatcher()) {
        val client = previewClientWithOfflineMachine()
        val holder = ThreadPullRequestsStateHolder(officeThread, client, backgroundScope)
        holder.load()
        assertEquals(2, holder.uiState.value.lines.size)

        // Link PR #6550
        holder.linkPullRequest("#6550")
        assertEquals(3, holder.uiState.value.lines.size)
        assertNull(holder.uiState.value.alert)

        // Invalid link surfaces error alert with RN title
        holder.linkPullRequest("not-a-pr")
        assertEquals("Couldn't link this pull request", holder.uiState.value.alert?.title)
        holder.dismissAlert()
        assertNull(holder.uiState.value.alert)

        // Toggle watch
        val link6537 = holder.uiState.value.lines.first { it.link.number == 6537 }.link
        assertTrue(link6537.watching)
        holder.toggleWatch(link6537)
        assertFalse(holder.uiState.value.lines.first { it.link.number == 6537 }.link.watching)

        // Unlink
        holder.unlinkPullRequest(link6537)
        assertEquals(2, holder.uiState.value.lines.size)
        assertTrue(holder.uiState.value.lines.none { it.link.number == 6537 })
    }

    @Test
    fun offlineEnvironmentShowsUnavailableErrorAndDisablesWrites() = runTest(UnconfinedTestDispatcher()) {
        val client = previewClientWithOfflineMachine()
        val holder = ThreadPullRequestsStateHolder(offlineThread, client, backgroundScope)
        holder.load()

        assertNotNull(holder.uiState.value.error)
        assertTrue(holder.uiState.value.isUnavailable)
        assertFalse(holder.uiState.value.canLink)
        assertFalse(holder.uiState.value.canWatch)
    }

    @Test
    fun gitlabLinksUseMergeRequestTerminology() = runTest(UnconfinedTestDispatcher()) {
        val base = previewClientWithOfflineMachine()
        val gitlabClient = object : GoatCoreClient by base {
            override suspend fun loadThreadPullRequests(
                environmentId: String,
                threadId: String,
            ): CoreValueResult<List<ThreadPullRequestLink>> = CoreValueResult.Success(
                listOf(
                    ThreadPullRequestLink(
                        url = "https://gitlab.com/org/repo/-/merge_requests/9",
                        provider = "gitlab",
                        repository = "org/repo",
                        number = 9,
                        projectId = "p-gl",
                        source = ThreadPullRequestLinkSource.MANUAL,
                        watching = false,
                        snapshot = ThreadPullRequestSnapshot("GitLab MR", PullRequestState.OPEN, isDraft = false),
                    ),
                ),
            )
        }
        val holder = ThreadPullRequestsStateHolder(officeThread, gitlabClient, backgroundScope)
        holder.load()
        assertEquals("Linked merge requests", holder.uiState.value.title)
        assertEquals("No linked merge requests.", holder.uiState.value.emptyMessage)
    }
}
