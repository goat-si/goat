package si.goat.mobile.ui.features.thread

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.MachineInterestLevel
import si.goat.mobile.features.threads.NullableGuard
import si.goat.mobile.features.threads.PersistenceControlAction
import si.goat.mobile.features.threads.StopAgentTargetSpec
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ThreadWorkspaceStrategy
import si.goat.mobile.features.threads.WorkspaceRestoreMode
import si.goat.mobile.features.threads.detail.ThreadBoardEntrySummary
import si.goat.mobile.features.threads.detail.ThreadChromeDestinations
import si.goat.mobile.features.threads.detail.ThreadHeaderIcon
import si.goat.mobile.features.threads.detail.ThreadSideChatRole
import si.goat.mobile.features.threads.detail.ThreadUiState
import si.goat.mobile.features.threads.detail.archiveSideChatAndReturn
import si.goat.mobile.features.threads.detail.executeMergeBackAndNavigate
import si.goat.mobile.features.threads.detail.headerProjection
import si.goat.mobile.features.threads.detail.navigateBackToMainThread
import si.goat.mobile.features.threads.detail.openSideChatAndNavigate
import si.goat.mobile.features.threads.detail.resolveThreadRouteHeaderModel
import si.goat.mobile.features.threads.detail.threadLinkOpener
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.preview.PreviewGoatCoreClient

@OptIn(ExperimentalCoroutinesApi::class)
class Beta17ThreadActionsSideChatTest {

    private val envId = "env-mac"
    private val mainRef = GoatThreadRef(envId, "t-main")
    private val sideRef = GoatThreadRef(envId, "t-side")
    private val forkRef = GoatThreadRef(envId, "t-fork")
    private val subagentRef = GoatThreadRef(envId, "t-sub")
    private val botRef = GoatThreadRef(envId, "t-bot")

