package si.goat.mobile

import android.os.Handler
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.detail.ThreadPendingJumps
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.GoatWorkspaceApp

/** Bot chats opened by a thread, in the running app against a fake computer. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h2000dp")
class BotThreadRoutingLiveTest {
    private val bridge = FakeNativeClientBridge()
    private val navigation = GoatNavigationState()
    private lateinit var client: LiveGoatCoreClient
    private lateinit var socketId: String
    private var ui: Ui? = null

    /** What the computer answers, by method. */
    private val answers = HashMap<String, (JSONObject) -> String>()

    @After
    fun tearDown() {
        ThreadPendingJumps.requests.value.forEach { (thread, message) -> ThreadPendingJumps.finish(thread, message) }
    }

    // ---- What the phone knows ----

    @Test
    fun aComputerIsKnownByItsPenNodeIdAndABotByItsChats() = appTest {
        attach()
        emitBot()
        val workspace = client.workspace.value
        assertTrue("${workspace.hosts}", workspace.hosts.single().isMachine("node-$ENV"))
        assertEquals(listOf("thr-second"), workspace.bots.single().chatThreadIds)
        assertEquals(listOf("thr-closed"), workspace.bots.single().closedChatThreadIds)
    }

    // ---- Which chat the bot shows ----

    @Test
    fun aChatTheBotHasOpenIsShownAndAnyOtherKeepsTheCurrentOne() = appTest {
        attach()
        emitBot()
        val chat = client.goatBotFull("goat", ENV)
        assertEquals("thr-main", chat.loadSnapshot().shown().activeThreadId)
        assertEquals("thr-second", chat.openChat("thr-second").shown().activeThreadId)
        assertEquals("A closed chat", "thr-second", chat.openChat("thr-closed").shown().activeThreadId)
        assertEquals("A channel conversation", "thr-second", chat.openChat("thr-channel").shown().activeThreadId)
        assertEquals("thr-main", chat.openChat("thr-main").shown().activeThreadId)
    }

    @Test
    fun aChatAskedForBeforeTheBotArrivedIsShownOnceItDoes() = appTest {
        attach()
        val chat = client.goatBotFull("goat", ENV)
        chat.openChat("thr-second")
        emitBot()
        assertEquals("thr-second", chat.refreshFromLocalState().shown().activeThreadId)
        chat.selectChatTab("thr-main", "thr-main")
        assertEquals("The person's own choice wins from then on", "thr-main", chat.refreshFromLocalState().shown().activeThreadId)
    }

    @Test
    fun aChatNewerThanWhatThisPhoneKnowsOfAHubIsShown() = appTest {
        attach()
        val hub = JSONObject().put("clusterId", "cls-1").put("generation", "2").put("rosterRevision", "4").put("nodeId", "hub-far").put("phase", "ready")
            .put("roster", JSONObject().put("goat", "goat"))
        emit(
            JSONObject().put("type", "host_status").put("poolOwner", hub)
                .put("poolMain", JSONObject().put("nodeId", "hub-far").put("botId", "goat")).toString(),
        )
        val tabs = JSONArray()
        val bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("sessionThreadId", "thr-hub").put("chatTabs", tabs)
        answers["list_bots"] = { JSONObject().put("bots", JSONArray().put(bot)).toString() }
        val chat = client.goatBotFull("goat", "hub-far")
        assertEquals("thr-hub", chat.loadSnapshot().shown().activeThreadId)
        tabs.put(JSONObject().put("threadId", "thr-new"))
        assertEquals("Opened on the desktop meanwhile", "thr-new", chat.openChat("thr-new").shown().activeThreadId)
        assertEquals("thr-new", chat.loadSnapshot().shown().activeThreadId)
        assertEquals("The Hub does not have it open", "thr-new", chat.openChat("thr-gone").shown().activeThreadId)
    }

    @Test
    fun aMessageGoesToTheChatOnScreen() = appTest {
        attach()
        val chat = client.goatBotFull("goat", ENV)
        assertEquals("thr-other", chat.openChat("thr-other").shown().activeThreadId)
        // The bot arrives, and the screen has not caught up yet.
        emitBot()
        assertTrue(chat.sendMessage("Hello") is M4CResult.Success)
        val sent = bridge.sentRpcs.filter { it.method == "send_input" }.map { JSONObject(it.paramsJson).optString("threadId") }
        assertEquals(listOf("thr-other"), sent)
    }

    // ---- The whole app ----

    @Test
    fun aNotificationForATabOpensTheBotOnThatTab() = appTest {
        attach()
        emitBot()
        render()
        navigation.deliverLink("goat2://threads/$ENV/thr-second?prompt=Ship%20it")
        await("the bot's chat") { navigation.stack.map { it.route } == listOf(GoatRoute.GoatBot("goat", ENV)) }
        await("the tab") { shownChat() == "thr-second" }
        await("the link's prompt") { has("Ship it") }
        assertNull("Taken once", navigation.botChatRequest)
    }

    @Test
    fun onlyTheScreenThatOpenedTakesTheRequest() = appTest {
        attach()
        emitBot()
        render()
        navigation.deliverLink("goat2://bot")
        await("GOAT's chat") { navigation.stack.map { it.route } == listOf<GoatRoute>(GoatRoute.GoatBot()) && has("GOAT") }
        val registry = GoatDestinationRegistry().apply { listOf(GoatRouteName.Thread, GoatRouteName.GoatBot).forEach { name -> register(name) {} } }
        GoatNavigator(navigation, registry).push(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(ENV, "thr-second"))))
        await("the tab in the new screen") { shownChat() == "thr-second" }
        val covered = client.goatBotFull(null, null).refreshFromLocalState().shown()
        assertEquals("The screen below keeps its chat", "thr-main", covered.activeThreadId)
    }

    @Test
    fun aNotificationThatStartsTheAppFollowsToTheBotsChat() = appTest {
        attach()
        render()
        navigation.deliverLink("goat2://threads/$ENV/thr-second")
        await("the page") { navigation.stack.isNotEmpty() }
        assertTrue("No bot is known yet", navigation.stack.single().route is GoatRoute.Thread)
        emitBot()
        await("the bot's chat") { navigation.stack.map { it.route } == listOf(GoatRoute.GoatBot("goat", ENV)) }
        await("the tab") { shownChat() == "thr-second" }
    }

    @Test
    fun aMessageThatWasSearchedForIsLookedUpInTheBotsChat() = appTest {
        attach()
        emitBot()
        render()
        ThreadPendingJumps.request("thr-second", "i1")
        // The message is on the second page of two.
        answers["read_page"] = { params ->
            if (params.getString("threadId") != "thr-second") "{}"
            else if (params.getLong("before") > 200L) page(101..200, hasMore = true) else page(1..100, hasMore = false)
        }
        navigation.deliverLink("goat2://threads/$ENV/thr-second")
        await("the message, far above the newest one") { has("Needle") }
        await("the end of the jump") { ThreadPendingJumps.requests.value.isEmpty() }
    }

    // ---- Harness ----

    /** Closes the page before the test ends: an open thread asks its computer for devices for as long as virtual time runs. */
    private fun appTest(body: suspend TestScope.() -> Unit) = runTest {
        try {
            body()
        } finally {
            ui?.close()
        }
    }

    private fun M4CResult<GoatBotFullSnapshot>.shown() = (this as M4CResult.Success).value

    private var service: GoatBotFullService? = null

    private fun shownChat(): String? {
        val chat = service ?: client.goatBotFull("goat", ENV).also { service = it }
        return kotlinx.coroutines.runBlocking { chat.refreshFromLocalState().shown().activeThreadId }
    }

    private fun emit(json: String) = bridge.emitInboundFrame(ENV, socketId, json)

    private fun emitBot() {
        val tabs = JSONArray().put(JSONObject().put("threadId", "thr-second"))
            .put(JSONObject().put("threadId", "thr-closed").put("closedAt", "2026-12-23T08:00:00Z"))
        val bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("purpose", "").put("sessionThreadId", "thr-main")
            .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus")).put("chatTabs", tabs)
        emit("""{"type":"cards_reset","subId":"sub-cards"}""")
        emit(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot).toString())
        emit("""{"type":"cards_caught_up","subId":"sub-cards"}""")
    }

    /** Answers with the ids i1, i2 and so on. The first one says "Needle". */
    private fun page(seqs: IntRange, hasMore: Boolean): String {
        val lines = JSONArray()
        for (seq in seqs) {
            val item = JSONObject().put("id", "i$seq").put("type", "assistant_message").put("text", if (seq == 1) "Needle" else "Line $seq")
            lines.put(JSONObject().put("seq", seq).put("type", "item.completed").put("at", "2026-12-23T08:00:00Z").put("item", item))
        }
        return JSONObject().put("lines", lines).put("hasMore", hasMore).toString()
    }

    private fun TestScope.attach() {
        val store = object : SecureSecretStore {
            private val data = LinkedHashMap<String, String>()
            override fun contains(key: String) = key in data
            override fun getString(key: String) = data[key]
            override fun putString(key: String, value: String): Boolean {
                data[key] = value
                return true
            }
            override fun remove(key: String) = data.remove(key) != null
        }
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject().put("environmentId", ENV).put("label", "Mac Studio").put("nodeId", "node-$ENV")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 })).put("deviceId", "phone-dev-1")
                    .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString(),
        )
        bridge.rpcResponder = { rpc -> true to (answers[rpc.method]?.invoke(JSONObject(rpc.paramsJson)) ?: "{}") }
        client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), applicationContext = RuntimeEnvironment.getApplication(),
            penHttpExecute = { _, _ -> JSONObject().put("status", 404).put("body", "{}").put("bytesWritten", 2L) },
        )
        runCurrent()
        socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = socketId, attachmentEpoch = 1L, connected = true,
            ),
        )
        emit(
            JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Mac Studio").put("phoneId", "phone-local-01")
                .put("hello", JSONObject().put("protocolVersion", 2).put("hostVersion", "2.5.0").put("capabilities", JSONArray()))
                .put("scopes", JSONArray(listOf("orchestration:read", "orchestration:operate"))).toString(),
        )
        runCurrent()
    }

    private fun render() {
        ui = Ui { GoatWorkspaceApp(coreClient = client, navigation = navigation) }
    }

    private fun has(text: String) = ui!!.texts().any { it.contains(text) }

    private fun await(what: String, ready: () -> Boolean) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!ready()) {
            if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for $what, at ${navigation.stack.map { it.route }}: ${ui!!.texts()}")
            Thread.sleep(20) // discipline-allow: test-fixed-sleep one tick of a bounded 10 s poll
            ui!!.settle()
        }
    }

    /** The page with its own recomposer: Compose's shared one stays bound to the first Robolectric test's looper. */
    private class Ui(content: @androidx.compose.runtime.Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val frameClock = BroadcastFrameClock()
        private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frameClock
        private val recomposer = Recomposer(uiContext)
        private val job = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        private var frameNanos = 0L
        private val view = ComposeView(controller.get())

        init {
            view.setParentCompositionContext(recomposer)
            view.setContent { GoatNativeTheme { content() } }
            controller.get().setContentView(view)
            settle()
        }

        fun settle() = repeat(8) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
            frameNanos += 50_000_000L
            frameClock.sendFrame(frameNanos)
            roots().forEach { it.measureAndLayoutForTest() }
            shadowOf(Looper.getMainLooper()).idle()
        }

        private fun roots(): List<ViewRootForTest> = buildList {
            fun walk(v: View) {
                if (v is ViewRootForTest) add(v)
                if (v is ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
            WindowInspector.getGlobalWindowViews().forEach(::walk)
        }

        fun texts(): List<String> = roots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }.flatMap { node ->
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                listOfNotNull(node.config.getOrNull(SemanticsProperties.EditableText)?.text)
        }

        fun close() {
            view.disposeComposition()
            recomposer.cancel()
            job.cancel()
            controller.pause().stop().destroy()
        }
    }

    private companion object {
        const val ENV = "env-studio"
    }
}
