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
import java.io.File
import java.time.Duration
import java.time.Instant
import java.util.Locale
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.models.*
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.worktrees.*
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.*
import si.goat.mobile.features.settings.account.AccountRecoveryLogic
import si.goat.mobile.features.settings.account.SettingsAccountScreen
import si.goat.mobile.features.settings.machines.SettingsEnvironmentDetailScreen
import si.goat.mobile.features.settings.memory.*
import si.goat.mobile.features.settings.storage.*
import si.goat.mobile.features.usage.*
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .21 lane G: worktrees, fleet usage, web login alert, refused actions and account deletion stages. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h4000dp-mdpi")
class Beta21SettingsUsageWorktreesTest {

    private lateinit var originalLocale: Locale
    private var openUi: Ui? = null

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.US)
        SettingsLiveSubscriptionStore.resetForTesting()
        TemporaryWebSessionAlerts.resetForTesting()
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
    }

    @After
    fun tearDown() {
        openUi?.close()
        SettingsLiveSubscriptionStore.resetForTesting()
        TemporaryWebSessionAlerts.resetForTesting()
        Locale.setDefault(originalLocale)
    }

    // ---- Harness ----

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

    /**
     * Renders with its own recomposer. Compose's default one is a process singleton bound to the first Robolectric
     * test's looper, so a later test would draw one frame and then never recompose.
     */
    private class Ui(content: @Composable () -> Unit) {
        private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        private val frameClock = BroadcastFrameClock()
        private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frameClock
        private val recomposer = Recomposer(uiContext)
        private val recomposeJob = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) {
            recomposer.runRecomposeAndApplyChanges()
        }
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
            composeRoots().forEach { it.measureAndLayoutForTest() }
            shadowOf(Looper.getMainLooper()).idle()
        }

        /** Loads hop through real IO threads, so poll with a bound instead of assuming one idle pass is enough. */
        fun await(what: String, ready: () -> Boolean) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (!ready()) {
                if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for $what in ${texts()}")
                Thread.sleep(20) // discipline-allow: test-fixed-sleep one tick of a bounded 10 s poll
                settle()
            }
        }

        private fun nodes(): List<SemanticsNode> =
            composeRoots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }

        private fun composeRoots(): List<ViewRootForTest> = buildList {
            fun walk(v: android.view.View) {
                if (v is ViewRootForTest) add(v)
                if (v is android.view.ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
            // Dialogs live in their own windows, so walk every root.
            android.view.inspector.WindowInspector.getGlobalWindowViews().forEach(::walk)
        }

        private fun textsOf(node: SemanticsNode): List<String> =
            node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

        fun texts(): List<String> = nodes().flatMap(::textsOf)

        fun has(text: String): Boolean = texts().any { it.contains(text) }

        private fun clickable(label: String) = nodes().filter { node ->
            textsOf(node).any { it == label } && node.config.getOrNull(SemanticsActions.OnClick) != null
        }

        fun canClick(label: String): Boolean = clickable(label).isNotEmpty()

        fun click(label: String) {
            val target = clickable(label).lastOrNull() ?: throw AssertionError("No clickable '$label' in ${texts()}")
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

    private fun render(content: @Composable () -> Unit): Ui {
        openUi?.close()
        return Ui(content).also { openUi = it }
    }

    private class FakeHostRpc(
        private val answer: (method: String, params: JSONObject) -> CoreValueResult<String>,
    ) : LiveViewHostRpc {
        data class Call(val environmentId: String?, val method: String, val params: JSONObject)

        val calls = mutableListOf<Call>()
        val subscriptions = mutableListOf<Pair<String?, String>>()
        val unsubscribed = mutableListOf<String>()

        override suspend fun performLiveViewRpc(
            environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        ): CoreValueResult<String> {
            calls += Call(environmentId, method, JSONObject(params.toString()))
            return answer(method, params)
        }

        override fun subscribeLiveViewTopicWithId(
            scopeId: String, environmentId: String?, topic: String, params: JSONObject?,
        ): String {
            subscriptions += environmentId to topic
            return "sub-${subscriptions.size}"
        }

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) {
            unsubscribed += subId
        }
    }

    private data class RecordedHttp(val method: String, val path: String, val body: String?)

    private class Live(val client: LiveGoatCoreClient, val viewModel: SettingsSuiteViewModel, val socketId: String)

    private fun TestScope.attachLive(
        bridge: FakeNativeClientBridge,
        dispatcher: CoroutineDispatcher,
        http: (RecordedHttp) -> Pair<Int, String>,
    ): Live {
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
        bridge.rpcResponder = { _ -> true to "{}" }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            applicationContext = context,
            penHttpExecute = { req, bytes ->
                val (status, body) = http(
                    RecordedHttp(req.optString("method", "GET"), req.optString("path"), bytes?.toString(Charsets.UTF_8)),
                )
                req.optString("sinkPath").takeIf { it.isNotBlank() }?.let { File(it).writeText(body, Charsets.UTF_8) }
                JSONObject().put("status", status).put("body", body)
                    .put("bytesWritten", body.toByteArray(Charsets.UTF_8).size.toLong())
            },
        )
        runCurrent()
        val viewModel = SettingsSuiteViewModelHolder().forClient(client, context)
        val socketId = bridge.openedManagedSockets.last().second.socketId
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = ENV,
                socketId = socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        bridge.emitInboundFrame(
            ENV,
            socketId,
            """{"type":"phone_hello","environmentId":"$ENV","label":"Mac Studio","phoneId":"phone-local-01",
                "hello":{"protocolVersion":2,"hostVersion":"2.4.1","capabilities":[]},
                "scopes":["orchestration:read","orchestration:operate","settings:write"]}""",
        )
        runCurrent()
        return Live(client, viewModel, socketId)
    }

    private val signedInStatus = """{"status":"signed_in","authenticated":true,"meshBound":true,
        "account":{"accountId":"acct_real_12345678","displayName":"Avery","email":"avery@example.com"}}"""

    // ---- A-23: account deletion shows the server's own steps ----

    @Test
    fun a23_partialFailure502KeepsServerStepsForRecoveryCard() = runTest {
        val deleting = """{"status":"deleting","deletionPending":true,"authenticated":false}"""
        val live = attachLive(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler)) { req ->
            when (req.path) {
                "/api/account/delete" -> 502 to """{"deleted":false,"completed":false,"deletionPending":true,
                    "error":"account_deletion_incomplete","message":"Cloud account deletion did not finish.",
                    "steps":[{"step":"freeze_admissions","status":"ok"},
                        {"step":"delete_remote_account","status":"failed","detail":"cloud returned 500"},
                        {"step":"clear_local_state","status":"skipped"}],
                    "partialWarnings":[{"step":"delete_remote_account","status":"failed","detail":"cloud returned 500"}],
                    "status":$deleting}"""
                "/api/account/status" -> 200 to deleting
                else -> 404 to "{}"
            }
        }

        val result = live.client.settingsSuite.deleteAccount("avery@example.com", "DELETE ACCOUNT")

        assertTrue("Expected a recoverable snapshot, got $result", result is M4CResult.Success)
        val account = (result as M4CResult.Success).value.account
        assertTrue(account.deletionPending)
        assertEquals(
            listOf(
                SettingsDeletionStep("freeze_admissions", "ok"),
                SettingsDeletionStep("delete_remote_account", "failed", "cloud returned 500"),
                SettingsDeletionStep("clear_local_state", "skipped"),
            ),
            AccountRecoveryLogic.resolveRecoverySteps(account),
        )
        assertEquals(listOf("delete_remote_account"), account.partialWarnings.map { it.step })
    }

    @Test
    fun a23_statusUnknown504KeepsServerStepsWhileInFlight() = runTest {
        val live = attachLive(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler)) { req ->
            if (req.path == "/api/account/delete") {
                504 to """{"error":"account_deletion_status_unknown","inFlight":true,
                    "steps":[{"step":"freeze_admissions","status":"ok"},{"step":"delete_remote_account","status":"ok"}]}"""
            } else {
                404 to "{}"
            }
        }

        val result = live.client.settingsSuite.deleteAccount("", "DELETE ACCOUNT")
        val account = (result as M4CResult.Success).value.account
        assertTrue(account.deletionInFlight)
        assertEquals(listOf("ok", "ok"), AccountRecoveryLogic.resolveRecoverySteps(account).map { it.status })
    }

    @Test
    fun a23_blocked503IsHostRefusalNotOffline() = runTest {
        val live = attachLive(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler)) { req ->
            when (req.path) {
                "/api/account/delete" -> 503 to """{"deleted":false,"completed":false,"deletionPending":false,
                    "error":"account_deletion_blocked",
                    "message":"Could not start account deletion on this machine; nothing was deleted.",
                    "steps":[{"step":"freeze_admissions","status":"failed","detail":"hold not saved"}],"status":$signedInStatus}"""
                "/api/account/status" -> 200 to signedInStatus
                else -> 404 to "{}"
            }
        }

        val result = live.client.settingsSuite.deleteAccount("avery@example.com", "DELETE ACCOUNT")

        val error = (result as M4CResult.Failure).error
        assertFalse("The host answered, so this is not an offline error: $error", error is M4CServiceError.Offline)
        assertEquals("Could not start account deletion on this machine; nothing was deleted.", error.message)
    }

    @Test
    fun a23_conflictWithoutAnAccountFailsInsteadOfPolling() = runTest {
        val live = attachLive(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler)) { req ->
            if (req.path == "/api/account/delete") {
                409 to """{"error":"no_account_to_delete","message":"No signed-in or bound GOAT account is present on this machine."}"""
            } else {
                404 to "{}"
            }
        }

        val result = live.client.settingsSuite.deleteAccount("", "DELETE ACCOUNT")
        assertEquals(
            "No signed-in or bound GOAT account is present on this machine.",
            (result as M4CResult.Failure).error.message,
        )
    }

    // ---- A-13: temporary web login alert ----

    @Test
    fun a13_alertsRouteToTheirMachineAndRetireOnlyRevokedSessions() = runTest {
        fun alert(id: String) = JSONObject().put("sessionId", id).put("origin", "https://app.goat.si")
        val frames = MutableStateFlow(mapOf("env-a" to alert("tws_a"), "env-b" to alert("tws_b"), "env-c" to JSONObject()))
        TemporaryWebSessionAlerts.bind(frames)

        assertEquals("env-b", TemporaryWebSessionAlerts.environmentOf("tws_b"))
        TemporaryWebSessionAlerts.retire("env-a") { it == "tws_b" }
        assertEquals(listOf("tws_a", "tws_b"), TemporaryWebSessionAlerts.pending.first().map { it.sessionId })
        TemporaryWebSessionAlerts.retire("env-a") { true }
        assertEquals(listOf("tws_b"), TemporaryWebSessionAlerts.pending.first().map { it.sessionId })

        frames.value = mapOf("env-a" to alert("tws_a2"))
        assertEquals("A later login alerts again", listOf("tws_a2"), TemporaryWebSessionAlerts.pending.first().map { it.sessionId })
    }

    @Test
    fun a13_revokeNeverGoesToAnotherMachine() = runTest {
        val requests = mutableListOf<RecordedHttp>()
        val live = attachLive(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler)) { req ->
            requests += req
            200 to "{}"
        }
        val other = JSONObject().put("sessionId", "tws_other").put("origin", "https://app.goat.si")
        TemporaryWebSessionAlerts.bind(MutableStateFlow(mapOf("env-other" to other)))

        val result = live.client.settingsSuite.revokeWebSession("tws_other")

        assertTrue("The alert's machine is not reachable, so nothing was revoked: $result", result is M4CResult.Failure)
        assertTrue(requests.none { it.path.endsWith("/web-sessions/revoke") })
        assertEquals(listOf("tws_other"), TemporaryWebSessionAlerts.pending.first().map { it.sessionId })
    }

    @Test
    fun a13_expiredAlertIsNotShown() {
        val viewModel = SettingsSuiteViewModel(PreviewSettingsSuiteService())
        viewModel.load()
        fun frame(id: String, origin: String, expiresAt: Instant) =
            JSONObject().put("sessionId", id).put("origin", origin).put("expiresAt", expiresAt.toString())
        TemporaryWebSessionAlerts.bind(
            MutableStateFlow(
                mapOf(
                    "env-a" to frame("tws_old", "https://old.example", Instant.now().minusSeconds(5)),
                    "env-b" to frame("tws_new", "https://new.example", Instant.now().plusSeconds(600)),
                ),
            ),
        )
        val ui = render { SettingsAccountScreen(viewModel, SettingsActions({ true }, {}, {})) }

        ui.await("the live alert") { ui.has("https://new.example") }
        assertFalse(ui.has("https://old.example"))
    }

    @Test
    fun a13_accountScreenShowsWebLoginAlertAndRevokesIt() = runTest {
        val bridge = FakeNativeClientBridge()
        val requests = mutableListOf<RecordedHttp>()
        val live = attachLive(bridge, UnconfinedTestDispatcher(testScheduler)) { req ->
            requests += req
            when (req.path) {
                "/api/account/status" -> 200 to signedInStatus
                "/api/account/web-sessions" -> 200 to """{"sessions":[]}"""
                "/api/account/web-sessions/revoke" -> 200 to """{"revoked":true,"status":"revoked"}"""
                else -> 404 to "{}"
            }
        }
        live.viewModel.load()
        val ui = render { SettingsAccountScreen(live.viewModel, SettingsActions({ true }, {}, {})) }
        ui.await("the account card") { ui.has("avery@example.com") }
        assertFalse(ui.has("New temporary web session started"))

        bridge.emitInboundFrame(
            ENV,
            live.socketId,
            """{"type":"temporary_web_session_alert","alert":{"sessionId":"tws_abcdef123456","origin":"https://app.goat.si",
                "browserLabel":"Firefox","ipRegion":"KR","createdAt":"${Instant.now()}",
                "expiresAt":"${Instant.now().plusSeconds(1_800)}"}}""",
        )
        runCurrent()
        ui.settle()

        ui.await("the web login alert") { ui.has("New temporary web session started") }
        assertTrue(ui.has("https://app.goat.si"))
        assertTrue(ui.has("Firefox \u00b7 KR"))

        ui.click("Revoke now")
        runCurrent()
        ui.settle()

        ui.await("the alert to go away") { !ui.has("New temporary web session started") }
        val revoke = requests.last { it.path == "/api/account/web-sessions/revoke" }
        assertEquals("tws_abcdef123456", JSONObject(revoke.body!!).getString("sessionId"))
    }

    // ---- A-16: memory revert is refused for phones ----

    @Test
    fun a16_memoryHistoryHasNoRevertButton() {
        val preview = PreviewSettingsSuiteService()
        val service = object : SettingsSuiteService by preview {
            override suspend fun loadMemoryHistoryRuns(environmentId: String, filter: SettingsMemoryV2HistoryFilter) =
                M4CResult.Success(
                    listOf(
                        SettingsMemoryV2HistoryRun("run-1", "edit", "2026-12-21", "Mac Studio", "Edited profile", revertible = true),
                    ),
                )
        }
        val viewModel = SettingsSuiteViewModel(service)
        viewModel.load()
        viewModel.selectMemoryV2Tab(SettingsMemoryV2Tab.HISTORY)
        val ui = render { SettingsMemoryV2Screen(viewModel, routeEnvironmentId = null) }

        ui.await("the history run") { ui.has("Edited profile") }
        assertFalse("Phones are refused memory_revert_run", ui.canClick("Revert"))
        assertTrue(ui.has("GOAT Desktop"))
    }

    // ---- A-7: worktrees ----

    @Test
    fun a7_storageUiOffersNoPhoneRefusedActions() {
        val ui = render {
            HostStorageCleanupUi(
                state = HostStorageCleanupUiState(),
                worktrees = listOf(WorktreeRemovalCandidate("thr", "feat/old", "/tmp/wt")),
                activeClones = listOf(ActiveProjectCloneItem("clone-1", "goat-si/goat")),
                projectRootPath = "/work/goat",
                onRunCleanup = {},
                onRemoveWorktree = { _, _, _ -> },
                onCancelClone = {},
                onImportFromDev = {},
                onDismissDevImport = {},
                onOpenProjectFolder = {},
            )
        }

        listOf("Run cleanup", "Run in background", "Cancel clone").forEach { assertFalse(it, ui.canClick(it)) }
        assertTrue("Removing a worktree is allowed on phones", ui.canClick("Remove"))
        assertTrue(ui.canClick("Open folder"))
        assertTrue(ui.has("GOAT Desktop"))
    }

    private fun connectedMachine(client: PreviewGoatCoreClient): String =
        (runBlocking { client.settingsSuite.loadSnapshot() } as M4CResult.Success).value.environments.first { it.connected }.id

    private fun worktreeInventory(vararg rows: String): String =
        """{"worktreeInventory":{"truncated":false,"snapshots":[],"worktrees":[${rows.joinToString()}]}}"""

    private fun worktree(path: String, branch: String, main: Boolean = false, threads: String = ""): String =
        """{"path":"$path","repository":"/work/goat","branch":"$branch","main":$main,"missing":false,"managed":${!main},"threads":[$threads]}"""

    @Test
    fun a7_environmentDetailOpensInventoryAndRemovesWorktree() {
        var removed = false
        val rpc = FakeHostRpc { method, params ->
            when (method) {
                "list_worktrees" -> CoreValueResult.Success(
                    if (removed) {
                        worktreeInventory(worktree("/work/goat", "main", main = true))
                    } else {
                        worktreeInventory(
                            worktree("/work/goat", "main", main = true),
                            worktree("/wt/busy", "feat-busy", threads = """{"threadId":"t1","title":"Busy","status":"running","busy":true}"""),
                            worktree("/wt/old", "feat-old"),
                        )
                    },
                )
                "remove_worktree" -> if (params.optBoolean("force")) {
                    removed = true
                    CoreValueResult.Success("""{"worktreeRemoval":{"removed":true,"branch":"feat-old","branchDeleted":false,"notes":[]}}""")
                } else {
                    CoreValueResult.Failure(UNSAVED_WORK_MESSAGE, errorCode = "failed_precondition")
                }
                else -> CoreValueResult.Failure("unexpected $method")
            }
        }
        val preview = PreviewGoatCoreClient()
        val client = object : GoatCoreClient by preview, LiveViewHostRpc by rpc {}
        val envId = connectedMachine(preview)
        val ui = render { SettingsEnvironmentDetailScreen(envId, client, SettingsActions({ true }, {}, {})) }

        ui.await("the environment detail") { ui.has("Host controls") }
        ui.click("Worktrees")
        ui.await("the inventory") { ui.has("feat-old") }
        assertEquals(envId, rpc.calls.first { it.method == "list_worktrees" }.environmentId)

        // Only the idle linked worktree can be removed.
        ui.click("Remove feat-old")
        assertFalse(ui.canClick("Remove feat-busy"))
        assertFalse(ui.canClick("Remove main"))
        assertTrue(ui.has("Remove worktree?"))
        assertTrue("Nothing is sent before the person confirms", rpc.calls.none { it.method == "remove_worktree" })

        ui.click("Remove")
        val first = rpc.calls.single { it.method == "remove_worktree" }.params
        assertEquals("/wt/old", first.getString("path"))
        assertFalse(first.has("force"))
        assertFalse(first.has("machine"))
        assertTrue("Unsaved work asks again: ${ui.texts()}", ui.has("Remove anyway?"))

        ui.click("Remove anyway")
        assertTrue(rpc.calls.last { it.method == "remove_worktree" }.params.getBoolean("force"))
        assertFalse("Removed row must be gone: ${ui.texts()}", ui.has("feat-old"))
    }

    @Test
    fun a7_unsavedWorkIsRecognizedFromTheRealWireRefusal() = runTest {
        val bridge = FakeNativeClientBridge()
        val live = attachLive(bridge, UnconfinedTestDispatcher(testScheduler)) { 404 to "{}" }
        bridge.rpcResponder = null
        val calls = LiveWorktreeInventoryCalls(live.client as LiveViewHostRpc)

        suspend fun refuse(code: String, message: String): CoreValueResult.Failure {
            val pending = async(UnconfinedTestDispatcher(testScheduler)) { calls.removeWorktree(ENV, "/wt/old", force = false) }
            val sent = bridge.sentRpcs.last { it.method == "remove_worktree" }
            bridge.emitChange(
                NativeClientChange(
                    revision = 9L,
                    kind = NativeChangeKind.RPC_RESPONSE_RECEIVED,
                    environmentId = ENV,
                    requestId = sent.requestId,
                    method = "remove_worktree",
                    ok = false,
                    errorCodeText = code,
                    errorMessage = message,
                ),
            )
            return pending.await() as CoreValueResult.Failure
        }

        assertEquals("unsaved_work", refuse("failed_precondition", UNSAVED_WORK_MESSAGE).errorCode)
        val folder = "Refused to remove /wt/old: it is, or contains, a GOAT project's folder."
        val projectFolder = refuse("failed_precondition", folder)
        assertEquals("failed_precondition", projectFolder.errorCode)
        assertEquals(folder, projectFolder.message)
    }

    @Test
    fun a7_otherRefusalsStayOnTheRowAndKoreanCopyNamesTheOutcome() = runTest {
        val row = WorktreeInventoryRow(path = "/wt/old", repository = "/work/goat", branch = "feat-old", dirtyCount = 2)
        var forced: Boolean? = null
        val calls = object : WorktreeInventoryHostCalls {
            override suspend fun listWorktrees(environmentId: String?, repoPath: String?) =
                CoreValueResult.Success(WorktreeInventory(listOf(row), emptyList()))
            override suspend fun getThreadWorkspaceStatus(environmentId: String, threadId: String) =
                CoreValueResult.Failure("unused")
            override suspend fun removeWorktree(environmentId: String?, path: String, force: Boolean): CoreValueResult<WorktreeRemoval> {
                forced = force
                return CoreValueResult.Failure("another workspace change is in progress", errorCode = "conflict")
            }
        }
        val viewModel = WorktreeInventoryViewModel(calls, ENV, scope = this)
        viewModel.load()
        runCurrent()
        viewModel.requestRemoval(row.copy(main = true))
        assertNull("The main checkout is never offered", viewModel.uiState.value.removalPrompt)

        viewModel.requestRemoval(row)
        viewModel.confirmRemoval()
        runCurrent()
        val state = viewModel.uiState.value
        assertEquals(false, forced)
        assertNull(state.removalPrompt ?: state.removingPath)
        assertEquals("another workspace change is in progress", state.removalErrors["/wt/old"])
        assertEquals(1, state.visibleWorktrees.size)
        val korean = WorktreeInventoryStrings.removalDescription(row, force = true, locale = Locale.KOREAN)
        assertTrue(korean, korean.contains("변경 사항이 2개") && korean.contains("복원할 수는 없어요"))
    }

    @Test
    fun a7_relayedMachineOffersNoWorktrees() {
        val rpc = FakeHostRpc { method, _ -> CoreValueResult.Failure("unexpected $method") }
        val preview = PreviewGoatCoreClient()
        val envId = connectedMachine(preview)
        val client = object : GoatCoreClient by preview, LiveViewHostRpc by rpc {
            override val newTaskCatalog: StateFlow<NewTaskCatalog> =
                MutableStateFlow(relayCatalog(envId))
        }
        val ui = render { SettingsEnvironmentDetailScreen(envId, client, SettingsActions({ true }, {}, {})) }

        ui.await("the environment detail") { ui.has("Host controls") }
        assertFalse(ui.canClick("Worktrees"))
    }

    // ---- A-15: live fleet usage ----

    /** [ENV] connected directly, and [peerId] reached through it. */
    private fun relayCatalog(peerId: String) = NewTaskCatalog(
        attached = true,
        hasConnections = true,
        hasLoadedProjects = true,
        environments = listOf(
            NewTaskEnvironment(ENV, "Mac Studio", NewTaskConnectionPhase.CONNECTED),
            NewTaskEnvironment(
                environmentId = peerId,
                label = "GPU Box",
                phase = NewTaskConnectionPhase.CONNECTED,
                fleet = NewTaskFleetMachine(ENV, NewTaskFleetStatus.ONLINE),
            ),
        ),
    )

    private fun decodeMachine(frame: JSONObject) =
        SettingsLiveSubscriptionDecoder.decodeFleetUsage(frame)!!.machines.single()

    @Test
    fun a15_overlayMarksLastKnownReadingsAndDropsMisfiledOnes() {
        fun peer(online: Boolean) = UsagePeerMachine("peer-gpu-1", "GPU Box", viaEnvironmentId = ENV, online = online)
        fun overlay(online: Boolean, frame: JSONObject, host: String = ENV): UsagePeerMachine {
            val state = UsageScreenUiState(
                snapshot = UsageSnapshotData(window = UsageWindowRequest("2026-12-15", "2026-12-22", "UTC"), environments = emptyList(), peers = listOf(peer(online))),
            )
            return state.withLiveFleetUsage(mapOf(host to mapOf("peer-gpu-1" to decodeMachine(frame)))).snapshot!!.peers.single()
        }

        val fresh = overlay(online = true, frame = fleetUsageFrame())
        assertFalse(fresh.stale)
        assertEquals(60, fresh.limitGroups.single().accounts.single().windows.single().remainingPercent)
        assertTrue(overlay(online = true, frame = fleetUsageFrame(state = "offline")).stale)
        assertTrue(overlay(online = false, frame = fleetUsageFrame()).stale)
        val mixed = fleetUsageFrame().apply {
            getJSONArray("machines").getJSONObject(0).getJSONArray("providers").put(
                JSONObject(
                    """{"instanceId":"oc","driver":"opencode","usage":{"providerInstanceId":"oc","status":"stale",
                        "windows":[{"id":"w","kind":"weekly","label":"Weekly","usedPercent":10.0}]}}""",
                ),
            )
        }
        val both = overlay(online = true, frame = mixed)
        assertFalse("One provider's old reading does not age the others", both.stale)
        assertEquals("GPU weekly", both.limitGroups[0].accounts.single().windows.single().label)
        val old = both.limitGroups[1]
        assertEquals("Weekly · Last known", old.groupWindows.single().label)
        assertTrue("Without an account label the provider is named once", old.accounts.isEmpty() && old.title == old.provider.label)
        assertTrue("A reading of another instance is dropped", decodeMachine(fleetUsageFrame(instanceId = "claude")).limitGroups.isEmpty())
        assertTrue("Another host's reading does not leak", overlay(true, fleetUsageFrame(), host = "env-other").limitGroups.isEmpty())
    }

    private fun fleetUsageFrame(state: String = "online", instanceId: String = "codex"): JSONObject = JSONObject(
        """{"type":"fleet_usage","subId":"sub-1","seq":1,"machines":[{"machine":{"nodeId":"peer-gpu-1","name":"GPU Box"},
            "state":"$state","providers":[{"instanceId":"codex","driver":"codex","usage":{"providerInstanceId":"$instanceId",
            "checkedAt":"2026-12-22T00:00:00Z","accountLabel":"avery@example.com","windows":[
            {"id":"w1","kind":"weekly","label":"GPU weekly","usedPercent":40.0},
            {"id":"","kind":"weekly","label":"Broken","usedPercent":1.0}]}}]}]}""",
    )

    @Test
    fun a15_usageScreenShowsLiveReadingsOfRelayedMachines() {
        val rpc = FakeHostRpc { method, _ -> CoreValueResult.Failure("unexpected $method") }
        val preview = PreviewGoatCoreClient()
        val catalog = MutableStateFlow(relayCatalog("peer-gpu-1"))
        fun hub(online: Boolean) = preview.workspace.value.copy(
            hosts = listOf(HostConnectionSummary(ENV, "Mac Studio", ConnectionRouteKind.DIRECT_LAN, "mac.local", isActive = true, isOnline = online)),
        )
        val hosts = MutableStateFlow(hub(online = true))
        val client = object : GoatCoreClient by preview, LiveViewHostRpc by rpc {
            override val workspace: StateFlow<WorkspaceSnapshot> = hosts
            override val newTaskCatalog: StateFlow<NewTaskCatalog> = catalog
            override suspend fun loadUsageSummary(
                window: UsageWindowRequest, environmentIds: Set<String>?, refresh: Boolean,
            ): CoreValueResult<UsageSnapshotData> = CoreValueResult.Success(
                UsageSnapshotData(
                    window = window,
                    environments = listOf(UsageEnvironmentSummary(environmentId = ENV, label = "Mac Studio", localNodeId = ENV)),
                    peers = emptyList(),
                    fleetOverview = UsageFleetOverview(),
                ),
            )
            override suspend fun loadFleetUsageSnapshot(): CoreValueResult<UsageFleetOverview> =
                CoreValueResult.Success(UsageFleetOverview())
        }
        val ui = render { UsageScreen(coreClient = client, initialTabParam = "limits") }
        assertEquals(
            "Remaining subscribes to the relaying host, and never to the refused clone topic",
            listOf<Pair<String?, String>>(ENV to "subscribe_fleet_usage"),
            rpc.subscriptions.distinct(),
        )
        assertFalse(ui.has("GPU weekly"))

        assertTrue(SettingsLiveSubscriptionStore.acceptFrame(ENV, fleetUsageFrame()))
        ui.settle()

        assertTrue("Live reading missing in ${ui.texts()}", ui.has("GPU weekly"))
        assertTrue(ui.has("GPU Box"))
        assertFalse(ui.has("Broken"))
        assertFalse("Account emails stay masked", ui.has("avery@example.com"))

        hosts.value = hub(online = false)
        ui.settle()
        assertFalse("A lost host leaves no reading that looks current", ui.has("GPU weekly"))
        assertEquals(1, rpc.unsubscribed.size)
        SettingsLiveSubscriptionStore.acceptFrame(ENV, fleetUsageFrame()) // As the Settings hub's own subscription would.
        ui.settle()
        assertFalse(ui.has("GPU weekly"))
        hosts.value = hub(online = true)
        ui.settle()
        assertEquals("Reconnecting subscribes again", 2, rpc.subscriptions.size)
        SettingsLiveSubscriptionStore.acceptFrame(ENV, fleetUsageFrame())
        ui.settle()
        assertTrue(ui.has("GPU weekly"))

        ui.close()
        openUi = null
        assertEquals(rpc.subscriptions.size, rpc.unsubscribed.size)
        assertNull("Leaving drops the readings", SettingsLiveSubscriptionStore.fleetUsageByEnv.value[ENV])
        assertNull(rpc.calls.firstOrNull())
    }

    private companion object {
        const val ENV = "env-hub-1"

        /** What reaches Kotlin for unsaved work: the FFI drops `error.reason`, so only code and message (remove_host.rs:351). */
        const val UNSAVED_WORK_MESSAGE =
            "Refused to remove /wt/old: it has 2 uncommitted changes. Pass force to remove it anyway (a snapshot is saved first)."
    }
}