    private fun workspace(
        mainArchived: Boolean = false,
        mainStatus: ThreadListStatus = ThreadListStatus.WORKING,
        mainRunning: Boolean = true,
    ): WorkspaceSnapshot = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Connected(
            environmentId = envId,
            environmentName = "Mac Studio",
            transportLabel = "Pen",
        ),
        activeEnvironmentName = "Mac Studio",
        accountInitial = "J",
        needsYouCount = 0,
        bots = emptyList(),
        threads = listOf(
            ThreadSummary(
                id = HostScopedThreadId.format(envId, mainRef.threadId),
                title = "Main feature",
                projectName = "goat",
                environmentName = "Mac Studio",
                updatedRelativeLabel = "now",
                environmentId = envId,
                isArchived = mainArchived,
                isRunning = mainRunning,
                threadCwd = "/repo/goat",
                workspaceRoot = "/repo/goat",
                canOpenTerminal = true,
                threadStatus = mainStatus,
            ),
            ThreadSummary(
                id = HostScopedThreadId.format(envId, sideRef.threadId),
                title = "Quick question",
                projectName = "goat",
                environmentName = "Mac Studio",
                updatedRelativeLabel = "now",
                environmentId = envId,
                threadCwd = "/repo/goat",
                workspaceRoot = "/repo/goat",
                canOpenTerminal = true,
            ),
            ThreadSummary(
                id = HostScopedThreadId.format(envId, forkRef.threadId),
                title = "Forked branch",
                projectName = "goat",
                environmentName = "Mac Studio",
                updatedRelativeLabel = "now",
                environmentId = envId,
                parentThreadId = HostScopedThreadId.format(envId, mainRef.threadId),
                threadCwd = "/repo/goat-fork",
                workspaceRoot = "/repo/goat",
                canOpenTerminal = true,
            ),
            ThreadSummary(
                id = HostScopedThreadId.format(envId, subagentRef.threadId),
                title = "Subagent worker",
                projectName = "goat",
                environmentName = "Mac Studio",
                updatedRelativeLabel = "now",
                environmentId = envId,
                parentThreadId = HostScopedThreadId.format(envId, mainRef.threadId),
            ),
            ThreadSummary(
                id = HostScopedThreadId.format(envId, botRef.threadId),
                title = "GOAT Bot",
                projectName = "goat",
                environmentName = "Mac Studio",
                updatedRelativeLabel = "now",
                environmentId = envId,
                botId = "bot-main",
            ),
        ),
        inboxItems = emptyList(),
        librarySections = emptyList(),
    )

    private fun registeredNavigator(initialStack: List<GoatRoute> = emptyList()): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.Thread) {}
            register(GoatRouteName.ThreadFiles) {}
            register(GoatRouteName.ThreadTerminal) {}
            register(GoatRouteName.GitOverview) {}
        }
        val state = GoatNavigationState()
        val nav = GoatNavigator(state, registry)
        for (route in initialStack) {
            nav.push(route)
        }
        return nav
    }

    private fun fakeExtendedClient(
        createResult: Pair<CoreActionResult, String?> = CoreActionResult.Accepted to "$envId::t-side-new",
        archiveResult: CoreActionResult = CoreActionResult.Accepted,
        mergeResult: CoreActionResult = CoreActionResult.Accepted,
    ): FakeThreadActionsClient = FakeThreadActionsClient(
        createResult = createResult,
        archiveResult = archiveResult,
        mergeResult = mergeResult,
    )

    @Test
    fun mainThreadExposesSideChatAndInvokesRealCreateSideChatAndNavigates() = runTest {
        val nav = registeredNavigator(
            listOf(GoatRoute.Thread(GoatThreadTarget.Existing(mainRef))),
        )
        val client = fakeExtendedClient()
        val opener = requireNotNull(threadLinkOpener(nav, envId) { workspace() })
        val feedback = mutableListOf<String>()
        val ws = workspace()
        val metadata = mapOf(
            HostScopedThreadId.format(envId, mainRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, mainRef.threadId),
                environmentId = envId,
                canOperate = true,
            ),
        )
        val model = resolveThreadRouteHeaderModel(
            ref = mainRef,
            state = ThreadUiState(
                threadId = mainRef.threadId,
                title = "Main feature",
                hasSnapshot = true,
                localWorkspaceAvailable = true,
            ),
            workspace = ws,
            loading = false,
            metadata = metadata,
            boardSummary = ThreadBoardEntrySummary(boardId = "brd-1", needsYou = 1, active = 2),
            routes = ThreadChromeDestinations.routed(nav, mainRef, cwd = "/repo/goat", projectName = "goat"),
            copyThread = {},
            onOpenBoard = {},
            onOpenFind = {},
            onOpenHistorySearch = {},
            onOpenSideChat = {
                launchInScope(this) {
                    openSideChatAndNavigate(
                        client = client,
                        threadKey = "$envId::${mainRef.threadId}",
                        prompt = null,
                        onOpenThread = opener,
                        onFeedback = { feedback += it },
                    )
                }
            },
            onOpenComputerUseHistory = {},
        )

        assertEquals("Main feature", model.title)
        assertTrue(model.chrome.sideChat is ThreadSideChatRole.MainThread)
        assertTrue((model.chrome.sideChat as ThreadSideChatRole.MainThread).canOpen)
        val ids = model.menuItems.map { it.id }
        assertTrue("Board must be exposed when boardSummary is present", "board" in ids)
        assertTrue("Copy thread must be exposed", "copy-thread" in ids)
        assertTrue("Find in thread must be exposed", "find-in-thread" in ids)
        assertTrue("Open side chat must be exposed on main thread", "side-chat-open" in ids)
        assertTrue("Computer use history must be exposed", "input-history" in ids)
        assertFalse("Back to main thread must NOT appear on main thread", "side-chat-back" in ids)
        assertFalse("Archive side chat must NOT appear on main thread", "side-chat-archive" in ids)
        assertNotNull("Search history destination must be wired", model.destinations.openHistorySearch)

        model.menuItems.first { it.id == "side-chat-open" }.onClick()
        advanceUntilIdle()

        assertEquals(listOf("$envId::t-main" to null), client.createdSideChats)
        assertEquals(
            GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(envId, "t-side-new"))),
            nav.topRoute,
        )
        assertTrue(feedback.isEmpty())
    }

    @Test
    fun sideChatThreadExposesBackToMainAndArchiveSideChatAndHidesOpenSideChat() = runTest {
        val nav = registeredNavigator(
            listOf(
                GoatRoute.Thread(GoatThreadTarget.Existing(mainRef)),
                GoatRoute.Thread(GoatThreadTarget.Existing(sideRef)),
            ),
        )
        val client = fakeExtendedClient()
        val feedback = mutableListOf<String>()
        val ws = workspace(mainStatus = ThreadListStatus.WORKING, mainRunning = true)
        val metadata = mapOf(
            HostScopedThreadId.format(envId, mainRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, mainRef.threadId),
                environmentId = envId,
                status = ThreadListStatus.WORKING,
                hasActiveRun = true,
            ),
            HostScopedThreadId.format(envId, sideRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, sideRef.threadId),
                environmentId = envId,
                isSideChat = true,
                sideChatOfThreadId = mainRef.threadId,
                canOperate = true,
                canArchive = true,
            ),
        )
        val backAction: () -> Unit = {
            navigateBackToMainThread(
                navigator = nav,
                parentRef = mainRef,
                onOpenThread = threadLinkOpener(nav, envId) { ws },
                onBack = { nav.goBack() },
            )
        }
        val model = resolveThreadRouteHeaderModel(
            ref = sideRef,
            state = ThreadUiState(
                threadId = sideRef.threadId,
                title = "Quick question",
                hasSnapshot = true,
                localWorkspaceAvailable = true,
            ),
            workspace = ws,
            loading = false,
            metadata = metadata,
            boardSummary = null,
            routes = ThreadChromeDestinations.routed(nav, sideRef),
            onOpenSideChat = { error("Must never open side chat from a side chat") },
            onBackToMainThread = backAction,
            onArchiveSideChat = {
                launchInScope(this) {
                    archiveSideChatAndReturn(
                        coreClient = client,
                        threadKey = "$envId::${sideRef.threadId}",
                        onNavigateBackToMain = backAction,
                        onFeedback = { feedback += it },
                    )
                }
            },
        )

        assertEquals("Side chat", model.title)
        assertEquals("Main feature · Working", model.subtitle)
        val sideRole = model.chrome.sideChat as ThreadSideChatRole.SideChat
        assertTrue(sideRole.hasParent)
        assertTrue(sideRole.canArchive)

        val ids = model.menuItems.map { it.id }
        assertFalse("Open side chat must be hidden on a side chat thread", "side-chat-open" in ids)
        assertTrue("Back to main thread must be exposed on a side chat thread", "side-chat-back" in ids)
        assertTrue("Archive side chat must be exposed on an operable local side chat", "side-chat-archive" in ids)

        // Archive side chat calls setThreadArchived(true) and pops back to main thread without piling routes.
        model.menuItems.first { it.id == "side-chat-archive" }.onClick()
        advanceUntilIdle()

        assertEquals(listOf("$envId::t-side" to true), client.archivedCalls)
        assertEquals(1, nav.stack.size)
        assertEquals(GoatRoute.Thread(GoatThreadTarget.Existing(mainRef)), nav.topRoute)
        assertTrue(feedback.isEmpty())
    }

    @Test
    fun sideChatBackToMainReplacesRouteWhenParentNotBelowOnStackAndRemoteHidesHostLocalActions() {
        val nav = registeredNavigator(
            listOf(GoatRoute.Thread(GoatThreadTarget.Existing(sideRef))),
        )
        val ws = workspace(mainStatus = ThreadListStatus.APPROVAL, mainRunning = false)
        // Local side chat shows parent approval status in subtitle.
        val localMeta = mapOf(
            HostScopedThreadId.format(envId, sideRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, sideRef.threadId),
                environmentId = envId,
                isSideChat = true,
                sideChatOfThreadId = mainRef.threadId,
                canOperate = true,
                canArchive = true,
            ),
        )
        val localModel = resolveThreadRouteHeaderModel(
            ref = sideRef,
            state = ThreadUiState(threadId = sideRef.threadId, title = "Local side", hasSnapshot = true),
            workspace = ws,
            loading = false,
            metadata = localMeta,
            boardSummary = null,
            routes = ThreadChromeDestinations.routed(nav, sideRef),
            onBackToMainThread = {},
            onArchiveSideChat = {},
        )
        assertEquals("Main feature · Needs approval", localModel.subtitle)

        // Remote side chat projects remoteManagementReason, keeps Back to main thread, and hides
        // Archive side chat, Computer use history, and Follow/Unfollow (RN ThreadHeader.tsx:86-97).
        val remoteMeta = mapOf(
            HostScopedThreadId.format(envId, sideRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, sideRef.threadId),
                environmentId = envId,
                isSideChat = true,
                sideChatOfThreadId = mainRef.threadId,
                isRemoteMachine = true,
                remoteMachineName = "Office Mac Mini",
                canOperate = true,
                canArchive = true,
            ),
        )
        val model = resolveThreadRouteHeaderModel(
            ref = sideRef,
            state = ThreadUiState(threadId = sideRef.threadId, title = "Remote side", hasSnapshot = true),
            workspace = ws,
            loading = false,
            metadata = remoteMeta,
            boardSummary = null,
            routes = ThreadChromeDestinations.routed(
                navigator = nav,
                ref = sideRef,
                followThread = {},
                stopFollowing = {},
            ),
            onBackToMainThread = {
                navigateBackToMainThread(
                    navigator = nav,
                    parentRef = mainRef,
                    onOpenThread = threadLinkOpener(nav, envId) { ws },
                    onBack = { nav.goBack() },
                )
            },
            onArchiveSideChat = {},
            onOpenComputerUseHistory = {},
        )
        assertEquals("Manage this thread on Office Mac Mini.", model.chrome.remoteManagementReason)
        assertEquals("Manage this thread on Office Mac Mini.", model.subtitle)
        val ids = model.menuItems.map { it.id }
        assertTrue("side-chat-back" in ids)
        assertFalse("Remote side chat must hide Archive side chat (RN useSideChatHeader.ts:86)", "side-chat-archive" in ids)
        assertFalse("Remote-managed thread must hide Computer use history", "input-history" in ids)
        assertFalse("Remote-managed thread must hide Follow", "bot-follow" in ids)
        assertFalse("Remote-managed thread must hide Stop following", "bot-stop-following" in ids)

        model.menuItems.first { it.id == "side-chat-back" }.onClick()
        assertEquals(1, nav.stack.size)
        assertEquals(GoatRoute.Thread(GoatThreadTarget.Existing(mainRef)), nav.topRoute)
    }

    @Test
    fun subagentHidesSideChatAndArchivedParentHidesBackToMain() {
        val ws = workspace(mainArchived = true)
        val metadata = mapOf(
            HostScopedThreadId.format(envId, subagentRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, subagentRef.threadId),
                environmentId = envId,
                isSubagent = true,
                canOperate = true,
            ),
            HostScopedThreadId.format(envId, sideRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, sideRef.threadId),
                environmentId = envId,
                isSideChat = true,
                sideChatOfThreadId = mainRef.threadId,
                canOperate = true,
                canArchive = true,
            ),
        )
        val subChrome = headerProjection(subagentRef, ThreadUiState(hasSnapshot = true), ws, metadata = metadata)
        assertEquals(ThreadSideChatRole.MainThread(canOpen = false), subChrome.sideChat)

        val subModel = resolveThreadRouteHeaderModel(
            ref = subagentRef,
            state = ThreadUiState(hasSnapshot = true),
            workspace = ws,
            loading = false,
            metadata = metadata,
            boardSummary = null,
            routes = ThreadChromeDestinations.None,
            onOpenSideChat = {},
        )
        assertFalse("Subagent must never offer Open side chat", subModel.menuItems.any { it.id == "side-chat-open" })

        val orphanSideModel = resolveThreadRouteHeaderModel(
            ref = sideRef,
            state = ThreadUiState(hasSnapshot = true),
            workspace = ws,
            loading = false,
            metadata = metadata,
            boardSummary = null,
            routes = ThreadChromeDestinations.None,
            onBackToMainThread = {},
            onArchiveSideChat = {},
        )
        assertFalse("Archived parent hides Back to main thread", orphanSideModel.menuItems.any { it.id == "side-chat-back" })
        assertTrue("Local operable orphan side chat still offers Archive side chat", orphanSideModel.menuItems.any { it.id == "side-chat-archive" })
    }

    @Test
    fun mergeBackFollowUnfollowAndSearchHistoryAreProperlyWired() = runTest {
        val nav = registeredNavigator(
            listOf(GoatRoute.Thread(GoatThreadTarget.Existing(forkRef))),
        )
        val client = fakeExtendedClient()
        val ws = workspace()
        val opener = requireNotNull(threadLinkOpener(nav, envId) { ws })
        val log = mutableListOf<String>()
        val metadata = mapOf(
            HostScopedThreadId.format(envId, forkRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, forkRef.threadId),
                environmentId = envId,
                launchedByKind = "fork",
                rawLaunchedByThreadId = mainRef.threadId,
                canOperate = true,
            ),
            HostScopedThreadId.format(envId, botRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, botRef.threadId),
                environmentId = envId,
                isBotSession = true,
                canOperate = true,
            ),
        )
        val forkModel = resolveThreadRouteHeaderModel(
            ref = forkRef,
            state = ThreadUiState(
                threadId = forkRef.threadId,
                title = "Forked branch",
                hasSnapshot = true,
                localWorkspaceAvailable = true,
                runBoundaries = listOf(
                    ThreadRunBoundary(runId = "run-42", startedAtEpochMs = 1_000L, finishedAtEpochMs = 2_000L),
                ),
            ),
            workspace = ws,
            loading = false,
            metadata = metadata,
            boardSummary = null,
            routes = ThreadChromeDestinations.routed(
                navigator = nav,
                ref = forkRef,
                cwd = "/repo/goat-fork",
                projectName = "goat",
                openHistorySearch = { q -> log += "history-search:$q" },
                followThread = { log += "follow" },
                stopFollowing = { log += "stop-follow" },
            ),
            onMergeBack = {
                launchInScope(this) {
                    executeMergeBackAndNavigate(
                        ops = client,
                        threadKey = "$envId::${forkRef.threadId}",
                        targetThreadId = mainRef.threadId,
                        environmentId = envId,
                        runId = "run-42",
                        onOpenThread = opener,
                        onFeedback = { log += "fb:$it" },
                    )
                }
            },
        )

        assertEquals(mainRef.threadId, forkModel.chrome.mergeTarget)
        assertTrue(forkModel.chrome.followAvailable)
        val mergeAction = forkModel.directActions.firstOrNull { it.icon == ThreadHeaderIcon.MERGE_BACK }
        assertNotNull("Forked local thread must expose Merge back to source", mergeAction)
        mergeAction!!.onClick()
        advanceUntilIdle()

        assertEquals(listOf(Triple("$envId::t-fork", "t-main", "run-42")), client.mergeBackCalls)
        assertEquals(GoatRoute.Thread(GoatThreadTarget.Existing(mainRef)), nav.topRoute)

        val menuIds = forkModel.menuItems.map { it.id }
        assertTrue("bot-follow" in menuIds)
        assertTrue("bot-stop-following" in menuIds)
        forkModel.menuItems.first { it.id == "bot-follow" }.onClick()
        forkModel.menuItems.first { it.id == "bot-stop-following" }.onClick()
        forkModel.destinations.openHistorySearch!!.invoke("needle")
        assertEquals(listOf("follow", "stop-follow", "history-search:needle"), log)

        // Bot session threads never expose follow/unfollow (RN threadFollowSupported).
        val botModel = resolveThreadRouteHeaderModel(
            ref = botRef,
            state = ThreadUiState(threadId = botRef.threadId, title = "GOAT Bot", hasSnapshot = true),
            workspace = ws,
            loading = false,
            metadata = metadata,
            boardSummary = null,
            routes = ThreadChromeDestinations(followThread = {}, stopFollowing = {}),
        )
        assertFalse(botModel.chrome.followAvailable)
        assertFalse(botModel.menuItems.any { it.id == "bot-follow" || it.id == "bot-stop-following" })
        assertNull(headerProjection(mainRef, ThreadUiState(hasSnapshot = true), ws, metadata = metadata).mergeTarget)

        // Merge back stays hidden when streaming, when a newer unfinished run blocks it, when no
        // run has finished, when canOperate is false, or when the fork target is cross-environment.
        val finishedRun = ThreadRunBoundary(runId = "run-42", startedAtEpochMs = 1_000L, finishedAtEpochMs = 2_000L)
        val activeRun = ThreadRunBoundary(runId = "run-43", startedAtEpochMs = 3_000L, finishedAtEpochMs = null)
        assertNull(
            headerProjection(
                forkRef,
                ThreadUiState(hasSnapshot = true, localWorkspaceAvailable = true, isStreaming = true, runBoundaries = listOf(finishedRun)),
                ws,
                metadata = metadata,
            ).mergeTarget,
        )
        assertNull(
            headerProjection(
                forkRef,
                ThreadUiState(hasSnapshot = true, localWorkspaceAvailable = true, runBoundaries = listOf(finishedRun, activeRun)),
                ws,
                metadata = metadata,
            ).mergeTarget,
        )
        assertNull(
            headerProjection(
                forkRef,
                ThreadUiState(hasSnapshot = true, localWorkspaceAvailable = true, runBoundaries = emptyList()),
                ws,
                metadata = metadata,
            ).mergeTarget,
        )
        val nonOperableMeta = mapOf(
            HostScopedThreadId.format(envId, forkRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, forkRef.threadId),
                environmentId = envId,
                launchedByKind = "fork",
                rawLaunchedByThreadId = mainRef.threadId,
                canOperate = false,
            ),
        )
        assertNull(
            headerProjection(
                forkRef,
                ThreadUiState(hasSnapshot = true, localWorkspaceAvailable = true, runBoundaries = listOf(finishedRun)),
                ws,
                metadata = nonOperableMeta,
            ).mergeTarget,
        )
        val crossEnvForkMeta = mapOf(
            HostScopedThreadId.format(envId, forkRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, forkRef.threadId),
                environmentId = envId,
                launchedByKind = "fork",
                rawLaunchedByThreadId = mainRef.threadId,
                rawLaunchedByEnvironmentId = "env-other",
                canOperate = true,
            ),
        )
        assertNull(
            headerProjection(
                forkRef,
                ThreadUiState(hasSnapshot = true, localWorkspaceAvailable = true, runBoundaries = listOf(finishedRun)),
                ws,
                metadata = crossEnvForkMeta,
            ).mergeTarget,
        )
    }

    @Test
    fun sideChatFailuresSurfaceFeedbackAndCrossEnvOrSelfParentIsRejected() = runTest {
        val nav = registeredNavigator(
            listOf(GoatRoute.Thread(GoatThreadTarget.Existing(sideRef))),
        )
        val ws = workspace()
        val failingClient = fakeExtendedClient(
            createResult = CoreActionResult.Unavailable("Host offline") to null,
            archiveResult = CoreActionResult.Rejected("Archive refused"),
            mergeResult = CoreActionResult.Rejected("Dirty worktree"),
        )
        val feedback = mutableListOf<String>()
        var navigated = false

        openSideChatAndNavigate(
            client = failingClient,
            threadKey = "$envId::t-main",
            prompt = null,
            onOpenThread = { navigated = true },
            onFeedback = { feedback += it },
        )
        archiveSideChatAndReturn(
            coreClient = failingClient,
            threadKey = "$envId::t-side",
            onNavigateBackToMain = { navigated = true },
            onFeedback = { feedback += it },
        )
        executeMergeBackAndNavigate(
            ops = failingClient,
            threadKey = "$envId::t-fork",
            targetThreadId = mainRef.threadId,
            environmentId = envId,
            onOpenThread = { navigated = true },
            onFeedback = { feedback += it },
        )
        assertFalse("Failed RPCs must never navigate", navigated)
        assertEquals(listOf("Host offline", "Archive refused", "Dirty worktree"), feedback)

        // Cross-env or self-referential sideChatOf must not resolve a parent (RN sideChatMarker).
        val crossEnvMeta = mapOf(
            HostScopedThreadId.format(envId, sideRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, sideRef.threadId),
                environmentId = envId,
                isSideChat = true,
                sideChatOfThreadId = "env-other::t-main",
                canOperate = true,
                canArchive = true,
            ),
        )
        val crossChrome = headerProjection(sideRef, ThreadUiState(hasSnapshot = true), ws, metadata = crossEnvMeta)
        assertFalse((crossChrome.sideChat as ThreadSideChatRole.SideChat).hasParent)

        val selfMeta = mapOf(
            HostScopedThreadId.format(envId, sideRef.threadId) to ThreadListItemMetadata(
                threadId = HostScopedThreadId.format(envId, sideRef.threadId),
                environmentId = envId,
                isSideChat = true,
                sideChatOfThreadId = sideRef.threadId,
                canOperate = true,
                canArchive = true,
            ),
        )
        val selfChrome = headerProjection(sideRef, ThreadUiState(hasSnapshot = true), ws, metadata = selfMeta)
        assertFalse((selfChrome.sideChat as ThreadSideChatRole.SideChat).hasParent)
        assertEquals(1, nav.stack.size)
    }

    private fun launchInScope(scope: CoroutineScope, block: suspend () -> Unit) {
        scope.launch { block() }
    }

    private class FakeThreadActionsClient(
        private val createResult: Pair<CoreActionResult, String?>,
        private val archiveResult: CoreActionResult,
        private val mergeResult: CoreActionResult,
    ) : GoatCoreClient by PreviewGoatCoreClient(),
        ThreadExtendedActionsClient,
        ThreadControlOperationsClient {
        val createdSideChats = mutableListOf<Pair<String, String?>>()
        val archivedCalls = mutableListOf<Pair<String, Boolean>>()
        val mergeBackCalls = mutableListOf<Triple<String, String, String?>>()

        override suspend fun createSideChat(threadId: String, prompt: String?): Pair<CoreActionResult, String?> {
            createdSideChats += threadId to prompt
            return createResult
        }

        override suspend fun setThreadArchived(threadId: String, archived: Boolean): CoreActionResult {
            archivedCalls += threadId to archived
            return archiveResult
        }

        override suspend fun mergeBack(threadId: String, targetThreadId: String, runId: String?): CoreActionResult {
            mergeBackCalls += Triple(threadId, targetThreadId, runId)
            return mergeResult
        }

        override suspend fun goalControl(threadId: String, action: GoalControlAction) = CoreActionResult.Accepted
        override suspend fun persistenceControl(threadId: String, action: PersistenceControlAction, expectedRunId: String) = CoreActionResult.Accepted
        override suspend fun restoreThreadWorkspace(threadId: String, mode: WorkspaceRestoreMode) = CoreActionResult.Accepted
        override suspend fun changeThreadWorkspace(
            threadId: String,
            workspaceStrategy: ThreadWorkspaceStrategy,
            expectedWorktreePath: NullableGuard<String>,
            expectedBranch: NullableGuard<String>,
        ) = CoreActionResult.Accepted
        override suspend fun editQueuedInput(threadId: String, inputId: String, text: String, expectedQueueRevision: Long?) = CoreActionResult.Accepted
        override suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>, expectedQueueRevision: Long?) = CoreActionResult.Accepted
        override suspend fun promoteQueuedToSteer(threadId: String, inputId: String) = CoreActionResult.Accepted
        override suspend fun stopHeldTurn(threadId: String, nativeTurnId: String) = CoreActionResult.Accepted
        override suspend fun revertCheckpoint(threadId: String, restoreFiles: Boolean, turn: Int?, undo: Boolean) = CoreActionResult.Accepted
        override suspend fun approveWorktreeScript(threadId: String, expectedRunId: String, expectedDigest: String) = CoreActionResult.Accepted
        override suspend fun resyncItem(environmentId: String?, subId: String, itemId: String) = CoreActionResult.Accepted
        override suspend fun resumeQueue(threadId: String, expectedQueueRevision: Long?) = CoreActionResult.Accepted
        override suspend fun stopAgents(threadId: String, targets: List<StopAgentTargetSpec>) = CoreActionResult.Accepted
        override suspend fun getTurnItem(threadId: String, itemId: String, runId: String?) = CoreValueResult.Success(JSONObject())
        override suspend fun setMachineInterest(environmentId: String?, machineNodeId: String, machineName: String, level: MachineInterestLevel) = CoreActionResult.Accepted
    }
}
