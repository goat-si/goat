package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.threads.detail.ThreadBoardEntrySummary
import si.goat.mobile.features.threads.detail.ThreadChromeDestinations
import si.goat.mobile.features.threads.detail.ThreadChromeSnapshot
import si.goat.mobile.features.threads.detail.ThreadHeaderIcon
import si.goat.mobile.features.threads.detail.ThreadProjectScript
import si.goat.mobile.features.threads.detail.ThreadSideChatRole
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.headerProjection
import si.goat.mobile.features.threads.detail.resolveThreadRef
import si.goat.mobile.features.threads.detail.threadHeaderActions
import si.goat.mobile.features.threads.detail.threadHeaderSubtitle

class ThreadHeaderModelTest {

    private fun allDestinations(log: MutableList<String> = mutableListOf()) = ThreadChromeDestinations(
        returnToThread = { log += "return" },
        openFiles = { log += "files:open" },
        closeFiles = { log += "files:close" },
        openTerminal = { id -> log += "terminal:${id ?: "new"}" },
        openGitOverview = { log += "git" },
        mergeBack = { log += "merge" },
        openBoard = { log += "board" },
        copyThread = { log += "copy" },
        openFind = { log += "find" },
        runProjectScript = { id -> log += "script:$id" },
        openSideChat = { log += "side:open" },
        backToMainThread = { log += "side:back" },
        archiveSideChat = { log += "side:archive" },
        openComputerUseHistory = { log += "history" },
        followThread = { log += "follow" },
        stopFollowing = { log += "stop-follow" },
    )

    private fun fullChrome() = ThreadChromeSnapshot(
        threadId = "t-1",
        environmentId = "env-1",
        hasThreadCwd = true,
        hasWorkspaceRoot = true,
        canOpenTerminal = true,
        canOperateTerminal = true,
        liveTerminalCount = 0,
        localWorkspaceAvailable = true,
        mergeTarget = "main-thread",
        projectScripts = listOf(
            ThreadProjectScript("test", "Test", "pnpm test"),
            ThreadProjectScript("check", "Build (check)", "pnpm build"),
        ),
        board = ThreadBoardEntrySummary(boardId = "board-1", needsYou = 1, active = 2),
        sideChat = ThreadSideChatRole.MainThread(canOpen = true),
        canReadComputerUseHistory = true,
        followAvailable = true,
        projectTitle = "goat",
        environmentLabel = "Mac Studio",
    )

    @Test
    fun terminalActionRequiresWorkspaceRootAndCanOpenTerminalWithRunningLabelAndSelection() {
        val noRoot = threadHeaderActions(fullChrome().copy(hasWorkspaceRoot = false), allDestinations())
        assertTrue(noRoot.none { it.icon == ThreadHeaderIcon.TERMINAL })

        val noPerm = threadHeaderActions(fullChrome().copy(canOpenTerminal = false), allDestinations())
        assertTrue(noPerm.none { it.icon == ThreadHeaderIcon.TERMINAL })

        val idle = threadHeaderActions(fullChrome().copy(liveTerminalCount = 0), allDestinations())
            .first { it.icon == ThreadHeaderIcon.TERMINAL }
        assertEquals("Open terminal", idle.accessibilityLabel)
        assertFalse(idle.selected)

        val running = threadHeaderActions(fullChrome().copy(liveTerminalCount = 2), allDestinations())
            .first { it.icon == ThreadHeaderIcon.TERMINAL }
        assertEquals("Open terminal (2 running)", running.accessibilityLabel)
        assertTrue(running.selected)
    }

    @Test
    fun observeThreadChromeScopesSnapshotsByEnvironmentAndBlankEnvHidesRoutes() {
        val client = PreviewGoatCoreClient()
        val ws = client.workspace.value
        val first = ws.threads.first().copy(id = "thread-shared", projectName = "Mac project")
        val second = first.copy(environmentId = "host-cc03-ts", projectName = "Linux project",
            environmentName = "cc-03 (Linux Builder)")
        val both = ws.copy(threads = listOf(first, second))
        val mac = resolveThreadRef("thread-shared", "host-mac-lan", both)
        val linux = resolveThreadRef("host-cc03-ts::thread-shared", null, both)
        assertEquals("host-cc03-ts", linux.environmentId)
        assertEquals("thread-shared", linux.threadId)
        val detail = ThreadUiState(hasSnapshot = true, modelLabel = "Never a subtitle")
        val macObserved = headerProjection(mac, detail.copy(localWorkspaceAvailable = true), both)
        val linuxObserved = headerProjection(linux, detail.copy(localWorkspaceAvailable = false), both)
        assertEquals("Mac project · Mac Studio (Office)", threadHeaderSubtitle(macObserved))
        assertEquals(true, macObserved.localWorkspaceAvailable)
        assertEquals("Linux project · cc-03 (Linux Builder)", threadHeaderSubtitle(linuxObserved))
        assertEquals(false, linuxObserved.localWorkspaceAvailable)
        assertEquals("cc-03 (Linux Builder)", headerProjection(
            GoatThreadRef("host-cc03-ts", "thread-m3b"), detail, both,
        ).environmentLabel)

        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.ThreadFiles) {}
            register(GoatRouteName.ThreadTerminal) {}
            register(GoatRouteName.GitOverview) {}
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val blankEnvDestinations = ThreadChromeDestinations.routed(navigator, GoatThreadRef("", "t-1"))
        assertTrue(threadHeaderActions(fullChrome(), blankEnvDestinations).isEmpty())
    }
}
