package si.goat.mobile

import android.content.Context
import android.content.res.Configuration
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.FfiBotSessionEnvelope
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.RustWave2BotSessionAdapter
import si.goat.mobile.features.bots.chat.GoatBotActiveWorkItem
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotHomeActionTarget
import si.goat.mobile.features.bots.chat.GoatBotHomeSettingsAndComputers
import si.goat.mobile.features.bots.chat.GoatBotLiveStatus
import si.goat.mobile.features.bots.chat.GoatBotLiveStatusResolver
import si.goat.mobile.features.bots.chat.GoatBotMemoryNote
import si.goat.mobile.features.bots.chat.GoatBotRoutine
import si.goat.mobile.features.bots.chat.GoatBotRoutineFormat
import si.goat.mobile.features.bots.chat.GoatBotRoutineRecentRun
import si.goat.mobile.features.bots.chat.GoatBotRoutineRunOutcome
import si.goat.mobile.features.bots.chat.GoatBotRoutineSchedule
import si.goat.mobile.features.bots.chat.GoatBotRoutinesBodyContent
import si.goat.mobile.features.bots.chat.GoatBotWorkSection
import si.goat.mobile.features.bots.chat.GoatBotWorkTask
import si.goat.mobile.features.bots.chat.GoatBotWorkThreadRef
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.openGoatBotHomeTarget
import si.goat.mobile.features.bots.chat.toBotRoutine
import si.goat.mobile.features.liveview.overlay.Wave11FBoardBinding
import si.goat.mobile.features.liveview.overlay.Wave11FBoardSummary
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRecord
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardRescueClient
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.PrWatchEventKind
import si.goat.mobile.features.threads.detail.PrWatchStatus
import si.goat.mobile.features.threads.detail.ThreadBoardWakeEventRow
import si.goat.mobile.features.threads.detail.ThreadBoardWakeParser
import si.goat.mobile.features.threads.detail.ThreadDeliverySourceResolver
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryCard
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryKind
import si.goat.mobile.features.threads.detail.ThreadPrWatchEventRow
import si.goat.mobile.features.threads.detail.ThreadPrWatchParser
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsCard
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.WorkspaceTab
import java.util.Locale
import java.util.concurrent.TimeUnit

