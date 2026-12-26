package si.goat.mobile

import android.Manifest
import android.app.Application
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.TextLayoutResult
import java.io.File
import java.time.Duration
import java.util.Locale
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowDialog
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTextAppearance
import si.goat.mobile.designsystem.theme.GoatTextAppearanceStore
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.botStatusLine
import si.goat.mobile.features.bots.chat.GoatBotBotTone
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFindMatches
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotGroupPosition
import si.goat.mobile.features.bots.chat.GoatBotPeekActivityItem
import si.goat.mobile.features.bots.chat.GoatBotProseRow
import si.goat.mobile.features.bots.chat.GoatBotUserBubble
import si.goat.mobile.features.bots.chat.GoatBotViewModelHolder
import si.goat.mobile.features.bots.chat.goatBotRichContentScope
import si.goat.mobile.features.bots.BotRosterCore
import si.goat.mobile.features.bots.tab.BotsRosterContent
import si.goat.mobile.features.bots.tab.localizedBotStatus
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.voice.live.AndroidLiveVoiceAudioEngine
import si.goat.mobile.features.voice.live.HostBackedLiveVoiceSessionController
import si.goat.mobile.features.voice.live.LiveVoiceAudioFocusController
import si.goat.mobile.features.voice.live.LiveVoiceAudioRoute
import si.goat.mobile.features.voice.live.LiveVoiceAudioRouteListener
import si.goat.mobile.features.voice.live.LiveVoiceCallEntry
import si.goat.mobile.features.voice.live.LiveVoiceCallStore
import si.goat.mobile.features.voice.live.LiveVoiceCaptureHardware
import si.goat.mobile.features.voice.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voice.live.LiveVoicePermissionChecker
import si.goat.mobile.features.voice.live.LiveVoicePlaybackHardware
import si.goat.mobile.features.voice.live.LiveVoiceV2ByokStore
import si.goat.mobile.features.voice.live.LiveVoiceV2SessionState
import si.goat.mobile.features.voice.live.LiveVoiceV2StateHolder
import si.goat.mobile.features.voice.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketTransport
import si.goat.mobile.features.voice.live.LiveVoiceWsFrame
import si.goat.mobile.features.voice.live.rememberLiveVoiceCallEntry
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .23 lane A2: bot chat, bot list and Live Voice. Tests drive the shipped screens and the live client. */
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h900dp", application = Application::class)
class Beta23BotsVoiceTest {
    private val previousLocale: Locale = Locale.getDefault()
    private val bridge = FakeNativeClientBridge()
    private val lines = JSONArray()
    private val cleanups = ArrayDeque<() -> Unit>()
    private lateinit var viewModel: GoatBotFullViewModel
    private val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
    private var controller: ActivityController<ComponentActivity>? = null

    @Before
    fun setUp() {
        Locale.setDefault(Locale.US)
        GoatTextAppearanceStore.resetForTests()
    }

    @After
    fun tearDown() {
        controller?.pause()?.stop()?.destroy()
        while (cleanups.isNotEmpty()) cleanups.removeLast().invoke()
        LiveVoiceCallStore.Default.end()
        GoatTextAppearanceStore.resetForTests()
        ShadowLooper.idleMainLooper()
        Locale.setDefault(previousLocale)
    }

    // ---- harness ----

