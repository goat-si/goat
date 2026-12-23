package si.goat.mobile

import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.state.ToggleableState
import java.io.File
import java.time.Duration
import java.util.Locale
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
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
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
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.RustPreferencesStoreAdapter
import si.goat.mobile.features.settings.RustWave2SettingsAdapter
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsConnectorAccess
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settings.bot.ConnectorOAuthOutcome
import si.goat.mobile.features.settings.bot.ConnectorOAuthReturns
import si.goat.mobile.features.settings.bot.parseConnectorOAuthReturn
import si.goat.mobile.features.settings.machines.SettingsEnvironmentDetailScreen
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsSubScreen
import si.goat.mobile.features.threads.list.ThreadListSettingsStore

/** Beta .25 lane A6: bots, connectors and Inbox, driven through the real services and pages against a fake computer. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h5000dp")
class Beta25BotsConnectorsInboxTest {
    private val originalLocale = Locale.getDefault()
    private var openUi: Ui? = null

    @Before
    fun setUp() {
        Locale.setDefault(Locale.US)
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        RuntimeEnvironment.getApplication().getSharedPreferences("goat2_settings_local_prefs", 0).edit().clear().commit()
    }

    @After
    fun tearDown() {
        openUi?.close()
        LiveSettingsSuiteRuntimeBindings.liveViewHttp = null
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
        RustPreferencesStoreAdapter.resetForTests()
        RustWave2SettingsAdapter.resetForTests()
        Locale.setDefault(originalLocale)
    }

    // ---- D2-NEW-03: the permission mode in the bot chat's model picker ----

    @Test
    fun d2new03_thePickerStartsAtTheModeTheBotReallyUses() = runTest {
        val live = attachLive()
        live.emitBot { put("runtimeMode", "approval-required") }
        assertEquals("Supervised", opened(live.chat()).selectedModel?.runtimeMode)
    }

    @Test
    fun d2new03_aStricterModeIsSentAndShown() = runTest {
        val live = attachLive()
        live.emitBot { put("runtimeMode", "full-access") }
        val chat = live.chat()
        val shown = opened(chat).selectedModel!!
        val result = chat.selectModel(shown.copy(runtimeMode = "Supervised"))
        assertTrue("$result", result is M4CResult.Success)
        assertEquals("approval-required", live.sent("update_bot").single().optString("runtimeMode"))
        assertEquals("Supervised", (result as M4CResult.Success).value.selectedModel?.runtimeMode)
    }

    @Test
    fun d2new03_changingOnlyTheModelNeverTouchesTheMode() = runTest {
        val live = attachLive()
        live.emitBot { put("runtimeMode", "approval-required") }
        val chat = live.chat()
        val shown = opened(chat).selectedModel!!
        chat.selectModel(shown.copy(modelId = "claude-sonnet", modelLabel = "claude-sonnet"))
        val sent = live.sent("update_bot").single()
        assertFalse("An unchanged mode is not written: $sent", sent.has("runtimeMode"))
        assertEquals("Supervised", opened(chat).selectedModel?.runtimeMode)
    }

    @Test
    fun d2new03_aSecondChatChangesItsOwnThreadOnly() = runTest {
        val live = attachLive()
        live.emitBot {
            put("runtimeMode", "full-access")
            put("chatTabs", JSONArray().put(JSONObject().put("threadId", "thr-second")))
        }
        val chat = live.chat()
        opened(chat)
        val second = (chat.selectChatTab("thr-second", "thr-second") as M4CResult.Success).value
        chat.selectModel(second.selectedModel!!.copy(runtimeMode = "Auto-accept edits"))
        val sent = live.sent("change_thread").single()
        assertEquals("thr-second", sent.optString("threadId"))
        assertEquals("auto-accept-edits", sent.optString("runtimeMode"))
        assertTrue("The bot's own mode stays", live.sent("update_bot").isEmpty())
    }

    // ---- D2-NEW-04 and D2-NEW-23: backup models and separate memory come from the computer ----

    @Test
    fun d2new04_theBackupModelsChosenOnTheComputerAreShown() = runTest {
        val live = attachLive()
        live.emitBot { put("approvedFallbacks", desktopBackups()) }
        assertEquals(listOf("claude-sonnet", "gpt-5", "gemini-pro"), live.load().goatBot.backupModels.map { it.model })
    }

    @Test
    fun d2new04_addingOneKeepsTheListWithItsOptionsAndConsent() = runTest {
        val live = attachLive()
        val before = desktopBackups()
        live.emitBot { put("approvedFallbacks", before) }
        live.load()
        val result = live.service.apply(SettingsMutation.AddBackupModel("claude:claude-haiku", "claude-haiku", "claude"))
        assertTrue("$result", result is M4CResult.Success)
        val sent = live.sent("update_bot").single().getJSONArray("approvedFallbacks")
        assertEquals("Three from the computer and the new one: $sent", 4, sent.length())
        for (i in 0 until 3) assertTrue("Entry $i must survive: ${sent.getJSONObject(i)}", before.getJSONObject(i).similarTo(sent.getJSONObject(i)))
        assertEquals("claude-haiku", sent.getJSONObject(3).getJSONObject("selection").getString("model"))
    }

    @Test
    fun d2new04_removingOneKeepsTheOthersAsTheyWere() = runTest {
        val live = attachLive()
        val before = desktopBackups()
        live.emitBot { put("approvedFallbacks", before) }
        live.load()
        live.service.apply(SettingsMutation.RemoveBackupModel("claude:claude-sonnet"))
        val sent = live.sent("update_bot").single().getJSONArray("approvedFallbacks")
        assertEquals(2, sent.length())
        assertTrue("$sent", before.getJSONObject(1).similarTo(sent.getJSONObject(0)))
        assertTrue("$sent", before.getJSONObject(2).similarTo(sent.getJSONObject(1)))
    }

    @Test
    fun d2new04_aListChangedOnTheComputerReplacesTheOldOne() = runTest {
        val live = attachLive()
        live.emitBot { put("approvedFallbacks", desktopBackups()) }
        live.load()
        live.emitBot()
        assertTrue(live.load().goatBot.backupModels.isEmpty())
    }

    @Test
    fun d2new23_separateMemoryFollowsTheComputer() = runTest {
        val live = attachLive()
        live.emitBot { put("excludeSharedMemory", true) }
        assertTrue(live.load().goatBot.keepMemorySeparate)
        live.emitBot()
        assertFalse(live.load().goatBot.keepMemorySeparate)
    }

    @Test
    fun d2new23_aChangeMadeHereCountsUntilTheComputerSendsTheBotAgain() = runTest {
        val live = attachLive()
        live.emitBot()
        live.load()
        live.service.apply(SettingsMutation.Toggle(SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX + "goat", true))
        assertTrue(live.load().goatBot.keepMemorySeparate)
        live.emitBot()
        assertFalse(live.load().goatBot.keepMemorySeparate)
    }

    // ---- Harness ----

    private suspend fun opened(chat: GoatBotFullService): GoatBotFullSnapshot = (chat.loadSnapshot() as M4CResult.Success).value

    private fun desktopBackups() = JSONArray().put(backup("claude", "claude-sonnet", "high")).put(backup("codex", "gpt-5", "xhigh")).put(backup("gemini", "gemini-pro", null))

    /** One backup as the computer stores it. Another provider carries consent for exactly this selection, options included. */
    private fun backup(provider: String, model: String, effort: String?): JSONObject {
        fun selection() = JSONObject().put("instanceId", provider).put("model", model).apply {
            if (effort != null) put("options", JSONArray().put(JSONObject().put("id", "reasoningEffort").put("value", effort)))
        }
        val entry = JSONObject().put("selection", selection())
        if (provider != "claude") {
            entry.put("consent", JSONObject().put("fromProvider", "claude").put("selection", selection())
                .put("consentedAt", "2026-12-20T09:00:00Z").put("scope", "bot_fallback"))
        }
        return entry
    }

    private fun JSONObject.similarTo(other: JSONObject): Boolean {
        fun plain(value: Any?): Any? = when (value) {
            is JSONObject -> value.keys().asSequence().associateWith { plain(value.get(it)) }
            is JSONArray -> (0 until value.length()).map { plain(value.get(it)) }
            else -> value
        }
        return plain(this) == plain(other)
    }

    private fun connector(id: String, state: String, health: String = "healthy") = JSONObject()
        .put("id", id).put("displayName", id).put("onboardingState", state).put("health", health).put("enabled", true)
        .put("surfaceHash", "sha-$id").put("spec", JSONObject().put("tierKind", "mcp").put("oauth_supported", true))

    private fun heldAction(id: String, vararg scopes: String) = JSONObject()
        .put("kind", "external_action").put("approvalId", id).put("approvalHash", "hash-$id").put("connectorId", "linear")
        .put("accountId", "work").put("toolName", "create_issue").put("actionClass", "external_send").put("recipientOrTarget", "ENG-42")
        .put("argumentsPreview", "{\"title\":\"Fix bug\"}").put("reason", "external_send").put("allowedScopes", JSONArray(scopes.toList()))
        .put("expiresAtMs", 4_000_000_000_000L)

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean {
            data[key] = value
            return true
        }
        override fun remove(key: String) = data.remove(key) != null
    }

    /** The phone's client, its Settings view model and the computer it is paired with. */
    private class Live(val bridge: FakeNativeClientBridge) {
        lateinit var client: LiveGoatCoreClient
        lateinit var viewModel: SettingsSuiteViewModel
        lateinit var socketId: String
        val snapshot = JSONObject()
        var snapshotStatus = 200
        var bots: JSONArray? = JSONArray()
        val refuse = mutableSetOf<String>()
        val requests = java.util.concurrent.CopyOnWriteArrayList<Triple<String, String, String?>>()
        val service get() = client.settingsSuite

        fun answer(method: String, path: String, body: String?): Pair<Int, String> {
            requests += Triple(method, path, body)
            return when {
                method == "GET" && path == "/api/connectors/snapshot" -> snapshotStatus to snapshot.toString()
                method == "GET" && path == "/api/connectors/bots" -> bots?.let { 200 to JSONObject().put("bots", it).toString() } ?: (503 to "{}")
                path == "/api/connectors/oauth/login" ->
                    200 to """{"server":"linear","authorizationUrl":"https://linear.app/oauth/authorize?state=st-1"}"""
                method == "POST" && path.startsWith("/api/connectors/") -> 200 to "{}"
                else -> 404 to "{}"
            }
        }

        fun posts(path: String): List<JSONObject> = requests.filter { it.first == "POST" && it.second == path }.map { JSONObject(it.third!!) }
        fun emit(json: String) = bridge.emitInboundFrame(ENV, socketId, json)
        fun sent(method: String): List<JSONObject> = bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }
        suspend fun load() = (service.loadSnapshot() as M4CResult.Success).value

        /** The main bot as the computer sends it, with [change] applied to the profile. */
        fun emitBot(change: JSONObject.() -> Unit = {}) {
            val bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("purpose", "").put("sessionThreadId", "thr-main")
                .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus")).apply(change)
            emit("""{"type":"cards_reset","subId":"sub-cards"}""")
            emit(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot).toString())
            emit("""{"type":"cards_caught_up","subId":"sub-cards"}""")
        }

        fun chat(): GoatBotFullService = client.goatBotFull(null, ENV)

        fun emitMainBot(fastRouting: JSONObject?) {
            val bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("sessionThreadId", "thr-main")
                .put("defaultModelSelection", JSONObject().put("instanceId", "claude").put("model", "claude-opus"))
            if (fastRouting != null) bot.put("fastRouting", fastRouting)
            emit("""{"type":"cards_reset","subId":"sub-cards"}""")
            emit(JSONObject().put("type", "bot_changed").put("subId", "sub-cards").put("bot", bot).toString())
            emit("""{"type":"cards_caught_up","subId":"sub-cards"}""")
        }
    }

    private fun TestScope.attachLive(vararg scopes: String = arrayOf("orchestration:read", "orchestration:operate", "settings:write")): Live {
        val live = Live(FakeNativeClientBridge())
        val context = RuntimeEnvironment.getApplication()
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject().put("environmentId", ENV).put("label", "Mac Studio").put("nodeId", "node-$ENV")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 })).put("deviceId", "phone-dev-1")
                    .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
            ).toString(),
        )
        live.bridge.rpcResponder = { rpc -> if (rpc.method in live.refuse) false to "refused by the computer" else true to "{}" }
        live.client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = live.bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), applicationContext = context,
            penHttpExecute = { request, bytes ->
                val (status, body) = live.answer(request.optString("method", "GET"), request.optString("path"), bytes?.toString(Charsets.UTF_8))
                request.optString("sinkPath").takeIf { it.isNotBlank() }?.let { File(it).writeText(body) }
                JSONObject().put("status", status).put("body", body).put("bytesWritten", body.toByteArray().size.toLong())
            },
        )
        runCurrent()
        live.viewModel = SettingsSuiteViewModelHolder().forClient(live.client, context)
        live.socketId = live.bridge.openedManagedSockets.last().second.socketId
        live.bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = live.socketId, attachmentEpoch = 1L, connected = true,
            ),
        )
        live.emit(
            JSONObject().put("type", "phone_hello").put("environmentId", ENV).put("label", "Mac Studio").put("phoneId", "phone-local-01")
                .put("hello", JSONObject().put("protocolVersion", 2).put("hostVersion", "2.5.0").put("capabilities", JSONArray()))
                .put("scopes", JSONArray(scopes.toList())).toString(),
        )
        runCurrent()
        return live
    }

    private fun render(content: @Composable () -> Unit): Ui {
        openUi?.close()
        return Ui(content).also { openUi = it }
    }

    private fun renderPage(live: Live, route: SettingsRoute): Ui =
        render { SettingsSubScreen(viewModel = live.viewModel, route = route, actions = SettingsActions({ true }, {}, {})) }

    /** One page with its own recomposer: Compose's shared one stays bound to the first Robolectric test's looper. */
    private class Ui(content: @Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val frameClock = BroadcastFrameClock()
        private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frameClock
        private val recomposer = Recomposer(uiContext)
        private val recomposeJob = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        private var frameNanos = 0L
        private val view = ComposeView(controller.get())

        init {
            view.setParentCompositionContext(recomposer)
            view.setContent { GoatNativeTheme { content() } }
            controller.get().setContentView(view)
            settle()
        }

        fun pause() { controller.pause(); settle() }
        fun resume() { controller.resume(); settle() }

        fun settle() = repeat(8) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
            frameNanos += 50_000_000L
            frameClock.sendFrame(frameNanos)
            roots().forEach { it.measureAndLayoutForTest() }
            shadowOf(Looper.getMainLooper()).idle()
        }

        fun await(what: String, ready: () -> Boolean) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (!ready()) {
                if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for $what in ${texts()}")
                Thread.sleep(20) // discipline-allow: test-fixed-sleep one tick of a bounded 10 s poll
                settle()
            }
        }

        private fun roots(): List<ViewRootForTest> = buildList {
            fun walk(v: android.view.View) {
                if (v is ViewRootForTest) add(v)
                if (v is android.view.ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
            android.view.inspector.WindowInspector.getGlobalWindowViews().forEach(::walk)
        }

        private fun nodes(): List<SemanticsNode> = roots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }

        private fun textsOf(node: SemanticsNode): List<String> =
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        private fun clickable(label: String) =
            nodes().filter { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsActions.OnClick) != null }

        private fun SemanticsNode.enabled() = config.getOrNull(SemanticsProperties.Disabled) == null

        fun texts(): List<String> = nodes().flatMap(::textsOf)
        fun has(text: String): Boolean = texts().any { it.contains(text) }
        fun isEnabled(label: String): Boolean = clickable(label).any { it.enabled() }
        fun enabledCount(label: String): Int = clickable(label).count { it.enabled() }
        fun isSelected(label: String): Boolean = nodes().any { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsProperties.Selected) == true }
        fun switchState(label: String): Boolean? = nodes().lastOrNull { node ->
            textsOf(node).any { it == label } && node.config.getOrNull(SemanticsProperties.ToggleableState) != null
        }?.config?.getOrNull(SemanticsProperties.ToggleableState)?.let { it == ToggleableState.On }

        fun click(label: String) = clickEnabled(label)

        fun clickEnabled(label: String, index: Int = 0) {
            val target = clickable(label).filter { it.enabled() }.getOrNull(index) ?: throw AssertionError("No enabled '$label' in ${texts()}")
            target.config[SemanticsActions.OnClick].action?.invoke()
            settle()
        }

        fun close() {
            view.disposeComposition()
            shadowOf(Looper.getMainLooper()).idle()
            recomposer.cancel()
            recomposeJob.cancel()
            controller.pause().stop().destroy()
        }
    }

    private companion object {
        const val ENV = "env-b25-a6"
        const val FAST_REPLIES = "Fast replies"
    }
}
