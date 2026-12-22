package si.goat.mobile

import android.graphics.Bitmap
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.util.Locale
import kotlin.math.abs
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsIndexPageResult
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.list.ComposeTestScreen
import si.goat.mobile.features.threads.list.ManualUnreadThreads
import si.goat.mobile.features.threads.list.ThreadHostAccessStore
import si.goat.mobile.features.threads.list.ThreadListV2Entry
import si.goat.mobile.features.threads.list.ThreadListV2Input
import si.goat.mobile.features.threads.list.ThreadListV2LaunchChildState
import si.goat.mobile.features.threads.list.ThreadListV2LaunchGroupRow
import si.goat.mobile.features.threads.list.ThreadListV2LaunchMoreRow
import si.goat.mobile.features.threads.list.ThreadsBotsFoldHold
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsViewModel
import si.goat.mobile.features.threads.list.buildThreadListV2Partition
import si.goat.mobile.features.threads.list.deriveLaunchPagesIndex
import si.goat.mobile.features.threads.list.threadGroupsIndex
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.registerWorkspaceDestinations
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Beta .23 lane A8: what stands above the threads and how it folds, as React Native
 * (`HomeScreen.tsx:938-945`, `ThreadListBotsFold.tsx`, `thread-list-v2-group-rows.tsx`) and web
 * (`ThreadGroupSections.tsx`, `notifications/coordinator.ts`) do it.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [35], qualifiers = "en-w411dp-h891dp-xhdpi", application = android.app.Application::class)