    /** Robolectric never draws, and a change inside a list is laid out while drawing, so each step lays out by hand. */
    private fun idle(count: Int = 12) = repeat(count) {
        ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS)
        if (controller != null) roots().forEach { it.measureAndLayoutForTest() }
    }

    /** The live client and the audio engine also work on threads of their own, so this waits for them, bounded. */
    private fun until(what: String, done: () -> Boolean) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!done() && System.nanoTime() < deadline) {
            idle(1)
            Thread.yield()
        }
        assertTrue(what, done())
    }

    private fun roots(): List<ViewRootForTest> {
        val found = LinkedHashSet<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) found.add(view)
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        walk(controller!!.get().window.decorView)
        ShadowDialog.getShownDialogs().filter { it.isShowing }.mapNotNull { it.window?.decorView }.forEach(::walk)
        android.view.inspector.WindowInspector.getGlobalWindowViews().forEach(::walk)
        return found.toList()
    }

    private fun nodes(): List<SemanticsNode> = roots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }

    private fun SemanticsNode.shownText(): List<String> = config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }

    private fun SemanticsNode.labels(): List<String> = shownText() + config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    private fun texts(): List<String> = nodes().flatMap { it.labels() }

    private fun shows(part: String) = texts().any { part in it }

    private fun tap(label: String) {
        var node: SemanticsNode? = nodes().lastOrNull { label in it.labels() }
        assertNotNull("No '$label' on screen; saw ${texts()}", node)
        while (node != null && node.config.getOrNull(SemanticsActions.OnClick) == null) node = node.parent
        assertNotNull("'$label' has no click action", node)
        node!!.config[SemanticsActions.OnClick].action!!.invoke()
        idle(24)
    }

    private fun show(content: @Composable () -> Unit) {
        controller?.pause()?.stop()?.destroy()
        controller = null
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().also { controller = it }.get()
        activity.setContent { GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator) { content() } } }
        idle(24)
    }

    private fun line(seq: Int, type: String) =
        JSONObject().put("v", 1).put("seq", seq).put("at", "2026-12-22T00:%02d:00Z".format(seq)).put("type", type)

    private fun reply(seq: Int, text: String) = line(seq, "item.completed").put("runId", "run-$seq")
        .put("item", JSONObject().put("id", "msg-$seq").put("type", "assistant_message").put("text", text))

    private fun emit(frame: JSONObject) {
        bridge.emitInboundFrame("env-1", "sock-1", frame.toString())
        idle()
    }

    private fun subscriptions() = bridge.sentSubscriptions.filter {
        it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD && JSONObject(it.paramsJson!!).getString("threadId") == "thr-bot"
    }

    private fun openChat(newest: String) {
        bridge.rpcResponder = { req ->
            if (req.method == "read_page") true to JSONObject().put("lines", lines).put("hasMore", false).toString() else true to "{}"
        }
        val live = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = Dispatchers.Main.immediate)
        // The app reaches the live client through this wrapper, which forwards bot calls one by one.
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate).also { cleanups.addLast(it::cancel) }
        val client = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.DEV, cutoverState = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.NoLegacyData), underlyingProvider = { live },
            scope = scope, ioDispatcher = Dispatchers.Main.immediate,
        )
        emit(JSONObject().put("type", "phone_hello").put("environmentId", "env-1"))
        emit(
            JSONObject().put("type", "bot_changed").put("subId", "cards-1").put(
                "bot",
                JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", "thr-bot"),
            ),
        )
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "cards-1"))
        emit(JSONObject().put("type", "host_status").put("contractsVersion", 2).put("maxUploadBytes", 50_000_000))
        viewModel = GoatBotViewModelHolder().forBot(client, "goat", "env-1")
        show {
            GoatBotChatScreen(
                viewModel = viewModel, onBack = {}, onOpenArtifact = null, presenceClient = client, canOpenThread = { _, _ -> true }, onOpenThread = { _, _ -> },
                richContentScope = goatBotRichContentScope(client, null, navigator, viewModel),
            )
        }
        until("the chat shows $newest") { shows(newest) }
        idle(24)
    }

    // ---- RM-02: instructions for the agent stay out of what a person reads ----

    private val browser = "<context kind=\"capability\" id=\"capability_browser\">\nUse the browser tools.\n</context>"

    private fun envelope(entries: String) = "<goat_context version=\"1\">\n$entries\n</goat_context>"

    private val leaky = listOf(
        "sent as usual" to "[Capability: Browser; ref=capability_browser] open the page\n\n${envelope(browser)}",
        "with an entry this app does not know" to
            "[Capability: Browser; ref=capability_browser] open the page\n\n" +
            envelope("$browser\n<context kind=\"thread\" id=\"t\">\nx\n</context>"),
        "without a marker" to "open the page\n\n${envelope(browser)}",
        "cut short" to "[Capability: Browser; ref=capability_browser] open the page\n\n<goat_context version=\"1\">\n<context kind=\"capa",
        "marker only" to "[Capability: Browser; ref=capability_browser] open the page",
    )

    private fun assertClean(what: String, shown: List<String>) {
        assertTrue("$what: the person's words stay: $shown", shown.any { "open the page" in it })
        for (raw in listOf("goat_context", "[Capability:", "<context", "ref=capability")) {
            assertFalse("$what shows '$raw': $shown", shown.any { raw in it })
        }
    }

    @Test
    fun rm02_aSentCapabilityNeverShowsItsMarkerOrInstructions() {
        for ((what, text) in leaky.filterNot { (what, _) -> what == "cut short" }) {
            val entry = GoatBotEntry.User("u-1", text, 1L, GoatBotDelivery.SENT)
            show { GoatBotUserBubble(entry = entry, botName = "GOAT Bot", showReceipt = false) }
            assertClean("bubble $what", texts())
            assertClean("find $what", listOf(GoatBotFindMatches.searchableText(entry)))
        }
    }

    @Test
    fun rm02_wordsAboutTheTagAreThePersonsOwn() {
        val own = listOf(
            "What does <goat_context version= mean in the log?",
            "Look:\n<goat_context version=\"1\"> is the tag, then my question",
            "Look:\n" + envelope(browser) + "\nWhy is this in my message?",
            "Look:\n~~~\n" + envelope(browser) + "\n~~~",
        )
        for (text in own) assertEquals(text, GoatBotFindMatches.searchableText(GoatBotEntry.User("u-1", text, 1L, GoatBotDelivery.SENT)))
    }

    @Test
    fun rm02_aTaskPreviewShowsNoInstructionsEither() {
        for ((what, text) in leaky) {
            val rows = JSONArray().put(
                JSONObject().put("taskId", "t-1").put("title", "Work").put("state", "working")
                    .put("activityPreview", JSONArray().put(JSONObject().put("key", "m").put("text", text))),
            )
            val task = LiveGoatBotFullSupport.parseWorkTasks(JSONObject().put("rows", rows).toString(), "env-1").single()
            assertClean("preview $what", task.activityPreview.filterIsInstance<GoatBotPeekActivityItem.Message>().map { it.text })
        }
    }

    // ---- UX-02: NO_REPLY is not a preview ----

    @Test
    fun ux02_silentSessionResultDoesNotHideTheAnswer() {
        val runs = si.goat.mobile.core.rpc.BotAnsweredRuns
        val thread = "silent-result"
        try {
            runs.record(thread, listOf(
                JSONObject().put("seq", 1).put("type", "run.started").put("runId", "r"),
                JSONObject().put("seq", 2).put("type", "user.notified").put("runId", "r")
                    .put("kind", "result").put("source", "session").put("text", "`NO_REPLY`"),
                JSONObject().put("seq", 3).put("type", "user.notified").put("runId", "r")
                    .put("kind", "result").put("source", "session").put("text", ":mark[NO_REPLY]{rank=1}"),
            ))
            assertFalse(runs.isLiveRunAnswered(thread))
        } finally {
            runs.forget(thread)
        }
    }

    private fun bot(answer: String?) = BotRosterEntry("b", "Helper", purpose = "Watches CI", hasSession = true, latestAnswer = answer)

    @Test
    fun ux02_aSilentTurnFallsBackToThePurpose() {
        assertFalse(si.goat.mobile.core.rpc.Beta18NoReplySuppression.isSuppressedSettledAssistant("HEARTBEAT_OK"))
        assertEquals("(NO_REPORT)", botStatusLine(bot("(NO_REPORT)"), "Studio", 0L).subtitle)
        val silent = listOf(":mark[NO_REPLY]{rank=1}", "HEARTBEAT_OK", "**HEARTBEAT_OK**", "(`HEARTBEAT_OK`)", "- `NO_REPLY`", "- `NO_REPORT`", "`NO_REPORT`", "NO_REPLY", "no_reply", "`NO_REPLY`", "**NO_REPLY**", "\"NO_REPLY\".", "[SILENT]", "[SILENT] nothing new", "NOTHING_TO_DO",
            "```\nNO_REPLY\n```", "- NO_REPLY", "No response needed.")
        for (answer in silent) {
            assertEquals(answer, "Watches CI", botStatusLine(bot(answer), "Studio", 0L).subtitle)
        }
        show { androidx.compose.material3.Text(localizedBotStatus(bot("NO_REPLY"), "Studio", 0L).subtitle) }
        assertEquals(listOf("Watches CI"), texts())
        assertEquals("NO_REPLY is what the host sends", botStatusLine(bot("NO_REPLY is what the host sends"), "Studio", 0L).subtitle)
        assertEquals("Build is green", botStatusLine(bot("**Build** is green"), "Studio", 0L).subtitle)
    }

    // ---- RM-14: an open fence while the reply streams ----

    @Test
    fun rm14_anOpenChartWaitsWhileTheReplyStreams() {
        val open = "Here it is\n\n```chart-json\n{\"type\":\"bar\",\"data\":[{\"la"
        show { RichMarkdownDocument(markdown = open, streaming = true) }
        val waiting = nodes().flatMap { it.shownText() }
        show { RichMarkdownDocument(markdown = open, streaming = false) }
        val failed = nodes().flatMap { it.shownText() }
        assertNotEquals("The two states look different", waiting, failed)
        show { GoatBotProseRow(open, "GOAT Bot", GoatBotBotTone.REPLY, false, GoatBotGroupPosition.SINGLE, isStreaming = true) }
        assertEquals(waiting, nodes().flatMap { it.shownText() })
        show { GoatBotProseRow(open, "GOAT Bot", GoatBotBotTone.REPLY, false, GoatBotGroupPosition.SINGLE, isStreaming = false) }
        assertEquals(failed, nodes().flatMap { it.shownText() })
    }

    // ---- UX-03: long replies fold ----

    private fun longReply() = (1..60).joinToString("\n\n") { "Paragraph $it of a long reply" }

    private fun card(id: String) = nodes().first { it.config.getOrNull(SemanticsProperties.TestTag) == "goat-bot-reply-card-$id" }

    /** Every reply card on screen with its top and height, for failure messages. */
    private fun layout(): List<String> = nodes().mapNotNull { node ->
        node.config.getOrNull(SemanticsProperties.TestTag)?.takeIf { "reply-card" in it }?.let { "$it top ${node.positionInRoot.y} height ${node.size.height}" }
    } + texts().filter { it.startsWith("Show ") }

    @Test
    fun ux03_aLongReplyFoldsAndOpensWithoutMovingItsStart() {
        // Enough history to fill the screen: a list with room above its oldest message closes that room first.
        repeat(20) { lines.put(reply(2 + it, "Short one $it")) }
        lines.put(reply(30, longReply())).put(reply(31, "After it"))
        openChat("After it")
        assertEquals("Only the long reply folds", 1, texts().count { it == "Show more" })
        val top = card("msg-30").positionInRoot.y
        val folded = card("msg-30").size.height
        val before = layout()
        tap("Show more")
        assertTrue("It opens: $before to ${layout()}", card("msg-30").size.height > folded * 3)
        assertEquals("Its first line stays under the reader's eyes", top, card("msg-30").positionInRoot.y, 2f)
        emit(JSONObject().put("type", "thread_event").put("threadId", "thr-bot").put("line", reply(32, "A newer message")))
        idle(20)
        assertEquals("A new message does not pull the reader away", top, card("msg-30").positionInRoot.y, 2f)
        nodes().first { it.config.getOrNull(SemanticsActions.ScrollToIndex) != null }.config[SemanticsActions.ScrollToIndex].action!!.invoke(0)
        idle(24)
        tap("Show less")
        assertEquals(1, texts().count { it == "Show more" })
    }

    @Test
    fun ux03_shortRepliesAndRepliesWithAChartOrPictureNeverFold() {
        val filler = longReply()
        lines.put(reply(2, "Short one"))
            .put(reply(3, "$filler\n\n```chart-json\n{\"type\":\"bar\"}\n```"))
            .put(reply(4, "$filler\n\n![shot](https://example.test/a.png)"))
            .put(reply(5, "After it"))
        openChat("After it")
        assertFalse("${texts()}", shows("Show more"))
    }

    @Test
    @Config(qualifiers = "ko-rKR-w411dp-h900dp")
    fun ux03_theFoldIsTranslated() {
        Locale.setDefault(Locale.KOREA)
        lines.put(reply(2, longReply())).put(reply(3, "After it"))
        openChat("After it")
        tap("더 보기")
        assertTrue("${texts()}", shows("접기") || shows("간단히 보기"))
    }

    @Test
    fun everyLanguageHasEveryNewString() {
        val res = listOf("src/main/res", "app/src/main/res").map(::File).first(File::isDirectory)
        fun names(folder: String) = Regex("""<string name="([^"]+)">(.+)</string>""")
            .findAll(File(res, "$folder/strings_b23_bots.xml").readText()).map { it.groupValues[1] }.toList()
        val english = names("values")
        assertTrue(english.isNotEmpty())
        listOf("de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh").forEach { assertEquals(it, english, names("values-$it")) }
    }

    // ---- Live-QA #7: the bot list follows Text Size ----

    private fun fontSize(label: String): Float {
        val node = nodes().first { label in it.shownText() }
        val results = mutableListOf<TextLayoutResult>()
        node.config[SemanticsActions.GetTextLayoutResult].action!!.invoke(results)
        return results.single().layoutInput.style.fontSize.value
    }

    @Test
    fun qa7_botNamesAndPreviewsFollowTheTextSize() {
        val bots = listOf(BotRosterEntry("goat", "Main bot", isMain = true)) + (1..4).map {
            BotRosterEntry("b$it", "Helper $it", hasSession = true, latestAnswer = "Preview $it")
        } + BotRosterEntry("busy", "Busy one", hasSession = true, working = true)
        fun sizes(): List<Float> {
            show {
                BotsRosterContent(
                    sections = BotRosterCore.sections(bots, listOf("goat"), showAll = true), computer = "Studio", nowMs = 0L, showAll = true,
                    onOpen = {}, onPin = {}, onUnpin = {}, onToggleShowAll = {},
                )
            }
            return listOf("Main bot", "Helper 1", "Preview 1", "Working · Studio").map(::fontSize)
        }
        val normal = sizes()
        assertEquals("The default size is unchanged", listOf(14f, 16f, 13f, 13f), normal)
        GoatTextAppearanceStore.publish(RuntimeEnvironment.getApplication()) { GoatTextAppearance(textSizePt = 22) }
        assertEquals(listOf(19f, 22f, 18f, 18f), sizes())
    }

    // ---- E2E-22: a relayed bot chat comes back after an outage ----

    private class MemoryStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean { map[key] = value; return true }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    @Test
    fun e2e22_aRelayedBotChatSubscribesAgainAfterItsHubWasUnreachable() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val store = MemoryStore().apply {
            putString(
                LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
                JSONArray().put(
                    JSONObject().put("environmentId", "desk").put("label", "Desk").put("nodeId", "node-desk")
                        .put("remoteNoisePubB64", "IiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiI=").put("deviceId", "dev-desk")
                        .put("relays", JSONArray().put("wss://relay.example.test")).put("direct", JSONArray()),
                ).toString(),
            )
        }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store, ioDispatcher = dispatcher,
            clockMs = { 1_766_000_000_000L + testScheduler.currentTime },
        )
        var pageReads = 0
        bridge.rpcResponder = { req ->
            when (req.method) {
                "list_bots" -> true to JSONObject().put(
                    "bots",
                    JSONArray().put(JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", "thr-hub")),
                ).toString()
                "read_page" -> {
                    pageReads += 1
                    true to JSONObject().put("lines", JSONArray().put(reply(2, "Hello"))).put("hasMore", false).toString()
                }
                else -> true to "{}"
            }
        }
        runCurrent()
        val socket = bridge.openedManagedSockets.last { it.first == "desk" }.second.socketId
        bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "desk", socketId = socket,
                connected = true, attachmentEpoch = 1L, closeCode = null, revision = 1L,
            ),
        )
        runCurrent()
        fun frame(json: JSONObject) {
            bridge.emitInboundFrame("desk", socket, json.toString())
            runCurrent()
        }
        fun fleet(seq: Int, state: String) = frame(
            JSONObject().put("type", "fleet_summary").put("subId", "fleet").put("seq", seq).put(
                "machines",
                JSONArray().put(JSONObject().put("machine", JSONObject().put("nodeId", "hub").put("name", "Hub")).put("state", state)),
            ),
        )
        fun subscriptions() = bridge.sentSubscriptions.filter {
            it.topic == LiveGoatCoreClient.TOPIC_SUBSCRIBE_THREAD && JSONObject(it.paramsJson!!).getString("threadId") == "thr-hub"
        }
        try {
            fleet(1, "online")
            frame(
                JSONObject().put("type", "host_status").put("contractsVersion", 2).put(
                    "poolOwner",
                    JSONObject().put("clusterId", "cls").put("generation", "2").put("rosterRevision", "4").put("nodeId", "hub")
                        .put("phase", "ready").put("roster", JSONObject().put("goat", "goat")),
                ).put("poolMain", JSONObject().put("nodeId", "hub").put("botId", "goat")),
            )
            val service = client.goatBotFull("goat", "hub")
            service.loadSnapshot()
            var updates = 0
            backgroundScope.launch(dispatcher) { service.observeUpdates().collect { updates += 1 } }
            runCurrent()
            assertEquals("One subscription when the chat opens", 1, subscriptions().size)
            assertEquals("hub", JSONObject(subscriptions().single().paramsJson!!).getJSONObject("machine").getString("nodeId"))
            service.loadSnapshot()
            assertEquals("Loading again keeps it", 1, subscriptions().size)

            val first = client.runtime.threadSubIdsByScopedId["hub::thr-hub"]?.second
            assertNotNull("The recovery must know this subscription", first)
            frame(JSONObject().put("type", "error").put("subId", first).put("code", "remote_unreachable").put("message", "Hub is offline"))
            advanceTimeBy(1_100L)
            runCurrent()
            assertEquals("It subscribes again by itself", 2, subscriptions().size)

            fleet(2, "offline")
            fleet(3, "online")
            assertTrue("The Hub's return brings the chat back at once", subscriptions().size >= 3)
            updates = 0
            frame(
                JSONObject().put("type", "thread_event").put("subId", client.runtime.threadSubIdsByScopedId.getValue("hub::thr-hub").second)
                    .put("machine", JSONObject().put("nodeId", "hub").put("name", "Hub")).put("threadId", "thr-hub")
                    .put("line", reply(3, "Back again")),
            )
            val shown = client.runtime.threadFlows.getValue("hub::thr-hub").value!!.items.map { it.body }
            assertTrue("New replies arrive live: $shown", "Back again" in shown && updates > 0)

            client.setActiveThreadPresence("hub", "thr-hub")
            client.clearActiveThreadPresence("hub", "thr-hub")
            assertNull("Covering the chat stops following it", client.runtime.threadSubIdsByScopedId["hub::thr-hub"])
            client.setActiveThreadPresence("hub", "thr-hub")
            service.refreshFromLocalState()
            assertNotNull("Coming back follows it again", client.runtime.threadSubIdsByScopedId["hub::thr-hub"])
        } finally {
            client.disconnectHost("desk")
            client.runtime.scope.cancel()
        }
    }

    @Test
    fun e2e22_aChatFollowsItsThreadAgainAfterHomeCoveredIt() {
        lines.put(reply(2, "Hello"))
        openChat("Hello")
        val opened = subscriptions().size
        viewModel.openHomeSheet()
        idle(24)
        viewModel.closeHomeSheet()
        idle(24)
        assertEquals("It subscribes again", opened + 1, subscriptions().size)
        emit(JSONObject().put("type", "thread_event").put("threadId", "thr-bot").put("line", reply(3, "While you were back")))
        until("a new reply arrives") { shows("While you were back") }
    }

    // ---- E2E-24: the call ends with its machine ----

    private fun workspace(vararg ids: String): WorkspaceSnapshot = PreviewGoatCoreClient().workspace.value.copy(
        hosts = ids.map { HostConnectionSummary(it, "Computer $it", ConnectionRouteKind.PEN_RELAY, "", isActive = false, isOnline = true) },
    )

    @Test
    fun e2e24_removingTheComputerEndsItsCall() {
        val hosts = MutableStateFlow(workspace("env-1", "env-2"))
        val client = object : GoatCoreClient by PreviewGoatCoreClient() {
            override val workspace = hosts
        }
        val store = LiveVoiceCallStore().also { cleanups.addLast(it::end) }
        lateinit var entry: LiveVoiceCallEntry
        show { entry = rememberLiveVoiceCallEntry(client, "env-1", "thread:thr_1", "Release notes", store) }
        entry.open()
        idle()
        assertNotNull(store.call.value)
        hosts.value = workspace("env-1")
        idle()
        assertNotNull("Another computer's removal changes nothing", store.call.value)
        hosts.value = workspace("env-1").let { it.copy(hosts = it.hosts.map { host -> host.copy(isOnline = false) }) }
        idle()
        assertNotNull("A computer that is only offline keeps the call, which reconnects", store.call.value)
        hosts.value = workspace("env-2")
        idle()
        assertNull("The computer is gone, so is the call", store.call.value)
        assertNull(store.ended.value)
    }

    // ---- E2E-12: another app takes the audio for good ----

    private class Focus : LiveVoiceAudioFocusController {
        @Volatile var requests = 0
        @Volatile var grants = true
        @Volatile var lost: ((Boolean) -> Unit)? = null
        override fun requestFocus(onFocusLost: (permanent: Boolean) -> Unit, onFocusGained: () -> Unit): Boolean {
            lost = onFocusLost
            requests += 1
            return grants
        }
        override fun abandonFocus() = Unit
    }

    /** Hears one chunk, then blocks like a quiet microphone until it is stopped. */
    private class Microphone : LiveVoiceCaptureHardware {
        override val audioSessionId = 7
        private val heard = AtomicBoolean()
        private val stopped = CountDownLatch(1)
        override fun startRecording() = Unit
        override fun readPcm16(buffer: ByteArray, offset: Int, length: Int): Int {
            if (heard.compareAndSet(false, true)) return length
            stopped.await(10, TimeUnit.SECONDS)
            return -1
        }
        override fun stopRecording() = stopped.countDown()
        override fun release() = stopped.countDown()
    }

    private object Speaker : LiveVoicePlaybackHardware {
        override val sampleRateHz = 24_000
        override fun play() = Unit
        override fun writePcm16(pcm16Bytes: ByteArray) = pcm16Bytes.size
        override fun pauseAndFlush() = Unit
        override fun release() = Unit
    }

    private class Socket : LiveVoiceWebSocketConnection {
        override val incomingFrames: Flow<LiveVoiceWsFrame> = MutableSharedFlow()
        override suspend fun sendText(payload: String) = true
        override suspend fun sendAudio(pcm16Bytes: ByteArray) = true
        override suspend fun close(code: Int, reason: String) = Unit
    }

    private object Http : LiveVoiceHttpTransport {
        private const val FEATURES =
            """"canType":true,"canSaveSummary":false,"workScopes":["thread"],"playbackFeedback":true,"observations":[]"""

        override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?) = LiveVoiceHttpResponse(
            200,
            if (path.endsWith("/capabilities")) {
                "{$FEATURES,\"transports\":[\"gemini_pcm\"],\"providers\":[\"gemini\"]}".toByteArray()
            } else {
                (
                    "{\"sessionId\":\"sess_1\",\"epoch\":\"ep_1\",\"scopeRevision\":1,\"acceptedFeatures\":{$FEATURES}," +
                        "\"media\":{\"kind\":\"gemini_pcm\",\"format\":\"pcm16\",\"sampleRateHz\":24000},\"expiresAt\":1900000000000}"
                    ).toByteArray()
            },
        )
    }

    private fun liveCall(focus: Focus): LiveVoiceV2StateHolder {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val wire = LiveVoiceV2WireClient(Http, object : LiveVoiceWebSocketTransport {
            override suspend fun connect(path: String): LiveVoiceWebSocketConnection = Socket()
        })
        val byok = LiveVoiceV2ByokStore(MemoryStore())
        val engine = AndroidLiveVoiceAudioEngine(
            permissionChecker = object : LiveVoicePermissionChecker {
                override suspend fun requestRecordAudioPermission() = true
            },
            captureFactory = { Microphone() }, echoCancelerFactory = { null }, playbackFactory = { null }, audioFocus = focus,
        )
        val holder = LiveVoiceV2StateHolder(wireClient = wire, byokStore = byok, audioBridge = engine, scope = scope)
        cleanups.addLast { holder.dispose(); scope.cancel() }
        HostBackedLiveVoiceSessionController("thread:thr_1", wire, byok, scope, holder).start()
        until("the call connects") { holder.state.value.sessionState == LiveVoiceV2SessionState.LISTENING }
        return holder
    }

    @Test
    fun e2e12_losingTheAudioForGoodShowsAMutedMicrophone() {
        val focus = Focus()
        val holder = liveCall(focus)
        until("focus is requested") { focus.lost != null }
        until("the microphone is heard") { holder.state.value.inputLevel >= 0f && !holder.state.value.isMuted }
        focus.lost!!(false)
        idle()
        assertFalse("A short interruption does not mute", holder.state.value.isMuted)
        focus.lost!!(true)
        idle()
        assertTrue("The microphone is off, so the call says so", holder.state.value.isMuted)
        assertTrue("The call itself goes on", holder.state.value.isActive)

        val before = focus.requests
        holder.toggleMute()
        until("Unmuting asks for the audio again, or replies stay silent") { focus.requests > before }
        assertFalse(holder.state.value.isMuted)
    }

    @Test
    fun e2e12_anUnmuteAndroidRefusesNeverShowsALiveMicrophone() {
        val focus = Focus()
        val holder = liveCall(focus)
        until("focus is requested") { focus.lost != null }
        focus.lost!!(true)
        idle()
        focus.grants = false
        val before = focus.requests
        holder.toggleMute()
        until("Unmuting asks for the audio") { focus.requests > before }
        until("The other app keeps the audio, so nothing is heard and the call says so") { holder.state.value.isMuted }
        focus.grants = true
        holder.toggleMute()
        until("The next try works") { focus.requests > before + 1 }
        idle()
        assertFalse(holder.state.value.isMuted)
    }

    @Test
    fun e2e12_aReplyThatCannotGetTheAudioShowsAMutedMicrophone() {
        val focus = Focus().apply { grants = false }
        val muted = AtomicBoolean()
        val engine = AndroidLiveVoiceAudioEngine(
            permissionChecker = object : LiveVoicePermissionChecker {
                override suspend fun requestRecordAudioPermission() = true
            },
            captureFactory = { Microphone() }, echoCancelerFactory = { null }, playbackFactory = { Speaker }, audioFocus = focus,
        )
        cleanups.addLast(engine::releaseAll)
        engine.setRouteListener(object : LiveVoiceAudioRouteListener {
            override fun onRouteChanged(route: LiveVoiceAudioRoute) = Unit
            override fun onHeadsetLost(playsAloud: Boolean) = Unit
            override fun onAudioTaken() = muted.set(true)
        })
        assertTrue(engine.startCapture(16_000) { _, _ -> })
        assertFalse("The microphone works without the focus", muted.get())
        engine.playAudioChunk(ByteArray(320))
        until("The refused reply silences the microphone, so the call says so") { muted.get() }
    }

    // ---- E2E-25: Take Photo asks for the camera ----

    @Test
    fun e2e25_takePhotoAsksForTheCameraAndExplainsARefusal() {
        val app = RuntimeEnvironment.getApplication()
        shadowOf(app).denyPermissions(Manifest.permission.CAMERA)
        shadowOf(app.packageManager).setSystemFeature(android.content.pm.PackageManager.FEATURE_CAMERA_ANY, true)
        lines.put(reply(2, "Hello"))
        openChat("Hello")
        // An open menu asks for frames without end. Paced frames let the looper come to rest.
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
        tap("Add to message")
        tap("Take Photo")
        val activity = controller!!.get()
        val asked = shadowOf(activity).lastRequestedPermission
        assertNotNull("The camera permission is requested first", asked)
        assertEquals(listOf(Manifest.permission.CAMERA), asked!!.requestedPermissions.toList())
        activity.onRequestPermissionsResult(asked.requestCode, asked.requestedPermissions, intArrayOf(android.content.pm.PackageManager.PERMISSION_DENIED))
        idle(24)
        assertTrue("${texts()}", shows("Camera access needed"))
        tap("Open Settings")
        val opened = generateSequence { shadowOf(activity).nextStartedActivity }.map { it.action }.toList()
        assertTrue("$opened", android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS in opened)
    }

    // ---- UX-12: a tap on the chat finishes the Hangul syllable ----

    @Test
    fun ux12_aTapOnTheChatLeavesTheFieldAndKeepsTheOpenSyllable() {
        lines.put(reply(2, "Hello there"))
        openChat("Hello there")
        fun field() = nodes().last { it.config.getOrNull(SemanticsActions.SetText) != null }
        field().config[SemanticsActions.RequestFocus].action!!.invoke()
        idle()
        assertEquals(true, field().config[SemanticsProperties.Focused])
        val view = roots().first().let { it as View }
        val input = view.onCreateInputConnection(EditorInfo())
        assertNotNull(input)
        input!!.commitText("안녕", 1)
        input.setComposingText("하", 1)
        idle()
        val at = nodes().last { node -> node.labels().any { "Hello there" in it } }.boundsInWindow.center
        val down = android.os.SystemClock.uptimeMillis()
        for ((action, time) in listOf(MotionEvent.ACTION_DOWN to down, MotionEvent.ACTION_UP to down + 40)) {
            ShadowLooper.idleMainLooper(time - down, TimeUnit.MILLISECONDS)
            MotionEvent.obtain(down, time, action, at.x, at.y, 0).also { controller!!.get().window.decorView.dispatchTouchEvent(it) }.recycle()
        }
        idle()
        assertEquals("The field lets go, as in a thread", false, field().config[SemanticsProperties.Focused])
        assertEquals("안녕하", viewModel.uiState.value.composerText)
    }
}