/**
 * Beta .15 real-device parity regression suite covering all 5 iOS Build 16 UX/navigation fixes:
 * 1. GitHub PR Watch (`PrWatchEventRow`) & Board Wake (`BoardWakeEventRow`) compact collapsible cards.
 * 2. Bot Chat Active Work Pill (`GoatBotActiveWorkPill` / `GoatBotLiveStatusFooter`) above composer when `turnRunning == false`.
 * 3. Bot Chat -> Work/Thread -> `< Back` / system Back stack preservation & zero stuck sheet / touch freeze.
 * 4. Bot Home / Settings Sheet RN parity, Routine Unconfirmed Status (amber warning, never green completed), labeled recent-run dots, single tidy action row, Korean L10n.
 * 5. Bot Chat Reply Card Wrapping (`GoatBotReplyCards`) + Top App Bar opaque backdrop separation.
 */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta15PrBoardBotParityTest {

    @After
    fun drainMainLooperBeforeRobolectricReset() {
        // Any test that mutates Compose Snapshot state (e.g. GoatNavigationState) posts
        // GlobalSnapshotManager's continuation onto AndroidUiDispatcher.Main. Drain it before
        // Robolectric resets the main looper so GlobalSnapshotManager is never stranded mid-flight.
        ShadowLooper.idleMainLooper()
    }

    private fun idleFrames(count: Int = 4) {
        repeat(count) { ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS) }
    }

    private fun collectAllSemanticsNodes(activity: ComponentActivity): List<SemanticsNode> {
        val roots = LinkedHashSet<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) roots.add(view)
            if (view is ViewGroup) {
                for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
        }
        walk(activity.window.decorView)
        ShadowDialog.getShownDialogs()
            .filter { it.isShowing }
            .mapNotNull { it.window?.decorView }
            .forEach(::walk)
        return roots.flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    }

    private fun extractTexts(nodes: List<SemanticsNode>): List<String> =
        nodes.mapNotNull { it.config.getOrNull(SemanticsProperties.Text)?.joinToString("") { s -> s.text } }

    private fun extractContentDescriptions(nodes: List<SemanticsNode>): List<String> =
        nodes.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }

    private fun extractTestTags(nodes: List<SemanticsNode>): List<String> =
        nodes.mapNotNull { it.config.getOrNull(SemanticsProperties.TestTag) }

    // ---- Deliverable 1: PR Watch & Board Wake Compact Cards ----

    @Test
    fun d1_prWatchParserStripsBoilerplatePreservesLinksCommentsAndCodeFences() {
        val raw = """
            Update on pull request #6942 (https://github.com/goat-si/goat/pull/6942), which GOAT is watching for you:
            - Checks failed on abc1234:
              - Android unit tests (required) https://github.com/goat-si/goat/actions/runs/999
            - 1 new comment:
              - jun: Please preserve code fences:
                ```kotlin
                val ok = true
                ```
                https://github.com/goat-si/goat/pull/6942#discussion_r1
            - Earlier watch events retained as context:
            - All 12 checks passed on def5678.

            Look into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch first so the thread returns to their inbox.
        """.trimIndent()

        val wake = ThreadPrWatchParser.parse(raw)
        assertNotNull("Expected valid PrWatchWake", wake)
        assertEquals(1, wake!!.items.size)
        val item = wake.items.single()
        assertEquals(6942, item.number)
        assertEquals("https://github.com/goat-si/goat/pull/6942", item.url)
        assertEquals(PrWatchStatus.CHECKS_FAILED, item.status)
        assertFalse(item.stoppedWatching)
        assertEquals(3, item.events.size)

        val failedEvent = item.events[0]
        assertEquals(PrWatchEventKind.CHECKS_FAILED, failedEvent.kind)
        assertEquals("abc1234", failedEvent.commit)
        assertEquals(1, failedEvent.count)
        assertEquals("Android unit tests (required)", failedEvent.details.single().text)
        assertEquals("https://github.com/goat-si/goat/actions/runs/999", failedEvent.details.single().url)

        val commentEvent = item.events[1]
        assertEquals(PrWatchEventKind.COMMENT, commentEvent.kind)
        assertTrue(commentEvent.details.single().text.contains("```kotlin"))
        assertTrue(commentEvent.details.single().text.contains("val ok = true"))
        assertEquals("https://github.com/goat-si/goat/pull/6942#discussion_r1", commentEvent.details.single().url)
        assertFalse("Boilerplate instructions must be stripped", commentEvent.details.single().text.contains("goat_pull_request_unwatch"))

        assertTrue(item.events[2].earlier)
        assertEquals(PrWatchEventKind.CHECKS_PASSED, item.events[2].kind)
        assertEquals(12, item.events[2].count)

        val mergedRaw = "Pull request #6942 (https://github.com/goat-si/goat/pull/6942) was merged, so GOAT stopped watching it."
        val merged = ThreadPrWatchParser.parse(mergedRaw)!!
        assertEquals(PrWatchStatus.MERGED, merged.items.single().status)
        assertTrue(merged.items.single().stoppedWatching)

        // Feed parser + internal delivery classifier route PR watch & Board wake as SYSTEM cards (and hide them in Bot Chat).
        val boardRaw = """
            [board wake] Board brd_thr_123 has event #42 from ios-lane:
            Build 16 shipped cleanly.
            ```sh
            echo ok
            ```
            Call goat_board_read to inspect older events and reply via goat_board_post.
        """.trimIndent()

        val boardParsed = ThreadBoardWakeParser.parse(boardRaw)
        assertNotNull(boardParsed)
        assertEquals("brd_thr_123", boardParsed!!.boardId)
        assertTrue(boardParsed.body.contains("Build 16 shipped cleanly."))
        assertTrue(boardParsed.body.contains("```sh\necho ok\n```"))
        assertFalse("Agent board boilerplate must be stripped", boardParsed.body.contains("goat_board_post"))

        assertEquals(ThreadInternalDeliveryKind.PR_WATCH, ThreadInternalDeliveryClassifier.classify(raw, isSystemRole = true)?.kind)
        assertEquals(ThreadInternalDeliveryKind.BOARD_WAKE, ThreadInternalDeliveryClassifier.classify(boardRaw, isSystemRole = true)?.kind)
        assertTrue(ThreadInternalDeliveryClassifier.isHiddenInBotChat(raw, isSystemRole = true))
        assertTrue(ThreadInternalDeliveryClassifier.isHiddenInBotChat(boardRaw, isSystemRole = true))

        val pageJson = JSONObject().put(
            "lines",
            JSONArray()
                .put(
                    JSONObject().put("seq", 1L).put("type", "item.completed").put(
                        "item",
                        JSONObject().put("id", "m-pr").put("type", "user_message").put("createdBy", "system").put("text", raw),
                    ),
                )
                .put(
                    JSONObject().put("seq", 2L).put("type", "item.completed").put(
                        "item",
                        JSONObject().put("id", "m-board").put("type", "user_message").put("createdBy", "system").put("text", boardRaw),
                    ),
                ),
        ).toString()
        val parsedPage = LiveGoatCoreClientFeedParser.parseThreadPage(pageJson)
        val byId = parsedPage.items.associateBy { it.id }
        assertEquals(ThreadMessageKind.SYSTEM, byId["m-pr"]?.kind)
        assertEquals(ThreadMessageKind.SYSTEM, byId["m-board"]?.kind)
    }

    @Test
    fun d1_prWatchAndBoardWakeRowsRenderCompactAndExpandInCompose() {
        val prWake = ThreadPrWatchParser.parse(
            """
            Update on pull request #7010 (https://github.com/goat-si/goat/pull/7010), which GOAT is watching for you:
            - All 25 checks passed on a1b2c3d.

            Look into each item and act on it as your task requires. This PR stays linked and watched, so do not link, watch, or list it again. End your turn when you are done, and GOAT wakes you on the next change. When you hand the work back to the user, call goat_pull_request_unwatch first so the thread returns to their inbox.
            """.trimIndent(),
        )!!
        val boardWake = ThreadBoardWakeParser.parse(
            "[board wake] Board brd_thr_99 has event #5:\nReady for Android Beta 15 QA.",
        )!!

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    Column {
                        ThreadPrWatchEventRow(
                            id = "pr-1",
                            wake = prWake,
                            timestampLabel = "14:20",
                            onCopy = {},
                            onOpenUrl = {},
                            onOpenThreadLink = null,
                        )
                        ThreadBoardWakeEventRow(
                            id = "bw-1",
                            wake = boardWake,
                            timestampLabel = "14:21",
                            onCopy = {},
                            onOpenThreadLink = null,
                        )
                    }
                }
            }
            idleFrames(4)

            val nodes = collectAllSemanticsNodes(controller.get())
            val texts = extractTexts(nodes)
            assertTrue("Collapsed PR watch row must show summary for PR #7010", texts.any { it.contains("#7010") })
            assertFalse("Boilerplate must never render", texts.any { it.contains("goat_pull_request_unwatch") })
            assertTrue("Board wake row must render quiet Board update header", texts.any { it.contains("Board update") })

            // Expand PR watch row and verify PR link & detail appear.
            val prRow = nodes.first { it.config.getOrNull(SemanticsProperties.TestTag) == "thread-pr-watch-card-pr-1" }
            val prClick = prRow.config.getOrNull(SemanticsActions.OnClick)
            assertNotNull("PR watch card header must have click handler", prClick)
            prClick!!.action?.invoke()
            idleFrames(6)
            val expandedTexts = extractTexts(collectAllSemanticsNodes(controller.get()))
            assertTrue("Expanded PR watch card shows commit hash; got=$expandedTexts", expandedTexts.any { it.contains("a1b2c3d") })
        } finally {
            controller.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }
    }

    // ---- Deliverable 2: Bot Chat Active Work Pill when turnRunning == false ----

    @Test
    fun d2_botChatActiveWorkPillSurfacesWhenTurnIdleAndRoutesSingleVsMultiple() {
        val workerRef = GoatBotWorkThreadRef(environmentId = "env-studio", threadId = "thr-worker-1", title = "Build Android Beta 15")
        val singleTask = GoatBotWorkTask(
            taskId = "task-1",
            title = "Build Android Beta 15",
            section = GoatBotWorkSection.RUNNING,
            statusLabel = "Running",
            threads = listOf(workerRef),
            ownThread = workerRef,
        )
        val idleSnapshotOne = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            activeRunId = null, // turnRunning == false!
            entries = listOf(
                GoatBotEntry.User("u1", "Start the build", 1_000L, GoatBotDelivery.READ, readTimeLabel = "9:00 AM"),
                GoatBotEntry.Bot("b1", "Started background worker.", 2_000L),
            ),
            routines = emptyList(),
            workTasks = listOf(singleTask),
        )

        val resolvedSingle = GoatBotLiveStatusResolver.activeWork(idleSnapshotOne)
        assertEquals(1, resolvedSingle.size)
        assertEquals("thr-worker-1", resolvedSingle.single().worker?.threadId)

        val vmOne = GoatBotFullViewModel(service = PreviewGoatBotFullService(idleSnapshotOne))
        vmOne.load()
        assertTrue(
            "Idle bot with 1 running background task must derive Background live status",
            GoatBotLiveStatusResolver.deriveStatus(vmOne.uiState.value) is GoatBotLiveStatus.Background,
        )

        var openedThread: Pair<String, String>? = null
        val controllerOne = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controllerOne.get().setContent {
                GoatNativeTheme {
                    GoatBotChatScreen(
                        viewModel = vmOne,
                        onBack = {},
                        onOpenArtifact = null,
                        canOpenThread = { _, _ -> true },
                        onOpenThread = { envId, tid -> openedThread = envId to tid },
                    )
                }
            }
            idleFrames(4)

            val nodesOne = collectAllSemanticsNodes(controllerOne.get())
            val pillOne = nodesOne.firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == "goat-bot-active-work-pill" }
            assertNotNull("Active Work pill must render above composer when turnRunning == false", pillOne)
            assertTrue(extractTexts(nodesOne).any { it.contains("Build Android Beta 15") })

            // Tapping 1 active task opens its worker thread directly.
            pillOne!!.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
            idleFrames(4)
            assertEquals("env-studio" to "thr-worker-1", openedThread)
        } finally {
            controllerOne.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }

        // 2+ active tasks -> tapping pill opens Bot Home / Work sheet.
        val secondTask = GoatBotWorkTask(
            taskId = "task-2",
            title = "Run C-Gate Review",
            section = GoatBotWorkSection.RUNNING,
            statusLabel = "Running",
            threads = listOf(GoatBotWorkThreadRef("env-studio", "thr-worker-2", "Run C-Gate Review")),
        )
        val idleSnapshotTwo = idleSnapshotOne.copy(workTasks = listOf(singleTask, secondTask))
        val vmTwo = GoatBotFullViewModel(service = PreviewGoatBotFullService(idleSnapshotTwo))
        vmTwo.load()

        val controllerTwo = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controllerTwo.get().setContent {
                GoatNativeTheme {
                    GoatBotChatScreen(
                        viewModel = vmTwo,
                        onBack = {},
                        onOpenArtifact = null,
                        canOpenThread = { _, _ -> true },
                        onOpenThread = { _, _ -> },
                    )
                }
            }
            idleFrames(4)

            val nodesTwo = collectAllSemanticsNodes(controllerTwo.get())
            assertTrue(extractTexts(nodesTwo).any { it.contains("+1") })
            val pillTwo = nodesTwo.first { it.config.getOrNull(SemanticsProperties.TestTag) == "goat-bot-active-work-pill" }
            pillTwo.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
            idleFrames(4)
            assertTrue("Tapping 2+ active work pill must open Bot Work / Home sheet", vmTwo.uiState.value.homeSheetOpen)
        } finally {
            vmTwo.closeHomeSheet()
            idleFrames(2)
            controllerTwo.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }
    }

    @Test
    fun d2_liveServiceIncludesRunningChildWorkerThreadsInActiveWorkWhenBotIdle() = runTest(UnconfinedTestDispatcher()) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            when (req.method) {
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                "list_bot_work" -> true to JSONObject().put("rows", JSONArray()).toString()
                else -> true to "{}"
            }
        }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1"}""")
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "cards-1")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT Bot")
                        .put("sessionThreadId", "thr-bot-main"),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "card_changed")
                .put("subId", "cards-1")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-child-worker-1")
                        .put("title", "Compile Android APK")
                        .put("botId", "goat")
                        .put("parentThreadId", "thr-bot-main")
                        .put("status", "running"),
                )
                .toString(),
        )
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            JSONObject().put("type", "cards_caught_up").put("subId", "cards-1").toString(),
        )

        val botService = client.goatBotFull(botId = "goat", rosterEnvironmentId = "env-1")
        val loaded = botService.loadSnapshot() as M4CResult.Success<GoatBotFullSnapshot>
        assertNull("Main bot chat turn is idle", loaded.value.activeRunId)
        assertEquals(1, loaded.value.activeWork.size)
        assertEquals("Compile Android APK", loaded.value.activeWork.single().title)
        assertEquals("thr-child-worker-1", loaded.value.activeWork.single().worker?.threadId)
    }

    // ---- Deliverable 3: Bot Chat -> Work/Thread -> Back Stack & Zero Freeze ----

    @Test
    fun d3_openingThreadFromBotChatPushesOntoStackSoBackReturnsToOriginatingBotChat() {
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.GoatBot) {}
            register(GoatRouteName.Thread) {}
        }
        val nav = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})

        val botRoute = GoatRoute.GoatBot(botId = "goat", rosterEnvironmentId = "env-studio")
        assertTrue(nav.selectDetail(botRoute))
        assertEquals(WorkspaceTab.BOTS, nav.selectedTab)
        assertEquals(listOf(botRoute), nav.stack.map { it.route })

        val workThreadRoute = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-studio", "thr-worker-9")))
        assertTrue(openGoatBotHomeTarget(nav, GoatBotHomeActionTarget.OpenThread(workThreadRoute)))

        // Stack MUST preserve originating GoatBot underneath Thread (never wiped by selectDetail)!
        assertEquals(listOf(botRoute, workThreadRoute), nav.stack.map { it.route })
        assertEquals(WorkspaceTab.BOTS, nav.selectedTab)

        // Tapping < Back / system Back returns cleanly to originating Bot Chat!
        assertTrue(nav.goBack())
        assertEquals(listOf(botRoute), nav.stack.map { it.route })
        assertEquals(botRoute, nav.topRoute)
    }

    @Test
    fun d3_openingThreadFromBotHomeSheetDismissesSheetBeforeNavigatingWithZeroFreeze() {
        val workerRef = GoatBotWorkThreadRef("env-studio", "thr-worker-42", "Release QA")
        val snapshot = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = listOf(GoatBotEntry.Bot("b1", "Ready", 1_000L)),
            routines = emptyList(),
            environmentId = "env-studio",
            taskThreadsSupported = true,
            workTasks = listOf(
                GoatBotWorkTask(
                    taskId = "t-42",
                    title = "Release QA",
                    section = GoatBotWorkSection.RUNNING,
                    statusLabel = "Running",
                    threads = listOf(workerRef),
                    ownThread = workerRef,
                ),
            ),
        )
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(snapshot))
        vm.load()
        vm.openHomeSheet()
        vm.openTaskPeek("t-42")

        var sheetOpenAtNavigation: Boolean? = null
        var navigatedTo: Pair<String, String>? = null
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    GoatBotChatScreen(
                        viewModel = vm,
                        onBack = {},
                        onOpenArtifact = null,
                        canOpenThread = { _, _ -> true },
                        onOpenThread = { envId, tid ->
                            sheetOpenAtNavigation = vm.uiState.value.homeSheetOpen
                            navigatedTo = envId to tid
                        },
                    )
                }
            }
            idleFrames(6)

            val goBtn = collectAllSemanticsNodes(controller.get()).firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.Text)?.any { it.text == "Go to thread" } == true
            }
            assertNotNull("Task peek should render Go to thread button", goBtn)
            val clickTarget = goBtn!!.config.getOrNull(SemanticsActions.OnClick)
                ?: goBtn.parent?.config?.getOrNull(SemanticsActions.OnClick)
            assertNotNull("Go to thread button must have a click handler", clickTarget)
            clickTarget!!.action?.invoke()
            idleFrames(6)

            assertFalse("Home sheet MUST be closed after tapping Go to thread", vm.uiState.value.homeSheetOpen)
            assertEquals("Sheet must already be closed before navigation callback runs", false, sheetOpenAtNavigation)
            assertEquals("env-studio" to "thr-worker-42", navigatedTo)
        } finally {
            controller.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }
    }

    // ---- Deliverable 4: Bot Home / Settings Parity, Unconfirmed Routine Status & Korean L10n ----

    @Test
    fun d4_routineUnconfirmedStatusNeverShowsCompletedAndParsesRecentRuns() {
        val rawScheduledJson = JSONObject().put(
            "scheduledTasks",
            JSONArray().put(
                JSONObject()
                    .put("id", "rt-unconfirmed")
                    .put("title", "Nightly Health Check")
                    .put("prompt", "Check fleet status")
                    .put("enabled", true)
                    .put("schedule", JSONObject().put("type", "fixed_time").put("timeOfDay", "09:00"))
                    .put("lastRunStatus", "succeeded")
                    .put("lastRunAt", "2026-12-21T08:00:00Z")
                    .put("lastRunError", "The Hub could not confirm this run before reconnect.")
                    .put(
                        "recentRuns",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("firingId", "f-2")
                                    .put("status", "unconfirmed")
                                    .put("requestedAt", "2026-12-21T08:00:00Z"),
                            )
                            .put(
                                JSONObject()
                                    .put("firingId", "f-1")
                                    .put("status", "completed")
                                    .put("requestedAt", "2026-12-20T08:00:00Z")
                                    .put("completedAt", "2026-12-20T08:01:00Z"),
                            ),
                    ),
            ),
        ).toString()

        val adapter = RustWave2BotSessionAdapter.create()
        val decoded = RustWave2BotSessionAdapter.decodeRoutinesEnvelope(adapter.ingestRoutinesJson("env-1", rawScheduledJson))
        val routine = decoded.single()

        assertEquals(
            "Routine with 'The Hub could not confirm this run...' MUST resolve as UNCONFIRMED, never COMPLETED",
            GoatBotRoutineRunOutcome.UNCONFIRMED,
            GoatBotRoutineFormat.resolveOutcome(routine),
        )
        val lastLine = GoatBotRoutineFormat.lastText(routine, nowMillis = 1_797_841_800_000L)
        assertFalse("Unconfirmed routine must NEVER claim 'completed'", lastLine.lowercase(Locale.US).contains("completed"))
        assertTrue("Unconfirmed routine must show honest unconfirmed text", lastLine.lowercase(Locale.US).contains("unconfirmed"))
        assertEquals(2, routine.recentRuns.size)

        // Truly confirmed completed routine (no error) still resolves as COMPLETED.
        val cleanRoutine = GoatBotRoutine(
            id = "rt-ok",
            title = "Clean Routine",
            prompt = "Ping",
            enabled = true,
            schedule = GoatBotRoutineSchedule.Interval(600_000L),
            nextRunAtMillis = 1_000_000L,
            lastRunAtMillis = 900_000L,
            lastRunLabel = "Completed",
            lastFailed = false,
            lastError = null,
            recentRuns = listOf(GoatBotRoutineRecentRun("f-ok", "completed", requestedAtMillis = 900_000L)),
        )
        assertEquals(GoatBotRoutineRunOutcome.COMPLETED, GoatBotRoutineFormat.resolveOutcome(cleanRoutine))
    }

    @Test
    fun d4_botHomeSheetRendersIdentitySettingsComputersRecentRunsAndKoreanL10n() {
        val unconfirmedRoutine = GoatBotRoutine(
            id = "rt-1",
            title = "Daily Digest",
            prompt = "Summarize commits",
            enabled = true,
            schedule = GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0),
            nextRunAtMillis = 1_700_000_020_000L,
            lastRunAtMillis = 1_699_999_000_000L,
            lastRunLabel = "Completed",
            lastFailed = false,
            lastError = "The Hub could not confirm this run.",
            recentRuns = listOf(
                GoatBotRoutineRecentRun("f-1", "completed", requestedAtMillis = 1_699_990_000_000L),
                GoatBotRoutineRecentRun("f-2", "unconfirmed", requestedAtMillis = 1_699_999_000_000L, error = "The Hub could not confirm this run."),
            ),
        )
        val snapshot = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = emptyList(),
            routines = listOf(unconfirmedRoutine),
            environmentId = "env-studio",
            computersCount = 2,
            selectedModel = ComposerSelection(modelId = "gemini-4-neon", modelLabel = "Gemini Neon"),
            botPurpose = "Coordinates builds and PR reviews.",
            memoryNotes = listOf(GoatBotMemoryNote("n-1", "Keep files under 800 lines", "Today")),
        )
        val vm = GoatBotFullViewModel(
            service = PreviewGoatBotFullService(snapshot),
            clock = { 1_700_000_000_000L },
        )
        vm.load()
        vm.openHomeSheet()

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    GoatBotChatScreen(
                        viewModel = vm,
                        onBack = {},
                        onOpenArtifact = null,
                        onCustomize = {},
                        onPairComputer = {},
                    )
                }
            }
            idleFrames(6)

            val nodes = collectAllSemanticsNodes(controller.get())
            val texts = extractTexts(nodes)
            val tags = extractTestTags(nodes)
            assertTrue("Home sheet must show Bot settings / model / computers entries", texts.any { it.contains("Gemini Neon") })
            assertTrue("Home sheet must show Connected computers section", texts.any { it.contains("Connected computers") })
            assertTrue("Routine row must label recent-run indicator dots", texts.any { it.contains("Recent runs") })
            assertTrue("Unconfirmed routine must render amber warning outcome tag", "routine-outcome-unconfirmed-rt-1" in tags)
            assertFalse("Routine UI must clarify 'Next run due' instead of bare vague copy", texts.any { it == "Next run due" })
            assertTrue("Clarified due copy must appear", texts.any { it.contains("Next run due soon") })
        } finally {
            vm.closeHomeSheet()
            idleFrames(2)
            controller.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }

        // Verify Korean values-ko localization for all new Beta 15 strings.
        val appContext = ApplicationProvider.getApplicationContext<Context>()
        val koRes = appContext.createConfigurationContext(
            Configuration(appContext.resources.configuration).apply { setLocale(Locale.KOREAN) },
        ).resources
        assertEquals("보드 업데이트", koRes.getString(R.string.thread_board_wake_title))
        assertEquals("확인되지 않음", koRes.getString(R.string.bot_routine_status_unconfirmed))
        assertEquals("최근 실행", koRes.getString(R.string.bot_routine_recent_runs))
        assertEquals("곧 실행 예정", koRes.getString(R.string.bot_routine_next_due_soon))
        assertEquals("연결된 컴퓨터", koRes.getString(R.string.bot_home_connected_computers))
        assertEquals("작업 1개 실행 중 · 빌드", koRes.getString(R.string.bot_active_work_single, "빌드"))
    }

    // ---- Deliverable 5: Bot Chat Reply Card Wrapping + Top Bar Backdrop ----

    @Test
    fun d5_botChatWrapsConsecutiveRepliesInDistinctCardsAndHasOpaqueHeaderBackdrop() {
        val snapshot = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = listOf(
                GoatBotEntry.User("u-1", "Give me two updates", 1_000L, GoatBotDelivery.READ, readTimeLabel = "10:00 AM"),
                GoatBotEntry.Bot("b-1", "First bot reply card content.", 2_000L),
                GoatBotEntry.Bot("b-2", "Second consecutive bot reply card content.", 3_000L),
            ),
            routines = emptyList(),
        )
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(snapshot))
        vm.load()

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    GoatBotChatScreen(
                        viewModel = vm,
                        onBack = {},
                        onOpenArtifact = null,
                    )
                }
            }
            idleFrames(6)

            val nodes = collectAllSemanticsNodes(controller.get())
            val tags = extractTestTags(nodes)
            assertTrue("Top app bar must have explicit opaque/scrimmed backdrop container", "goat-bot-header-backdrop" in tags)
            assertTrue("First bot reply must be wrapped in assistant reply card", "goat-bot-reply-card-b-1" in tags)
            assertTrue("Second consecutive bot reply must be wrapped in distinct assistant reply card", "goat-bot-reply-card-b-2" in tags)
        } finally {
            controller.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }
    }

    // ---- Coordinator Addendum: Remote Report, Cross-Thread, PR Watch & Board Wake Tap-to-Open ----

    @Test
    fun addendum_remoteReportAndCrossThreadResolveRealTitlesAcrossMachinesAndNavigateOnTap() {
        val remoteEncodedId = "goat2-remote:macbookpro2:thr_80aa11223344bf3c"
        val threads = listOf(
            ThreadSummary(
                id = "env-hub::$remoteEncodedId",
                title = "iOS Build 16 Release Audit",
                projectName = "goat",
                environmentName = "macbookpro2",
                updatedRelativeLabel = "1m",
                environmentId = "env-hub",
            ),
            ThreadSummary(
                id = "env-mbp::thr_shuffle_99",
                title = "셔플 코디네이터",
                projectName = "goat",
                environmentName = "mbp-hub",
                updatedRelativeLabel = "2m",
                environmentId = "env-mbp",
            ),
        )
        val hosts = listOf(
            HostConnectionSummary(
                id = "env-hub",
                name = "mac-studio",
                routeKind = ConnectionRouteKind.PEN_RELAY,
                endpointSummary = "pen://mac-studio",
                isActive = true,
                isOnline = true,
            ),
            HostConnectionSummary(
                id = "env-mbp",
                name = "mbp-hub",
                routeKind = ConnectionRouteKind.PEN_RELAY,
                endpointSummary = "pen://mbp-hub",
                isActive = false,
                isOnline = true,
            ),
        )

        // 1. Remote report resolves remote-machine encoded thread id to real title & scoped target.
        val resolvedReport = ThreadDeliverySourceResolver.resolve(
            threadId = "thr_80aa11223344bf3c",
            machine = "macbookpro2",
            threads = threads,
            hosts = hosts,
            currentEnvironmentId = "env-hub",
        )
        assertNotNull(resolvedReport)
        assertEquals("iOS Build 16 Release Audit", resolvedReport!!.title)
        assertEquals("env-hub::$remoteEncodedId", resolvedReport.targetThreadId)

        // 2. Cross-thread message resolves real thread title across linked environment ("mbp-hub (uuid)").
        val resolvedCross = ThreadDeliverySourceResolver.resolve(
            threadId = "thr_shuffle_99",
            machine = "mbp-hub (3c8c75d1-921f-40c9-9642-4a7c436875bf)",
            threads = threads,
            hosts = hosts,
            currentEnvironmentId = "env-hub",
        )
        assertNotNull(resolvedCross)
        assertEquals("셔플 코디네이터", resolvedCross!!.title)
        assertEquals("env-mbp::thr_shuffle_99", resolvedCross.targetThreadId)

        // 3. Compose tap-to-open tests for Remote Report, Cross-Thread, PR Watch, and Board Wake cards!
        val parsedReports = ThreadRemoteReportsParser.parse(
            """
            <remote_reports>
            Report 1 from thread "thr_80aa11223344bf3c" on "macbookpro2" ["progress"]: progress
            > Checking iOS simulator run.
            </remote_reports>
            """.trimIndent(),
        )!!
        val crossPresentation = ThreadInternalDeliveryClassifier.classify(
            rawText = """[GOAT: the agent in GOAT thread "thr_shuffle_99" on linked environment "mbp-hub (3c8c75d1-921f-40c9-9642-4a7c436875bf)" sent this message, not the user.]""" + "\n\nPlease inspect remote report navigation.",
            isSystemRole = true,
        )!!
        val prWake = ThreadPrWatchParser.parse(
            "Pull request #6999 (https://github.com/goat-si/goat/pull/6999) was merged, so GOAT stopped watching it.",
        )!!
        val boardWake = ThreadBoardWakeParser.parse(
            "[board wake] Board brd_thr_123 has event #7:\nShipped cleanly.",
        )!!

        val openedThreads = mutableListOf<String>()
        var openedUrl: String? = null
        var openedBoard = false

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    Column {
                        ThreadRemoteReportsCard(
                            parsed = parsedReports,
                            onCopy = {},
                            onOpenThreadLink = { openedThreads.add(it) },
                            resolveSource = { tid, mach ->
                                ThreadDeliverySourceResolver.resolve(tid, mach, threads, hosts, "env-hub")
                            },
                        )
                        ThreadInternalDeliveryCard(
                            id = "ct-1",
                            presentation = crossPresentation,
                            timestampLabel = "21:12",
                            attachments = emptyList(),
                            onCopy = {},
                            onOpenThreadLink = { openedThreads.add(it) },
                            resolveSource = { tid, mach ->
                                ThreadDeliverySourceResolver.resolve(tid, mach, threads, hosts, "env-hub")
                            },
                        )
                        ThreadPrWatchEventRow(
                            id = "pr-nav",
                            wake = prWake,
                            timestampLabel = "21:13",
                            onCopy = {},
                            onOpenUrl = { openedUrl = it },
                            onOpenThreadLink = null,
                        )
                        ThreadBoardWakeEventRow(
                            id = "bw-nav",
                            wake = boardWake,
                            timestampLabel = "21:14",
                            onCopy = {},
                            onOpenThreadLink = null,
                            onOpenBoard = { openedBoard = true },
                        )
                    }
                }
            }
            idleFrames(4)

            val nodes = collectAllSemanticsNodes(controller.get())
            val texts = extractTexts(nodes)
            assertTrue("Remote report card must display real resolved thread title", texts.any { it.contains("iOS Build 16 Release Audit") })
            assertTrue("Cross-thread card must display real resolved thread title", texts.any { it.contains("셔플 코디네이터") })

            val reportOpenBtn = nodes.first { it.config.getOrNull(SemanticsProperties.TestTag) == "remote-report-open-${parsedReports.reports.single().id}" }
            reportOpenBtn.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()

            val crossOpenBtn = nodes.first { it.config.getOrNull(SemanticsProperties.TestTag) == "delivery-open-ct-1" }
            crossOpenBtn.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()

            val prOpenBtn = nodes.first { it.config.getOrNull(SemanticsProperties.TestTag) == "thread-pr-watch-open-pr-nav" }
            prOpenBtn.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()

            val boardOpenBtn = nodes.first { it.config.getOrNull(SemanticsProperties.TestTag) == "thread-board-wake-open-bw-nav" }
            boardOpenBtn.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()

            idleFrames(4)

            assertEquals(
                listOf("env-hub::$remoteEncodedId", "env-mbp::thr_shuffle_99"),
                openedThreads,
            )
            assertEquals("https://github.com/goat-si/goat/pull/6999", openedUrl)
            assertTrue("Tapping board wake open control must open the board", openedBoard)
        } finally {
            controller.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }
    }

    // ---- C-Gate R1 Regressions (P0-1, P1-1..P1-7, P2-1..P2-4) ----

    @Test
    fun r1_p0_rustProjectedRoutineReplyTextAndRawOverlayNeverShowCompletedWhenUnconfirmed() {
        // 1. Simulated Rust UniFFI projection: no top-level lastRunError, error copied into lastRun.replyText / recentRuns[].replyText.
        val rustProjectedPayload = JSONObject().put(
            "routines",
            JSONArray()
                .put(
                    JSONObject()
                        .put("scheduledTaskId", "rt-rust-unconfirmed")
                        .put("title", "Hub Health")
                        .put("prompt", "Check hub")
                        .put("enabled", true)
                        .put("lastRunStatus", "completed")
                        .put(
                            "lastRun",
                            JSONObject()
                                .put("firingId", "f-10")
                                .put("status", "completed")
                                .put("statusLabel", "Completed")
                                .put("replyText", "The Hub could not confirm this run before reconnect."),
                        )
                        .put(
                            "recentRuns",
                            JSONArray().put(
                                JSONObject()
                                    .put("firingId", "f-10")
                                    .put("status", "completed")
                                    .put("replyText", "The Hub could not confirm this run before reconnect."),
                            ),
                        ),
                )
                .put(
                    JSONObject()
                        .put("scheduledTaskId", "rt-rust-clean")
                        .put("title", "Clean Check")
                        .put("prompt", "Ping")
                        .put("enabled", true)
                        .put("lastRunStatus", "completed")
                        .put(
                            "lastRun",
                            JSONObject()
                                .put("firingId", "f-11")
                                .put("status", "completed")
                                .put("statusLabel", "Completed")
                                .put("replyText", "All servers healthy."),
                        ),
                ),
        ).toString()

        val decoded = RustWave2BotSessionAdapter.decodeRoutinesEnvelope(
            FfiBotSessionEnvelope(RustWave2BotSessionAdapter.SCHEMA_VERSION, rustProjectedPayload),
        )
        val unconfirmed = decoded.first { it.id == "rt-rust-unconfirmed" }
        assertEquals(GoatBotRoutineRunOutcome.UNCONFIRMED, GoatBotRoutineFormat.resolveOutcome(unconfirmed))
        assertEquals("Unconfirmed", unconfirmed.lastRunLabel)
        assertEquals(
            GoatBotRoutineRunOutcome.UNCONFIRMED,
            GoatBotRoutineFormat.resolveRecentRunOutcome(unconfirmed.recentRuns.single()),
        )
        // Normal succeeded replyText must stay COMPLETED (never falsely flagged unconfirmed).
        val clean = decoded.first { it.id == "rt-rust-clean" }
        assertEquals(GoatBotRoutineRunOutcome.COMPLETED, GoatBotRoutineFormat.resolveOutcome(clean))

        // 2. Stub Rust adapter that drops top-level lastRunError (exact UniFFI behavior): LiveGoatBotFullSupport overlays rawJson!
        val rawHostJson = JSONObject().put(
            "scheduledTasks",
            JSONArray().put(
                JSONObject()
                    .put("id", "rt-stripped")
                    .put("title", "Nightly Audit")
                    .put("prompt", "Audit")
                    .put("enabled", true)
                    .put("lastRunStatus", "succeeded")
                    .put("lastRunAt", "2026-12-21T08:00:00Z")
                    .put("lastRunError", "The Hub could not confirm this run before reconnect."),
            ),
        ).toString()
        val strippingAdapter = object : RustWave2BotSessionAdapter by RustWave2BotSessionAdapter.create() {
            override fun ingestRoutinesJson(environmentId: String, rawJson: String): FfiBotSessionEnvelope {
                val stripped = JSONObject().put(
                    "routines",
                    JSONArray().put(
                        JSONObject()
                            .put("scheduledTaskId", "rt-stripped")
                            .put("title", "Nightly Audit")
                            .put("prompt", "Audit")
                            .put("enabled", true)
                            .put("lastRunStatus", "succeeded")
                            .put("lastRunAt", "2026-12-21T08:00:00Z"),
                    ),
                ).toString()
                return FfiBotSessionEnvelope(RustWave2BotSessionAdapter.SCHEMA_VERSION, stripped)
            }
        }
        val overlaid = LiveGoatBotFullSupport.parseRoutines(rawHostJson, strippingAdapter, "env-1").single()
        assertEquals(GoatBotRoutineRunOutcome.UNCONFIRMED, GoatBotRoutineFormat.resolveOutcome(overlaid))
        assertEquals("Unconfirmed", overlaid.lastRunLabel)
        assertTrue(overlaid.lastError?.contains("could not confirm") == true)
    }

    @Test
    fun r1_p1_1_2_realHostBoardWakesStripBoilerplateAndGateOpenBoardOnMatchingBoard() {
        val deliveryWake = ThreadBoardWakeParser.parse(
            "[board wake] Board brd_live_1 has event bev_abc123 for you. Read it with board.read.",
        )!!
        assertEquals("brd_live_1", deliveryWake.boardId)
        assertEquals("", deliveryWake.body)
        assertEquals("", deliveryWake.summary)

        val waiterWake = ThreadBoardWakeParser.parse(
            "[board wake] Your board.wait on board brd_live_2 has a matching event after seq 3. Read it with board.read.",
        )!!
        assertEquals("brd_live_2", waiterWake.boardId)
        assertEquals("", waiterWake.body)

        val timeoutWake = ThreadBoardWakeParser.parse(
            "[board wake] Your board.wait on board brd_live_3 timed out after seq 3. Read it with board.read.",
        )!!
        assertEquals("brd_live_3", timeoutWake.boardId)
        assertEquals("", timeoutWake.body)

        fun fakeBinding(id: String): Wave11FBoardBinding = object : Wave11FBoardBinding {
            override val boardId: String = id
            override val canWrite: Boolean = true
            override val client: ThreadBoardClient = object : ThreadBoardClient {
                override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
                override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) = BoardWriteResult.Ok
                override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
                override fun reload(boardId: String) {}
            }
            override val rescueClient: BoardRescueClient? = null
            override val summary = MutableStateFlow(Wave11FBoardSummary())
            override fun connect(viewModel: ThreadBoardViewModel): AutoCloseable = AutoCloseable {}
        }

        val boardFlow = MutableStateFlow<Wave11FBoardBinding?>(null)
        var openCount = 0
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    ThreadBoardWakeEventRow(
                        id = "bw-gate",
                        wake = deliveryWake,
                        timestampLabel = "21:30",
                        onCopy = {},
                        onOpenThreadLink = null,
                        onOpenBoard = { openCount++ },
                        boardFlow = boardFlow,
                    )
                }
            }
            idleFrames(4)
            // No board on thread -> open button hidden, no boilerplate leaked!
            var nodes = collectAllSemanticsNodes(controller.get())
            assertFalse("No open-board button when thread has no board", extractTestTags(nodes).contains("thread-board-wake-open-bw-gate"))
            assertFalse("Must never leak Read it with board.read.", extractTexts(nodes).any { it.contains("board.read") })

            // Mismatched board on thread -> open button STILL hidden!
            boardFlow.value = fakeBinding("brd_other")
            idleFrames(4)
            nodes = collectAllSemanticsNodes(controller.get())
            assertFalse("No open-board button when wake boardId != thread boardId", extractTestTags(nodes).contains("thread-board-wake-open-bw-gate"))

            // Matching board -> open button shown and tappable!
            boardFlow.value = fakeBinding("brd_live_1")
            idleFrames(4)
            nodes = collectAllSemanticsNodes(controller.get())
            val openBtn = nodes.firstOrNull { it.config.getOrNull(SemanticsProperties.TestTag) == "thread-board-wake-open-bw-gate" }
            assertNotNull("Open-board button must appear when boardId matches", openBtn)
            openBtn!!.config.getOrNull(SemanticsActions.OnClick)?.action?.invoke()
            idleFrames(2)
            assertEquals(1, openCount)
        } finally {
            controller.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }
    }

    @Test
    fun r1_p1_3_4_remoteWorkerIdPreservedAndObserveUpdatesFiresOnWorkspaceThreadChange() = runTest(UnconfinedTestDispatcher()) {
        // P1-4: buildActiveWork preserves remote-machine scoped worker thread ID and leaves blank title for localized fallback.
        val remoteChild = ThreadSummary(
            id = "env-hub::goat2-remote:macbookpro2:thr_child_99",
            title = "   ",
            projectName = "goat",
            updatedRelativeLabel = "now",
            environmentId = "env-hub",
            environmentName = "macbookpro2",
            botId = "goat",
            parentThreadId = "thr-bot-main",
            isRunning = true,
        )
        val active = LiveGoatBotFullSupport.buildActiveWork(
            workTasks = emptyList(),
            workspaceThreads = listOf(remoteChild),
            botKey = "goat",
            activeRawThreadId = "thr-bot-main",
            effectiveEnvId = "env-hub",
        )
        assertEquals(1, active.size)
        assertEquals("goat2-remote:macbookpro2:thr_child_99", active.single().worker?.threadId)
        assertEquals("", active.single().title)

        // P1-3: LiveGoatBotFullService.observeUpdates() emits when a child worker thread starts on workspaceFlow!
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { req ->
            when (req.method) {
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                "list_bot_work" -> true to JSONObject().put("rows", JSONArray()).toString()
                else -> true to "{}"
            }
        }
        val client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"phone_hello","environmentId":"env-1"}""")
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "bot_changed")
                .put("subId", "cards-1")
                .put(
                    "bot",
                    JSONObject()
                        .put("botId", "goat")
                        .put("role", "main")
                        .put("name", "GOAT Bot")
                        .put("sessionThreadId", "thr-bot-main"),
                )
                .toString(),
        )
        bridge.emitInboundFrame("env-1", "sock-1", """{"type":"cards_caught_up","subId":"cards-1"}""")

        val svc = client.goatBotFull(botId = "goat", rosterEnvironmentId = "env-1")
        svc.loadSnapshot()

        var updateEmitted = false
        val job = launch {
            svc.observeUpdates().first()
            updateEmitted = true
        }
        bridge.emitInboundFrame(
            "env-1",
            "sock-1",
            JSONObject()
                .put("type", "card_changed")
                .put("subId", "cards-1")
                .put(
                    "card",
                    JSONObject()
                        .put("id", "thr-live-worker")
                        .put("title", "Live Background Worker")
                        .put("botId", "goat")
                        .put("parentThreadId", "thr-bot-main")
                        .put("status", "running"),
                )
                .toString(),
        )
        assertTrue("observeUpdates() must emit when a running child worker thread starts", updateEmitted)
        job.cancel()
    }

    @Test
    fun r1_p1_5_6_remoteEncodedHubIsolationAndReactiveWorkspaceTitleUpdate() {
        // P1-5: remote-encoded thread on macbookpro2 hosted via env-hub must NOT pollute candidateMachines with env-hub!
        val hosts = listOf(
            HostConnectionSummary(
                id = "env-hub",
                name = "Mac Studio",
                endpointSummary = "10.0.0.1",
                isActive = true,
                isOnline = true,
                routeKind = ConnectionRouteKind.DIRECT_LAN,
            ),
        )
        val remoteOnlyThread = ThreadSummary(
            id = "env-hub::goat2-remote:macbookpro2:thr_shared_1",
            title = "Remote MBP Thread",
            projectName = "goat",
            updatedRelativeLabel = "1m",
            environmentId = "env-hub",
            environmentName = "Mac Studio",
        )
        val wrongHubMatch = ThreadDeliverySourceResolver.resolve(
            threadId = "thr_shared_1",
            machine = "env-hub",
            threads = listOf(remoteOnlyThread),
            hosts = hosts,
            currentEnvironmentId = "env-hub",
        )
        assertNull("Report for hub env-hub must NOT resolve title from remote macbookpro2 thread", wrongHubMatch?.title)

        // P1-6: ThreadRemoteReportsCard updates reactively when workspaceFlow delivers cards_caught_up!
        val parsed = ThreadRemoteReportsParser.parse(
            """
            <remote_reports>
            Report 1 from thread "thr_80aa11223344bf3c" on "macbookpro2" ["progress"]: progress
            > Building preview APK.
            </remote_reports>
            """.trimIndent(),
        )!!
        fun snapshotOf(threads: List<ThreadSummary>) = WorkspaceSnapshot(
            connectionState = CoreConnectionState.Disconnected,
            activeEnvironmentName = "Mac Studio",
            accountInitial = "J",
            needsYouCount = 0,
            bots = emptyList(),
            threads = threads,
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = hosts,
        )
        val workspaceFlow = MutableStateFlow(snapshotOf(emptyList()))
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                GoatNativeTheme {
                    ThreadRemoteReportsCard(
                        parsed = parsed,
                        onCopy = {},
                        onOpenThreadLink = {},
                        workspaceFlow = workspaceFlow,
                        currentEnvironmentId = "env-hub",
                    )
                }
            }
            idleFrames(4)
            val beforeTexts = extractTexts(collectAllSemanticsNodes(controller.get()))
            assertTrue("Before sync, card shows short ID fallback", beforeTexts.any { it.contains("thr_80aa") })

            workspaceFlow.value = snapshotOf(
                listOf(
                    ThreadSummary(
                        id = "env-hub::goat2-remote:macbookpro2:thr_80aa11223344bf3c",
                        title = "Live Synced Title",
                        projectName = "goat",
                        updatedRelativeLabel = "now",
                        environmentId = "env-hub",
                        environmentName = "macbookpro2",
                    ),
                ),
            )
            idleFrames(4)
            val afterTexts = extractTexts(collectAllSemanticsNodes(controller.get()))
            assertTrue("After workspaceFlow emits, card reactively updates to real title; got=$afterTexts", afterTexts.any { it.contains("Live Synced Title") })
        } finally {
            controller.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }
    }

    @Test
    fun r1_p1_7_p2_2_p2_3_koreanRoutineStringsMemoryCardVisibilityAndRecentRunsPreserved() {
        // P2-3: toBotRoutine preserves recentRuns across local edits.
        val existingRun = GoatBotRoutineRecentRun(firingId = "f-keep", status = "completed", requestedAtMillis = 1_000L)
        val prev = GoatBotRoutine(
            id = "rt-1", title = "Old", prompt = "P", enabled = true,
            schedule = GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0),
            nextRunAtMillis = 5_000L, lastRunAtMillis = 1_000L, lastRunLabel = "Completed",
            lastFailed = false, lastError = null, recentRuns = listOf(existingRun),
        )
        val edited = ScheduledTaskRecord(
            id = "rt-1", environmentId = "env-1", title = "Updated", prompt = "P2",
            enabled = true, schedule = ScheduledTaskSchedule.FixedTime("09:00", null), projectId = "proj-1",
        ).toBotRoutine(prev)
        assertEquals(listOf(existingRun), edited.recentRuns)

        // P1-7 & P2-2: Korean routine formatting has zero English schedule/next/ago leaks AND Memory card shows when only notesCount > 0.
        val baseContext = ApplicationProvider.getApplicationContext<Context>()
        val koConfig = Configuration(baseContext.resources.configuration).apply { setLocale(Locale.KOREAN) }
        val koContext = baseContext.createConfigurationContext(koConfig)
        val now = System.currentTimeMillis()
        val koRoutine = GoatBotRoutine(
            id = "rt-ko",
            title = "아침 브리핑",
            prompt = "요약",
            enabled = true,
            schedule = GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0),
            nextRunAtMillis = now + 2 * 3_600_000L,
            lastRunAtMillis = now - 15 * 60_000L,
            lastRunLabel = "Completed",
            lastFailed = false,
            lastError = null,
            recentRuns = listOf(GoatBotRoutineRecentRun("f-ko", "completed", requestedAtMillis = now - 15 * 60_000L)),
        )
        val notesOnlySnapshot = GoatBotFullSnapshot(
            botName = "GOAT Bot",
            machineName = "Mac Studio",
            isOnline = true,
            entries = emptyList(),
            routines = listOf(koRoutine),
            memoryNotes = listOf(GoatBotMemoryNote("n1", "2026-12-21", "항상 한국어로 답변")),
        )
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(notesOnlySnapshot))
        vm.load()

        val prevLocale = Locale.getDefault()
        Locale.setDefault(Locale.KOREAN)
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            controller.get().setContent {
                androidx.compose.runtime.CompositionLocalProvider(
                    androidx.compose.ui.platform.LocalContext provides koContext,
                ) {
                    GoatNativeTheme {
                        Column {
                            GoatBotHomeSettingsAndComputers(
                                snapshot = notesOnlySnapshot,
                                botName = "GOAT Bot",
                                onOpenSettings = null,
                                onOpenLibrary = {},
                                onPairComputer = null,
                                onManageComputers = null,
                            )
                            GoatBotRoutinesBodyContent(
                                state = vm.uiState.value,
                                viewModel = vm,
                                embedded = true,
                            )
                        }
                    }
                }
            }
            idleFrames(4)
            val texts = extractTexts(collectAllSemanticsNodes(controller.get()))
            assertTrue("P2-2: Memory & notes card must show when notesCount > 0 even without model/purpose; got=$texts", texts.any { it.contains("메모리 및 노트") })
            assertTrue("P1-7: Korean schedule must use 매일; got=$texts", texts.any { it.contains("매일") })
            assertTrue("P1-7: Korean next run must use 다음 실행; got=$texts", texts.any { it.contains("다음 실행") })
            assertTrue("P1-7: Korean ago text must use 분 전; got=$texts", texts.any { it.contains("분 전") })
            assertFalse("P1-7: Must not leak English 'Daily at' in Korean locale", texts.any { it.contains("Daily at") })
            assertFalse("P1-7: Must not leak English 'Next run in' in Korean locale", texts.any { it.contains("Next run in") })
            assertFalse("P1-7: Must not leak English 'm ago' in Korean locale", texts.any { it.contains("m ago") })
        } finally {
            Locale.setDefault(prevLocale)
            controller.pause().stop().destroy()
            ShadowLooper.idleMainLooper()
        }
    }
}