class Beta23ThreadsTopCollapseParityTest {
    private lateinit var originalLocale: Locale
    private lateinit var colors: GoatColorTokens

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
        reset()
    }

    @After
    fun tearDown() {
        Locale.setDefault(originalLocale)
        reset()
    }

    private fun reset() {
        ThreadHostAccessStore.clearForTesting()
        ManualUnreadThreads.resetForTesting()
        HostLiveFeatureFrameBus.clearForTesting()
        ApplicationProvider.getApplicationContext<android.app.Application>()
            .getSharedPreferences("goat2_thread_group_folds", android.content.Context.MODE_PRIVATE).edit().clear().commit()
    }

    private fun speakKorean(night: String = "notnight") {
        RuntimeEnvironment.setQualifiers("ko-w411dp-h891dp-$night-xhdpi")
        Locale.setDefault(Locale.KOREA)
    }

    // ---- fixtures ----

    private class ListClient(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
        threads: List<ThreadSummary>,
        metadata: List<ThreadListItemMetadata>,
    ) : GoatCoreClient by base, ThreadsListClient by base, ThreadsListActionsClient by base, LiveViewHostRpc {
        val live = MutableStateFlow(
            base.workspace.value.copy(isOffline = false, isLoading = false, threads = threads, hosts = listOf(HOST), bots = emptyList()),
        )
        val cards = MutableStateFlow(metadata.associateBy { it.threadId })
        val rpcCalls = mutableListOf<Pair<String, JSONObject>>()
        val topics = mutableListOf<String>()

        override val workspace: StateFlow<WorkspaceSnapshot> get() = live
        override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> get() = cards
        override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> = MutableStateFlow(emptyList())

        override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest) =
            CoreValueResult.Success(ThreadsIndexPageResult(threads = live.value.threads))

        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
            rpcCalls += method to JSONObject(params.toString())
            return CoreValueResult.Success("{}")
        }

        override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String {
            topics += topic
            return topic
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
    }

    private fun thread(
        id: String,
        title: String,
        status: ThreadListStatus = ThreadListStatus.READY,
        children: Int = 0,
        childrenRunning: Int = 0,
        project: String = "goat2",
        pinned: Boolean = false,
        runStartedAt: Long? = null,
    ) = ThreadSummary(
        id = "env_1::$id", title = title, projectName = project, environmentName = "jun’s MacBook Pro",
        updatedRelativeLabel = "1m", environmentId = "env_1", threadStatus = status, updatedEpochMs = NOW,
        isRunning = status == ThreadListStatus.WORKING, childrenTotal = children, childrenRunning = childrenRunning,
        isPinned = pinned, activeRunStartedAtMs = runStartedAt, providerId = "codex",
    )

    private fun meta(thread: ThreadSummary, launchedBy: String? = null, isBotCoding: Boolean = false) = ThreadListItemMetadata(
        threadId = thread.id, environmentId = thread.environmentId, status = thread.threadStatus ?: ThreadListStatus.READY,
        launchedByThreadId = launchedBy, launchedByEnvironmentId = launchedBy?.let { "env_1" }, launchedByKind = launchedBy?.let { "launch" },
        botWorkKind = if (isBotCoding) "coding" else null, hasActiveRun = thread.isRunning,
    )

    private fun client(vararg threads: ThreadSummary, metadata: List<ThreadListItemMetadata> = threads.map { meta(it) }) =
        ListClient(threads = threads.toList(), metadata = metadata)

    private fun screen(client: ListClient): ComposeTestScreen {
        val model = ThreadsViewModel(client, CoroutineScope(UnconfinedTestDispatcher()))
        val navigator = GoatNavigator(
            GoatNavigationState(),
            GoatDestinationRegistry().apply {
                registerWorkspaceDestinations(client, ThreadDraftStore(), isPreviewDemoActive = false, lastOpenedThreadId = { null })
            },
        )
        val content: @Composable () -> Unit = {
            colors = GoatTheme.colors
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                ThreadsScreen(coreClient = client, onOpenPairing = null, onOpenThread = {}, viewModel = model)
            }
        }
        return ComposeTestScreen(content)
    }

    private fun sendGroups(vararg groups: JSONObject) = HostLiveFeatureFrameBus.dispatch(
        "env_1",
        JSONObject().put("type", "thread_groups").put("subId", "subscribe_thread_groups")
            .put("groups", JSONArray().apply { groups.forEach(::put) }),
    )

    private fun group(id: String, title: String, vararg members: String) = JSONObject()
        .put("groupId", id).put("title", title).put("ownerMachine", "node_1").put("createdBy", "person")
        .put("rollbackOnEmpty", false).put("position", 0).put("revision", 1L)
        .put("createdAt", "2026-12-22T00:00:00Z").put("updatedAt", "2026-12-22T00:00:00Z")
        .put(
            "members",
            JSONArray().apply {
                members.forEach { put(JSONObject().put("machineId", "node_1").put("threadId", it).put("role", "member")) }
            },
        )

    private fun event(sequence: Long, threadId: String, kind: String) = JSONObject()
        .put("eventId", "e$sequence").put("botId", "bot_1").put("botName", "GOAT").put("threadId", threadId)
        .put("kind", kind).put("sequence", sequence).put("generation", 1).put("occurredAt", "2199-01-01T00:00:00Z")

    private fun sendAttention(events: List<JSONObject>, gap: JSONObject? = null) = HostLiveFeatureFrameBus.dispatch(
        "env_1",
        JSONObject().put("type", "attention").put("subId", "subscribe_attention")
            .put("events", JSONArray().apply { events.forEach(::put) }).apply { gap?.let { put("gap", it) } },
    )

    // ---- bot attention ----

    @Test
    fun botAttentionDrawsNothingAboveTheThreadsAndIsNotAskedFor() {
        val waiting = thread("thr_1", "Needs a yes", status = ThreadListStatus.APPROVAL)
        val client = client(waiting)
        screen(client).use { screen ->
            screen.awaitText("Needs a yes")
            val before = screen.texts()
            sendAttention(
                (1L..25L).map { event(it, "thr_unknown_$it", "failed") } + event(26, "thr_1", "approval"),
                gap = JSONObject().put("from", 27).put("to", 40),
            )
            screen.settle()
            assertEquals("Attention events change nothing in the list", before, screen.texts())
        }
        assertEquals(listOf("subscribe_thread_groups"), client.topics)
    }

    // ---- thread groups ----

    @Test
    fun withoutAGroupNothingAboutGroupsStandsAboveTheThreads() {
        fun check() = screen(client(thread("thr_1", "Parser"))).use { screen ->
            screen.awaitText("Parser")
            val before = screen.texts()
            sendGroups()
            screen.settle()
            assertEquals(before, screen.texts())
            assertFalse("${screen.texts()}", screen.texts().any { "group" in it.lowercase() || "그룹" in it })
        }
        check()
        reset()
        speakKorean()
        check()
    }

    @Test
    fun theRowMenuMakesTheFirstGroup() {
        val client = client(thread("thr_1", "Parser"))
        screen(client).use { screen ->
            sendGroups()
            screen.awaitText("Parser")
            screen.longPress("Parser")
            screen.tap("Move to group")
            screen.tap("New group with this thread")
            screen.type("Release")
            screen.tap("Create")
        }
        val request = client.rpcCalls.single { it.first == "orchestration_change" }.second.getJSONObject("request")
        assertEquals("create_group", request.getString("op"))
        assertEquals("Release", request.getJSONObject("input").getString("title"))
    }

    @Test
    fun groupsStandAfterPriorityWithoutANewGroupButton() {
        val waiting = thread("thr_1", "Needs a yes", status = ThreadListStatus.APPROVAL)
        val idle = thread("thr_2", "Loose end", pinned = true)
        screen(client(waiting, idle)).use { screen ->
            sendGroups(group("g1", "Release train"))
            screen.settle()
            val order = listOf("Priority (1)", "Needs a yes", "Release train", "Loose end")
            assertEquals(order, order.sortedBy { screen.boundsOf(it).top })
            assertFalse("${screen.texts()}", "New group" in screen.texts())
        }
    }

    @Test
    fun withoutPriorityTheGroupsStandRightAfterTheBotsFold() {
        val fold = ThreadListV2Entry.BotsFoldHeader(count = 1, runningThreadKeys = listOf("k"), expanded = false)
        fun entries(vararg threads: ThreadSummary) = listOf(fold) + buildThreadListV2Partition(
            ThreadListV2Input(threads = threads.toList(), metadataByThreadId = threads.associate { it.id to meta(it) }, nowEpochMs = NOW),
        ).entries
        assertEquals(1, threadGroupsIndex(entries(thread("a", "A"))))
        assertEquals("The bots fold, the header and its thread", 3, threadGroupsIndex(entries(thread("a", "A", status = ThreadListStatus.APPROVAL))))
        assertEquals(1, threadGroupsIndex(listOf(fold)))
        assertEquals(0, threadGroupsIndex(emptyList()))
    }

    // ---- child threads ----

    private fun foldEntry(vararg states: ThreadListV2LaunchChildState) = ThreadListV2Entry.LaunchGroupRow(
        parentKey = "env_1:env_1::thr_1", depth = 0, label = "12 threads", states = states.toList(), expanded = false, disabled = false,
    )

    /** The columns of [bitmap] that hold a pixel of [color], in dp. */
    private fun columnsOf(bitmap: Bitmap, color: Color): List<Float> {
        val wanted = color.toArgb()
        fun near(a: Int, b: Int, shift: Int) = abs((a shr shift and 0xFF) - (b shr shift and 0xFF)) <= 1
        val pixels = IntArray(bitmap.width * bitmap.height).also { bitmap.getPixels(it, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height) }
        return (0 until bitmap.width)
            .filter { x -> (0 until bitmap.height).any { y -> pixels[y * bitmap.width + x].let { p -> near(p, wanted, 16) && near(p, wanted, 8) && near(p, wanted, 0) } } }
            .map { it / DENSITY }
    }

    @Test
    fun theChildFoldIsOnePlainLineWithItsDotsAtTheRightEdge() {
        val finished = ThreadListV2LaunchChildState.FINISHED
        ComposeTestScreen {
            colors = GoatTheme.colors
            Column { ThreadListV2LaunchGroupRow(entry = foldEntry(finished, finished, finished), onToggle = { _, _ -> }) }
        }.use { screen ->
            val bitmap = screen.capture()
            val dots = columnsOf(bitmap, colors.statusOnline)
            assertEquals("The last dot ends at the 20 dp gutter", 391f, dots.max(), 1.5f)
            assertEquals("Three 6 dp dots 2 dp apart", 22f, dots.max() - dots.min(), 1.5f)
            assertEquals("No pill border", emptyList<Float>(), columnsOf(bitmap, colors.border))
            assertEquals("A thin line", 30f, screen.boundsOf("12 threads").height / DENSITY, 1f)
        }
    }

    @Test
    fun theChildFoldDrawsUpToEightDotsFromTheHostsCounts() {
        fun states(thread: ThreadSummary) = buildThreadListV2Partition(
            ThreadListV2Input(
                threads = listOf(thread), metadataByThreadId = mapOf(thread.id to meta(thread)), nowEpochMs = NOW,
                launchPages = deriveLaunchPagesIndex(listOf(thread), emptyMap()),
            ),
        ).entries.filterIsInstance<ThreadListV2Entry.LaunchGroupRow>().single().states
        val working = ThreadListV2LaunchChildState.WORKING
        val finished = ThreadListV2LaunchChildState.FINISHED
        assertEquals(List(7) { working } + finished, states(thread("a", "A", children = 627, childrenRunning = 7)))
        assertEquals(List(3) { working } + List(2) { finished }, states(thread("b", "B", children = 5, childrenRunning = 3)))
    }

    @Test
    fun aTapOnTheChildFoldListsTheChildrenInPlace() {
        val parent = thread("thr_1", "Launcher")
        val child = thread("thr_2", "Work it started")
        screen(client(parent, child, metadata = listOf(meta(parent), meta(child, launchedBy = "thr_1")))).use { screen ->
            screen.awaitText("1 thread")
            assertFalse("Folded first", "Work it started" in screen.texts())
            screen.tap("1 thread")
            assertTrue("Listed under the line", screen.boundsOf("Work it started").top >= screen.boundsOf("1 thread").bottom)
            assertEquals("One 16 dp step deeper", 16f, (screen.boundsOf("Work it started").left - screen.boundsOf("Launcher").left) / DENSITY, 0.6f)
            screen.tap("1 thread")
            assertFalse("Work it started" in screen.texts())
        }
    }

    @Test
    fun theMoreLineSpeaksTheAppsLanguage() {
        fun texts() = ComposeTestScreen {
            ThreadListV2LaunchMoreRow(entry = ThreadListV2Entry.LaunchMoreRow("k", 0, 40), onShowMore = {})
        }.use { it.texts() }
        assertTrue("${texts()}", "+25 more" in texts())
        speakKorean()
        assertTrue("${texts()}", "25개 더 보기" in texts())
    }

    // ---- bots fold ----

    private fun botWork(id: String = "thr_bot", title: String = "Fix the relay") =
        thread(id, title, status = ThreadListStatus.WORKING, runStartedAt = NOW - 65_000)

    @Test
    fun theBotsFoldShowsAGreenDotPerRunAndItsRowsAFaceButNoTimer() {
        val bot = botWork()
        val idle = thread("thr_1", "Parser")
        screen(client(bot, idle, metadata = listOf(meta(bot, isBotCoding = true), meta(idle)))).use { screen ->
            screen.awaitText("Bots · 1 running")
            assertTrue("The dot has the online colour", columnsOf(screen.capture(), colors.statusOnline).any { it > 380f })
            assertFalse("Fix the relay" in screen.texts())
            screen.tap("Bots, 1 running")
            val texts = screen.texts()
            assertTrue("$texts", "Fix the relay" in texts && "GOAT" in texts)
            assertEquals("Only the idle thread shows a time", listOf("1m"), texts.filter { Regex("\\d+[smh]( .*)?|\\d+:\\d+").matches(it) })
            val row = screen.boundsOf("Fix the relay")
            val drawn = screen.capture().let { Bitmap.createBitmap(it, 0, row.top.toInt(), it.width, row.height.toInt()) }
            val face = columnsOf(drawn, colors.foreground).filter { it < 45f }
            assertTrue("GOAT's face stands before the title, not a dot: $face", face.min() >= 20f && face.max() <= 40f && face.max() - face.min() > 12f)
        }
    }

    /** RN reads every thread for the fold (`threadListBotsFoldRows.ts:11-24`), and a bot launches most of its coding work. */
    @Test
    fun codingWorkABotLaunchedIsInTheFoldAndNowhereElse() {
        val session = thread("goat-bot-session:main", "GOAT")
        val launched = botWork("thr_launched")
        val nested = botWork("thr_nested", title = "Check the relay")
        val idle = thread("thr_1", "Parser")
        val metadata = listOf(
            meta(session).copy(isBotSession = true), meta(launched, launchedBy = "goat-bot-session:main", isBotCoding = true),
            meta(nested, launchedBy = "thr_launched", isBotCoding = true), meta(idle),
        )
        screen(client(session, launched, nested, idle, metadata = metadata)).use { screen ->
            screen.awaitText("Bots · 2 running")
            assertFalse("${screen.texts()}", "Fix the relay" in screen.texts() || "Check the relay" in screen.texts())
            screen.tap("Bots, 2 running")
            for (title in listOf("Fix the relay", "Check the relay", "Parser")) assertEquals("$title in ${screen.texts()}", 1, screen.texts().count { it == title })
        }
    }

    @Test
    fun onlyBotWorkStillSaysThatThereAreNoThreads() {
        val bot = botWork()
        screen(client(bot, metadata = listOf(meta(bot, isBotCoding = true)))).use { screen ->
            screen.awaitText("Bots · 1 running")
            assertTrue("${screen.texts()}", "No threads yet" in screen.texts())
        }
    }

    @Test
    fun aBotBetweenTwoTurnsKeepsItsPlaceInTheFold() = runTest {
        val bot = botWork()
        val client = client(bot, metadata = listOf(meta(bot, isBotCoding = true)))
        val model = ThreadsViewModel(
            client,
            CoroutineScope(backgroundScope.coroutineContext + StandardTestDispatcher(testScheduler)),
            clockEpochMs = { NOW + testScheduler.currentTime },
        )
        fun isFolded() = model.uiState.value.listItems.any { it is ThreadListV2Entry.BotsFoldHeader }
        fun setRunning(isRunning: Boolean) {
            val at = NOW + testScheduler.currentTime + 1
            val next = if (isRunning) {
                bot.copy(updatedEpochMs = at)
            } else {
                bot.copy(isRunning = false, threadStatus = ThreadListStatus.READY, activeRunStartedAtMs = null, updatedEpochMs = at)
            }
            client.cards.value = mapOf(bot.id to meta(next, isBotCoding = true))
            client.live.update { it.copy(threads = listOf(next)) }
        }
        settle(5_000)
        assertTrue(isFolded())
        setRunning(false)
        settle(1_500)
        assertTrue("Between two turns the line stays", isFolded())
        setRunning(true)
        settle(5_000)
        assertTrue(isFolded())
        setRunning(false)
        settle(4_000)
        assertFalse("It leaves by itself once the run stays over", isFolded())
    }

    @Test
    fun aRunThatEndedWhileTheTabWasHiddenIsNotHeld() {
        val bot = botWork()
        val ended = bot.copy(isRunning = false, threadStatus = ThreadListStatus.READY)
        fun ThreadsBotsFoldHold.held(thread: ThreadSummary, at: Long) = observe(listOf(thread), mapOf(thread.id to meta(thread, isBotCoding = true)), NOW + at)
        val hold = ThreadsBotsFoldHold()
        assertEquals(emptySet<String>(), hold.held(bot, 0))
        assertEquals(setOf(bot.id), hold.held(ended, 100))
        assertEquals(2_500L, hold.nextReleaseMs)
        assertEquals("The clock was set back", emptySet<String>(), hold.held(ended, -3_600_000))
        hold.held(bot, 200)
        hold.forget()
        assertEquals("It ended while the tab was hidden", emptySet<String>(), hold.held(ended, 300))
        assertEquals(null, hold.nextReleaseMs)
    }

    private fun TestScope.settle(ms: Long) {
        advanceTimeBy(ms)
        runCurrent()
    }

    // ---- renders ----

    /** Writes the reported screen in light and dark for a person to look at. Set A8_RENDER_DIR to run it. */
    @Test
    fun rendersTheReportedScreen() {
        val out = System.getenv("A8_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        assumeTrue("set A8_RENDER_DIR to write the renders", out != null)
        out!!.mkdirs()
        val bots = listOf(botWork(title = "릴레이 재연결 수정"), botWork(id = "thr_bot2", title = "베타 빌드 확인"))
        val scene = listOf(
            thread("thr_1", "근데 디자인이 좀 잡히긴했는데 aside 화면", ThreadListStatus.WORKING, children = 627, childrenRunning = 7),
            thread("thr_2", "~/developer/new/700* 에 ima2-gen 폴더", ThreadListStatus.WORKING, children = 5, childrenRunning = 3),
            thread("thr_3", "ocx 유휴 상태 CPU 과점유 원인", ThreadListStatus.APPROVAL, children = 3, childrenRunning = 1, project = "opencodex"),
            thread("thr_4", "GOAT2GOAT", pinned = true),
            thread("thr_5", "릴리스 노트 정리"),
        )
        val children = (1..3).map { thread("thr_c$it", "하위 작업 $it", if (it == 1) ThreadListStatus.WORKING else ThreadListStatus.READY) }
        val metadata = scene.map { meta(it) } + children.map { meta(it, launchedBy = "thr_3") } + bots.map { meta(it, isBotCoding = true) }
        for (night in listOf("notnight", "night")) for (hasGroup in listOf(false, true)) {
            reset()
            speakKorean(night)
            screen(ListClient(threads = scene + children + bots, metadata = metadata)).use { screen ->
                sendGroups(*if (hasGroup) arrayOf(group("g1", "릴리스 준비", "thr_4", "thr_5")) else emptyArray())
                sendAttention(listOf(event(1, "thr_x", "finished"), event(2, "thr_y", "finished"), event(3, "thr_z", "failed")))
                screen.settle()
                fun write(name: String) = File(out, "$name-$night.png").outputStream().use { screen.capture().compress(Bitmap.CompressFormat.PNG, 100, it) }
                write(if (hasGroup) "groups" else "folded")
                if (!hasGroup) {
                    screen.tap("봇, 2개 실행 중")
                    screen.tap("스레드 3")
                    write("unfolded")
                }
            }
        }
    }

    private companion object {
        const val NOW = 1_800_000_000_000L
        const val DENSITY = 2f
        val HOST = HostConnectionSummary(
            id = "env_1", name = "jun’s MacBook Pro", routeKind = ConnectionRouteKind.PEN_RELAY, endpointSummary = "", isActive = true, isOnline = true,
        )
    }
}
