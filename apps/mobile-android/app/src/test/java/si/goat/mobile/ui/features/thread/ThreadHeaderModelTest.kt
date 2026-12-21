package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.threads.detail.AndroidHeaderActionBudget
import si.goat.mobile.features.threads.detail.THREAD_ACTIONS_MENU_TITLE
import si.goat.mobile.features.threads.detail.ThreadBoardEntrySummary
import si.goat.mobile.features.threads.detail.ThreadChromeDestinations
import si.goat.mobile.features.threads.detail.ThreadChromeSnapshot
import si.goat.mobile.features.threads.detail.ThreadContentKind
import si.goat.mobile.features.threads.detail.ThreadHeaderIcon
import si.goat.mobile.features.threads.detail.ThreadProjectScript
import si.goat.mobile.features.threads.detail.ThreadSideChatRole
import si.goat.mobile.features.threads.detail.ThreadSyncStatus
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.headerProjection
import si.goat.mobile.features.threads.detail.mergeAndroidHeaderOverflowMenu
import si.goat.mobile.features.threads.detail.orderThreadHeaderPillActions
import si.goat.mobile.features.threads.detail.resolveAndroidHeaderDirectActionLimit
import si.goat.mobile.features.threads.detail.resolveThreadRef
import si.goat.mobile.features.threads.detail.splitAndroidHeaderActions
import si.goat.mobile.features.threads.detail.splitThreadHeaderPillActions
import si.goat.mobile.features.threads.detail.threadActionsMenuItems
import si.goat.mobile.features.threads.detail.threadChipCopyText
import si.goat.mobile.features.threads.detail.threadHeaderActions
import si.goat.mobile.features.threads.detail.threadHeaderSubtitle
import si.goat.mobile.features.threads.detail.threadHeaderTitle
import si.goat.mobile.features.threads.detail.threadLinkOpener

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
    fun directActionsPreserveRnOrder() {
        val actions = threadHeaderActions(fullChrome(), allDestinations())
        assertEquals(
            listOf(
                "Return to chat",
                "Open files",
                "Open terminal",
                "Open git controls",
                "Merge back to source",
            ),
            actions.map { it.accessibilityLabel },
        )
        assertEquals(
            listOf(
                ThreadHeaderIcon.RETURN_TO_CHAT,
                ThreadHeaderIcon.FILES,
                ThreadHeaderIcon.TERMINAL,
                ThreadHeaderIcon.GIT,
                ThreadHeaderIcon.MERGE_BACK,
            ),
            actions.map { it.icon },
        )
    }

    @Test
    fun filesActionRequiresThreadCwdAndReflectsOpenState() {
        val withoutCwd = fullChrome().copy(hasThreadCwd = false)
        val hidden = threadHeaderActions(withoutCwd, allDestinations())
        assertTrue(hidden.none { it.icon == ThreadHeaderIcon.FILES })

        val log = mutableListOf<String>()
        val openState = threadHeaderActions(
            chrome = fullChrome(),
            destinations = allDestinations(log),
            filesInspectorOpen = true,
        )
        val files = openState.first { it.icon == ThreadHeaderIcon.FILES }
        assertEquals("Close files", files.accessibilityLabel)
        assertTrue(files.selected)
        files.onClick()
        assertEquals(listOf("files:close"), log)
    }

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
    fun gitAndMergeBackHiddenWhenLocalWorkspaceUnavailableOrMergeTargetMissing() {
        val noLocal = threadHeaderActions(
            fullChrome().copy(localWorkspaceAvailable = false),
            allDestinations(),
        )
        assertTrue(noLocal.none { it.icon == ThreadHeaderIcon.GIT })
        assertTrue(noLocal.none { it.icon == ThreadHeaderIcon.MERGE_BACK })

        val noTarget = threadHeaderActions(fullChrome().copy(mergeTarget = null), allDestinations())
        assertTrue(noTarget.any { it.icon == ThreadHeaderIcon.GIT })
        assertTrue(noTarget.none { it.icon == ThreadHeaderIcon.MERGE_BACK })
    }

    @Test
    fun everyActionHiddenWhileRouteUnregistered() {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val ref = GoatThreadRef("env-1", "t-1")
        val destinations = ThreadChromeDestinations.routed(navigator, ref)
        assertTrue(threadHeaderActions(fullChrome(), destinations).isEmpty())
        assertTrue(threadActionsMenuItems(fullChrome(), destinations).isEmpty())

        // Registering Files and Terminal exposes only those routes and dispatches them.
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.ThreadFiles) {}
            register(GoatRouteName.ThreadTerminal) {}
        }
        val activeNav = GoatNavigator(GoatNavigationState(), registry)
        val routed = ThreadChromeDestinations.routed(activeNav, ref, cwd = "/repo", projectName = "goat")
        val actions = threadHeaderActions(fullChrome(), routed)
        assertEquals(listOf("Open files", "Open terminal"), actions.map { it.accessibilityLabel })
        actions[0].onClick()
        assertEquals(GoatRouteName.ThreadFiles, activeNav.topRoute?.name)
        actions[1].onClick()
        assertEquals(GoatRouteName.ThreadTerminal, activeNav.topRoute?.name)

        // GitOverview registered exposes Git controls and navigates to GitOverview.
        registry.register(GoatRouteName.GitOverview) {}
        val withGit = ThreadChromeDestinations.routed(activeNav, ref)
        val gitAction = threadHeaderActions(fullChrome(), withGit).first { it.icon == ThreadHeaderIcon.GIT }
        gitAction.onClick()
        assertEquals(GoatRoute.GitOverview(ref), activeNav.topRoute)
    }

    @Test
    fun widthBudgetTiersAt411dp420dp560dpAndFontScale() {
        val fourActions = threadHeaderActions(
            fullChrome(),
            allDestinations().copy(returnToThread = null),
        )
        assertEquals(4, fourActions.size)

        // 411dp phone (back + overflow menu = 96dp chrome): tier 1 -> 1 direct action.
        val phone = splitAndroidHeaderActions(
            fourActions,
            AndroidHeaderActionBudget(widthDp = 411f, leadingSlotCount = 1, trailingSlotCount = 1),
        )
        assertEquals(listOf("Open files"), phone.visibleActions.map { it.accessibilityLabel })
        assertEquals(
            listOf("Open terminal", "Open git controls", "Merge back to source"),
            phone.overflowActions.map { it.accessibilityLabel },
        )

        // 420dp: effectiveWidth = 420 - 96 = 324 >= 280 -> tier 2 -> 2 direct actions.
        val widePhone = splitAndroidHeaderActions(
            fourActions,
            AndroidHeaderActionBudget(widthDp = 420f, leadingSlotCount = 1, trailingSlotCount = 1),
        )
        assertEquals(listOf("Open files", "Open terminal"), widePhone.visibleActions.map { it.accessibilityLabel })

        // 560dp: effectiveWidth = 560 - 96 = 464 >= 420 -> tier 3 -> 3 direct actions.
        val foldable = splitAndroidHeaderActions(
            fourActions,
            AndroidHeaderActionBudget(widthDp = 560f, leadingSlotCount = 1, trailingSlotCount = 1),
        )
        assertEquals(
            listOf("Open files", "Open terminal", "Open git controls"),
            foldable.visibleActions.map { it.accessibilityLabel },
        )

        // Large fontScale (1.4x) at 420dp drops effectiveWidth to 420/1.4 - 96 = 204 < 280 -> tier 1.
        val scaled = resolveAndroidHeaderDirectActionLimit(
            AndroidHeaderActionBudget(
                widthDp = 420f,
                leadingSlotCount = 1,
                trailingSlotCount = 1,
                fontScale = 1.4f,
            ),
        )
        assertEquals(1, scaled)

        // Two total actions on 411dp keep both inline per headerMenu.android.ts:128-132.
        val twoOnly = splitAndroidHeaderActions(
            fourActions.take(2),
            AndroidHeaderActionBudget(widthDp = 411f, leadingSlotCount = 1, trailingSlotCount = 1),
        )
        assertEquals(2, twoOnly.visibleActions.size)
        assertTrue(twoOnly.overflowActions.isEmpty())

        // Physical cap reserves 92dp * fontScale for title; ultra-narrow collapses all actions.
        val narrow = splitAndroidHeaderActions(
            fourActions,
            AndroidHeaderActionBudget(widthDp = 200f, leadingSlotCount = 1, trailingSlotCount = 1),
        )
        assertTrue(narrow.visibleActions.isEmpty())
        assertEquals(4, narrow.overflowActions.size)
    }

    @Test
    fun overflowMergePlacesCollapsedActionsBeforeThreadActionsMenuItems() {
        val actions = threadHeaderActions(fullChrome(), allDestinations().copy(returnToThread = null))
        val split = splitAndroidHeaderActions(
            actions,
            AndroidHeaderActionBudget(widthDp = 411f, leadingSlotCount = 1, trailingSlotCount = 1),
        )
        val menuItems = threadActionsMenuItems(
            fullChrome(),
            ThreadChromeDestinations(copyThread = {}, openFind = {}),
        )
        val merged = requireNotNull(
            mergeAndroidHeaderOverflowMenu(
                overflowActions = split.overflowActions,
                menuTitle = THREAD_ACTIONS_MENU_TITLE,
                menuItems = menuItems,
            ),
        )
        assertEquals("Thread actions", merged.title)
        assertEquals("Thread actions", merged.accessibilityLabel)
        assertEquals(
            listOf(
                "Open terminal",
                "Open git controls",
                "Merge back to source",
                "Copy thread",
                "Find in thread",
            ),
            merged.items.map { it.title },
        )

        // Without Thread actions items, only collapsed actions use "More actions" and no section title.
        val overflowOnly = requireNotNull(
            mergeAndroidHeaderOverflowMenu(
                overflowActions = split.overflowActions,
                menuTitle = THREAD_ACTIONS_MENU_TITLE,
                menuItems = emptyList(),
            ),
        )
        assertNull(overflowOnly.title)
        assertEquals("More actions", overflowOnly.accessibilityLabel)
    }

    @Test
    fun threadActionsMenuItemsOrderAndConditionsIncludingDraftAndRemoteManaged() {
        val items = threadActionsMenuItems(fullChrome(), allDestinations())
        assertEquals(
            listOf(
                "Board",
                "Copy thread",
                "Find in thread",
                "Run Test",
                "Run Build (check)",
                "Open side chat",
                "Computer use history",
                "Ask a bot to follow…",
                "Stop following",
            ),
            items.map { it.title },
        )
        assertEquals("1 needs you · 2 active", items.first().subtitle)

        // Side chat role swaps Open side chat for Back to main thread + Archive side chat.
        val sideChatChrome = fullChrome().copy(
            sideChat = ThreadSideChatRole.SideChat(
                hasParent = true,
                canArchive = true,
                subtitle = "Parent thread · Working",
            ),
        )
        val sideTitles = threadActionsMenuItems(sideChatChrome, allDestinations()).map { it.title }
        assertFalse("Open side chat" in sideTitles)
        assertTrue("Back to main thread" in sideTitles)
        assertTrue("Archive side chat" in sideTitles)

        // Draft hides Board, Copy thread, Find in thread, Computer use history, and bot follow.
        val draftTitles = threadActionsMenuItems(
            fullChrome().copy(isDraft = true, canOperateTerminal = false),
            allDestinations(),
        ).map { it.title }
        assertEquals(listOf("Open side chat"), draftTitles)

        // Remote-managed thread hides Computer use history and bot follow, keeps Board/Copy/Find.
        val remoteTitles = threadActionsMenuItems(
            fullChrome().copy(remoteManagementReason = "Manage this thread on Mac Mini."),
            allDestinations(),
        ).map { it.title }
        assertTrue("Board" in remoteTitles)
        assertTrue("Copy thread" in remoteTitles)
        assertTrue("Find in thread" in remoteTitles)
        assertFalse("Computer use history" in remoteTitles)
        assertFalse("Ask a bot to follow…" in remoteTitles)
        assertFalse("Stop following" in remoteTitles)
    }

    @Test
    fun subtitlePrecedenceTitleAndCopyThreadChipFormat() {
        val base = fullChrome().copy(
            projectTitle = "goat",
            remoteMachineName = null,
            environmentLabel = "Mac Studio",
            sideChat = ThreadSideChatRole.SideChat(
                hasParent = true,
                canArchive = true,
                subtitle = "Parent · Working",
            ),
            remoteManagementReason = "Manage this thread on Mac Mini.",
            syncStatus = ThreadSyncStatus.SYNCHRONIZING,
            contentKind = ThreadContentKind.READY,
        )
        assertEquals("Side chat", threadHeaderTitle("Original title", base))
        assertEquals("Syncing messages…", threadHeaderSubtitle(base))

        val loading = base.copy(contentKind = ThreadContentKind.LOADING)
        assertEquals("Loading messages…", threadHeaderSubtitle(loading))

        val remoteOnly = base.copy(syncStatus = ThreadSyncStatus.READY)
        assertEquals("Manage this thread on Mac Mini.", threadHeaderSubtitle(remoteOnly))

        val sideChatOnly = remoteOnly.copy(remoteManagementReason = null)
        assertEquals("Parent · Working", threadHeaderSubtitle(sideChatOnly))

        val fallback = sideChatOnly.copy(
            sideChat = ThreadSideChatRole.MainThread(canOpen = false),
            remoteMachineName = "Office Mac",
        )
        assertEquals("Original title", threadHeaderTitle("Original title", fallback))
        assertEquals("goat · Office Mac", threadHeaderSubtitle(fallback))

        val chip = threadChipCopyText(GoatThreadRef("env-1", "thread-m3b"), "Fix [header] bug")
        assertEquals("[Fix header bug](goat-context://v1/thread/thread_thread-m3b)", chip)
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

    @Test
    fun wave11FHooksRoutedGatesOnOpenThreadOnRegisteredThreadRouteAndNonBlankEnv() {
        val emptyNav = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        assertNull(threadLinkOpener(emptyNav, "host-mac-lan"))

        val registry = GoatDestinationRegistry().apply { register(GoatRouteName.Thread) {} }
        val activeNav = GoatNavigator(GoatNavigationState(), registry)
        assertNull(threadLinkOpener(activeNav, ""))

        val hooks = threadLinkOpener(activeNav, "host-mac-lan")
        requireNotNull(hooks).invoke("thread-target")
        assertEquals(
            GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("host-mac-lan", "thread-target"))),
            activeNav.topRoute,
        )
    }

    @Test
    fun unifiedPillOrdersActionsInRnOrderAndFitsAllFourOn411dpPhone() {
        val actions = threadHeaderActions(
            fullChrome().copy(mergeTarget = null),
            allDestinations().copy(returnToThread = null, mergeBack = null),
        )
        assertEquals(
            listOf(ThreadHeaderIcon.TERMINAL, ThreadHeaderIcon.FILES, ThreadHeaderIcon.GIT),
            orderThreadHeaderPillActions(actions).map { it.icon },
        )

        val phoneSplit = splitThreadHeaderPillActions(
            actions = actions,
            widthDp = 411f,
            hasLeading = true,
            hasMenu = true,
        )
        assertEquals(
            listOf(ThreadHeaderIcon.TERMINAL, ThreadHeaderIcon.FILES, ThreadHeaderIcon.GIT),
            phoneSplit.visibleActions.map { it.icon },
        )
        assertTrue(phoneSplit.overflowActions.isEmpty())

        val narrowSplit = splitThreadHeaderPillActions(
            actions = actions,
            widthDp = 260f,
            hasLeading = true,
            hasMenu = true,
        )
        assertTrue(narrowSplit.visibleActions.size < actions.size)
        assertTrue(narrowSplit.overflowActions.isNotEmpty())
    }
}
