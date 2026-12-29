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
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.RustPreferencesStoreAdapter
import si.goat.mobile.features.settings.RustWave2SettingsAdapter
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.SettingsConnectorAccess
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

/** Beta .24 lane A7: bot settings, connectors and machine permissions, driven through the real pages against a fake computer. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h5000dp")
class Beta24SettingsConnectorsTest {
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

    // ---- BO-01: fast replies ----

    @Test
    fun bo01_turningFastRepliesOnKeepsTheModelAndEffortChosenOnTheComputer() = runTest {
        val live = attachLive()
        live.emitMainBot(JSONObject().put("enabled", false).put("fastModel", "claude-haiku").put("allowEffortDowngrade", true))
        val ui = renderPage(live, SettingsRoute.GOAT_BOT)
        ui.await("the fast replies switch") { ui.has(FAST_REPLIES) }
        assertEquals("The switch shows what the computer has", false, ui.switchState(FAST_REPLIES))

        ui.click(FAST_REPLIES)
        ui.await("the change to be sent") { live.sent("update_bot").isNotEmpty() }
        val sent = live.sent("update_bot").single().getJSONObject("fastRouting")
        assertEquals("claude-haiku", sent.optString("fastModel"))
        assertTrue("allowEffortDowngrade must survive: $sent", sent.optBoolean("allowEffortDowngrade"))
        assertTrue(sent.getBoolean("enabled"))
    }

    @Test
    fun bo01_anUnknownFastReplySettingIsNeverOverwritten() = runTest {
        val live = attachLive()
        val ui = renderPage(live, SettingsRoute.GOAT_BOT)
        ui.await("the bot page") { ui.has(FAST_REPLIES) }
        assertTrue(ui.has("This computer has not said whether fast replies are on."))
        assertFalse(ui.isEnabled(FAST_REPLIES))
        val result = live.service.apply(SettingsMutation.Toggle("goatBot.fastReplies", true))
        assertTrue("An unknown setting must be refused: $result", result is M4CResult.Failure)
        assertTrue(live.sent("update_bot").isEmpty())
    }

    @Test
    fun bo01_theSwitchFollowsAChangeMadeOnTheComputer() = runTest {
        val live = attachLive()
        live.emitMainBot(null)
        assertEquals("A bot without the setting has it off", false, live.load().goatBot.fastReplies)
        live.emitMainBot(JSONObject().put("enabled", true).put("fastModel", "claude-haiku"))
        assertEquals(true, live.load().goatBot.fastReplies)
        live.service.apply(SettingsMutation.Toggle("goatBot.fastReplies", false))
        assertEquals("claude-haiku", live.sent("update_bot").last().getJSONObject("fastRouting").getString("fastModel"))
    }

    @Test
    fun bo01_aConfirmedChangeGivesWayToALaterOneOnTheComputer() = runTest {
        val live = attachLive()
        live.emitMainBot(JSONObject().put("enabled", false))
        live.load()
        live.service.apply(SettingsMutation.Toggle("goatBot.fastReplies", true))
        assertEquals("The confirmed change shows at once", true, live.load().goatBot.fastReplies)
        live.emitMainBot(JSONObject().put("enabled", false).put("fastModel", "claude-haiku"))
        assertEquals("The computer has the last word", false, live.load().goatBot.fastReplies)
    }

    // ---- ST-04: bot alerts ----

    @Test
    fun st04_personChoosesWhichBotEventsAlert() = runTest {
        val live = attachLive()
        live.emitMainBot(null)
        live.emit("""{"type":"settings","settings":{"goatBotAlerts":"needs_you"}}""")
        val ui = renderPage(live, SettingsRoute.GOAT_BOT)
        ui.await("the alert choices") { ui.has("Needs you and results") }
        assertTrue(ui.isSelected("Needs you"))
        ui.click("Needs you and results")
        ui.await("the choice to be sent") { live.sent("update_settings").isNotEmpty() }
        assertEquals("needs_you_and_results", live.sent("update_settings").single().getString("goatBotAlerts"))
        ui.await("the new choice to show") { ui.isSelected("Needs you and results") }

        live.refuse += "update_settings"
        ui.click("Off")
        ui.await("the refusal to show") { ui.has("The host couldn't complete this request.") }
        assertTrue("A refused choice must not look saved", ui.isSelected("Needs you and results"))
    }

    @Test
    fun st04_aLaterChangeOnTheComputerReplacesTheChoice() = runTest {
        val live = attachLive()
        live.emit("""{"type":"settings","settings":{"goatBotAlerts":"needs_you"}}""")
        live.service.apply(SettingsMutation.Choose("goatBot.alerts", 1))
        assertEquals("needs_you_and_results", live.load().goatBot.alerts?.wire)
        live.emit("""{"type":"settings","settings":{"goatBotAlerts":"off"}}""")
        assertEquals("off", live.load().goatBot.alerts?.wire)
    }

    // ---- ST-06: prompt suggestions ----

    @Test
    fun st06_promptSuggestionsCanBeTurnedOffFromThreadBehavior() = runTest {
        val live = attachLive()
        live.emit("""{"type":"settings","settings":{"promptSuggestions":true}}""")
        val ui = renderPage(live, SettingsRoute.THREAD_BEHAVIOR)
        ui.await("the switch") { ui.switchState("Prompt suggestions") == true }
        ui.click("Prompt suggestions")
        ui.await("the change to be sent") { live.sent("update_settings").isNotEmpty() }
        assertFalse(live.sent("update_settings").single().getBoolean("promptSuggestions"))
        ui.await("the switch to turn off") { ui.switchState("Prompt suggestions") == false }
    }

    // ---- TH-03: Show GOAT Bot threads ----

    @Test
    fun th03_bothSettingsPagesAndTheThreadListAgreeOnShowGoatBotThreads() = runTest {
        val live = attachLive()
        ThreadListSettingsStore.attach(RuntimeEnvironment.getApplication())
        fun assertBoth(expected: Boolean, snapshot: SettingsSuiteSnapshot) {
            assertEquals("Thread behavior page", expected, snapshot.threadBehavior.showGoatBotThreads)
            assertEquals("GOAT Bot page", expected, snapshot.goatBot.showGoatBotThreads)
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals("Thread list", expected, ThreadListSettingsStore.settings.value.showGoatBotThreads)
        }
        for ((id, value) in listOf(
            "thread.showGoatBotThreads" to true, "goatBot.showThreads" to false,
            "goatBot.showThreads" to true, "thread.showGoatBotThreads" to false,
        )) {
            assertBoth(value, (live.service.apply(SettingsMutation.Toggle(id, value)) as M4CResult.Success).value)
        }
    }

    // ---- GP-01: access per bot ----

    @Test
    fun gp01_accessFollowsTheSelectedBotAndItsDefault() = runTest {
        val live = attachLive()
        live.emitMainBot(null)
        live.snapshot.put("connectors", JSONArray().put(connector("github", "connected")).put(connector("linear", "connected")))
        live.bots = JSONArray()
            .put(JSONObject().put("botId", "goat").put("connectors", JSONObject.NULL))
            .put(
                JSONObject().put("botId", "reviewer").put(
                    "connectors",
                    JSONObject().put("defaultAccess", "read_only")
                        .put("connectors", JSONObject().put("github", JSONObject().put("access", "off"))),
                ),
            )
        fun SettingsSuiteSnapshot.levels() = connectors.associate { it.id to it.access }
        val unrestricted = mapOf("github" to SettingsConnectorAccess.READ_WRITE, "linear" to SettingsConnectorAccess.READ_WRITE)
        assertEquals("A bot without limits has full access", unrestricted, live.load().levels())

        suspend fun select(bot: String) = (live.service.apply(SettingsMutation.Act("connector.bot.$bot")) as M4CResult.Success).value.levels()
        assertEquals(mapOf("github" to SettingsConnectorAccess.OFF, "linear" to SettingsConnectorAccess.READ), select("reviewer"))
        assertEquals("No level may stay from the previous bot", unrestricted, select("goat"))
    }

    @Test
    fun gp01_accessTheComputerDidNotReportIsNotShownAsALevel() = runTest {
        val live = attachLive()
        live.emitMainBot(null)
        live.snapshot.put("connectors", JSONArray().put(connector("github", "connected")))
        live.bots = null
        assertFalse(live.load().connectors.single().accessKnown)
        val ui = renderPage(live, SettingsRoute.CONNECTORS)
        ui.await("the connector") { ui.has("Read & Write") }
        assertFalse(listOf("Off", "Read", "Read & Write").any(ui::isSelected))
    }

    // ---- GP-02: connector state ----

    @Test
    fun gp02_aBrokenConnectorIsNeverShownAsConnected() = runTest {
        val live = attachLive()
        val expected = linkedMapOf(
            ("connected" to "healthy") to "Connected", ("connected" to "refused") to "Refused",
            ("connected" to "unreachable") to "Unreachable", ("connected" to "degraded") to "Degraded",
            ("connected" to "stopped") to "Stopped", ("connected" to "needs_auth") to "Needs sign-in",
            ("connected" to "needs_reconsent") to "Needs re-consent", ("failed" to "healthy") to "Failed",
            ("expired" to "healthy") to "Expired", ("installing" to "healthy") to "Installing",
            ("verifying" to "healthy") to "Installing", ("draft" to "healthy") to "Installing",
            ("pending_approval" to "refused") to "Pending approval", ("disabled" to "stopped") to "Disabled",
        )
        live.snapshot.put("connectors", JSONArray().also { list ->
            expected.keys.forEach { (state, health) -> list.put(connector("$state-$health", state, health).put("enabled", state != "disabled")) }
        })
        val shown = live.load().connectors.associate { it.id to it.status.label }
        assertEquals(expected.map { (key, label) -> "${key.first}-${key.second}" to label }.toMap(), shown)
    }

    @Test
    fun gp02_aConnectorKnownOnlyFromSettingsIsNotCalledConnected() = runTest {
        val live = attachLive()
        live.emit("""{"type":"settings","settings":{"mcpServers":{"linear":{"enabled":true}}}}""")
        live.snapshotStatus = 503
        val connector = live.load().connectors.single()
        assertEquals("Unknown", connector.status.label)
        assertFalse(connector.accessKnown)
    }

    // ---- A computer behind another one ----

    /** The connector routes name no machine, so every request for a relayed computer would act on the one in between. */
    @Test
    fun aRelayedComputerNeverShowsOrChangesTheConnectorsOfTheOneInBetween() = runTest {
        val live = attachLive()
        live.emitMainBot(JSONObject().put("enabled", true))
        live.snapshot.put("connectors", JSONArray().put(connector("linear", "connected"))).put("pendingApprovals", JSONArray().put(heldAction("apr-1", "once")))
        assertEquals(1, live.load().connectors.size)
        fun machine(id: String, name: String) = JSONObject().put("interest", "on").put(
            "status", JSONObject().put("machine", JSONObject().put("nodeId", id).put("name", name)).put("state", "online").put("online", true),
        )
        val machines = JSONArray().put(machine(ENV, "Mac Studio")).put(machine("node-2", "Laptop").put("penNodeId", "pen-2"))
        live.emit(JSONObject().put("type", "fleet").put("subId", "fleet-1").put("snapshot", JSONObject().put("machines", machines)).toString())
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope(selectedEnvironmentIds = setOf("node-2")))
        live.requests.clear()

        val laptop = live.load()
        assertFalse(laptop.connectorsReachable)
        assertTrue("Another computer's connectors: ${laptop.connectors}", laptop.connectors.isEmpty() && laptop.connectorApprovals.isEmpty())
        assertEquals("Its fast replies are not known here", null, laptop.goatBot.fastReplies)
        for (id in listOf("connector.signOut.linear", "connector.approve.apr-1", "connector.toggle.linear", "connector.oauth.login.linear")) {
            val refused = live.service.apply(SettingsMutation.Act(id))
            assertEquals(id, "Connect to this computer directly first.", (refused as? M4CResult.Failure)?.error?.message)
        }
        assertTrue("Nothing may reach the computer in between: ${live.requests}", live.requests.none { it.second.startsWith("/api/connectors/") })
        val ui = renderPage(live, SettingsRoute.CONNECTORS)
        ui.await("the explanation") { ui.has("Connect to this computer directly first.") }
        assertFalse(ui.has("No connectors installed"))
    }

    @Test
    fun agentApprovalsRevokesBotAllowFromRustEnvelopeAndRejectsUnknownKey() = runTest {
        val live = attachLive()
        live.snapshot.put("connectors", JSONArray().put(connector("gmail", "connected")))
            .put(
                "botReadOnlyAllows",
                JSONArray().put(
                    JSONObject()
                        .put("botId", "bot-1")
                        .put("connectorId", "gmail")
                        .put("accountId", "me@example.com")
                        .put("toolName", "search_mail"),
                ),
            )
        val loaded = live.load()
        assertFalse(loaded.connectorsLoadFailed)
        assertEquals(
            si.goat.mobile.features.settings.agentapprovals.StandingApprovalsLoadStatus.READY,
            si.goat.mobile.features.settings.agentapprovals.resolveStandingApprovalsStatus(loaded),
        )
        val rustId = si.goat.mobile.features.settings.agentapprovals.AgentApprovalsCore.botAllowGrantId(
            "bot-1", "gmail", "me@example.com", "search_mail",
        )
        val envelope = JSONObject().put("ok", true).put(
            "data",
            JSONObject()
                .put("waitingCount", 0)
                .put("activeLeases", JSONArray())
                .put(
                    "standing",
                    JSONArray().put(
                        JSONObject()
                            .put("grantId", rustId)
                            .put("app", "Gmail")
                            .put("account", "me@example.com")
                            .put("action", "search_mail")
                            .put("bot", "Reviewer")
                            .put("revokeKind", "bot_readonly_allow")
                            .put(
                                "revokeBotAllow",
                                JSONObject()
                                    .put("botId", "bot-1")
                                    .put("connectorId", "gmail")
                                    .put("accountId", "me@example.com")
                                    .put("toolName", "search_mail"),
                            )
                            .put("canRevoke", true),
                    ),
                )
                .put("receipts", JSONArray())
                .put("defaultReceiptsShown", 5)
                .put("isEmptyActive", false)
                .put("isRemoteReadOnly", false),
        ).toString()
        val projected = si.goat.mobile.features.settings.agentapprovals.AgentApprovalsCore.decodeProjectionEnvelope(envelope)!!
        val row = projected.standing.single()
        assertEquals("bot-1/gmail/me@example.com/search_mail", row.localGrantKey)

        // Unknown key must fail rather than report success.
        assertFalse(live.viewModel.revokeConnectorGrantResult("missing-grant-key", loaded.connectorsEnvironmentId))
        assertTrue(live.posts("/api/connectors/bot-readonly-allows/revoke").isEmpty())

        // Bot allow revoke sends the exact POST body to the bot-readonly-allows endpoint on the displayed machine.
        assertTrue(live.viewModel.revokeConnectorGrantResult(row.localGrantKey, loaded.connectorsEnvironmentId))
        val body = live.posts("/api/connectors/bot-readonly-allows/revoke").single()
        assertEquals("bot-1", body.getString("botId"))
        assertEquals("gmail", body.getString("connectorId"))
        assertEquals("me@example.com", body.getString("accountId"))
        assertEquals("search_mail", body.getString("toolName"))
    }

    @Test
    fun agentApprovalsRevokeRefusesWhenDisplayedMachineGoesOfflineAndNeverTouchesOtherMachine() = runTest {
        val live = Live(FakeNativeClientBridge())
        val envA = ENV
        val envB = "env-b24-second"
        val context = RuntimeEnvironment.getApplication()
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray()
                .put(
                    JSONObject().put("environmentId", envA).put("label", "Machine A").put("nodeId", "node-$envA")
                        .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 })).put("deviceId", "phone-dev-1")
                        .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
                )
                .put(
                    JSONObject().put("environmentId", envB).put("label", "Machine B").put("nodeId", "node-$envB")
                        .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x22 })).put("deviceId", "phone-dev-1")
                        .put("relays", JSONArray().put("wss://relay.example")).put("direct", JSONArray()),
                )
                .toString(),
        )
        val revokeTargets = java.util.concurrent.CopyOnWriteArrayList<String>()
        val sharedGrantSnapshot = JSONObject()
            .put("connectors", JSONArray().put(connector("gmail", "connected")))
            .put(
                "standingGrants",
                JSONArray().put(
                    JSONObject()
                        .put("grantId", "g-shared")
                        .put("connectorId", "gmail")
                        .put("accountId", "me@example.com")
                        .put("action", "send_email"),
                ),
            )
            .toString()
        live.client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = live.bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), applicationContext = context,
            penHttpExecute = { request, _ ->
                val env = request.optString("environmentId")
                val method = request.optString("method", "GET")
                val path = request.optString("path")
                if (method == "POST" && path == "/api/connectors/standing-grants/revoke") {
                    revokeTargets += env
                }
                val body = if (method == "GET" && path == "/api/connectors/snapshot") sharedGrantSnapshot else "{}"
                request.optString("sinkPath").takeIf { it.isNotBlank() }?.let { File(it).writeText(body) }
                JSONObject().put("status", 200).put("body", body).put("bytesWritten", body.toByteArray().size.toLong())
            },
        )
        runCurrent()
        live.viewModel = SettingsSuiteViewModelHolder().forClient(live.client, context)
        val sockA = live.bridge.openedManagedSockets.first { it.first == envA }.second.socketId
        val sockB = live.bridge.openedManagedSockets.first { it.first == envB }.second.socketId
        live.bridge.emitChange(NativeClientChange(revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = envA, socketId = sockA, attachmentEpoch = 1L, connected = true))
        live.bridge.emitChange(NativeClientChange(revision = 2L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = envB, socketId = sockB, attachmentEpoch = 1L, connected = true))
        live.bridge.emitInboundFrame(envA, sockA, JSONObject().put("type", "phone_hello").put("environmentId", envA).put("label", "Machine A").put("phoneId", "p1").toString())
        live.bridge.emitInboundFrame(envB, sockB, JSONObject().put("type", "phone_hello").put("environmentId", envB).put("label", "Machine B").put("phoneId", "p1").toString())
        runCurrent()

        val loadedA = live.load()
        assertEquals(envA, loadedA.connectorsEnvironmentId)
        assertTrue(loadedA.connectorGrants.any { it.grantId == "g-shared" })

        // Machine A goes offline while Machine B remains online with the same grant id.
        live.bridge.emitChange(NativeClientChange(revision = 3L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = envA, socketId = sockA, attachmentEpoch = 1L, connected = false))
        runCurrent()

        val revoked = live.viewModel.revokeConnectorGrantResult("g-shared", loadedA.connectorsEnvironmentId)
        assertFalse("Must refuse to revoke when displayed Machine A went offline", revoked)
        assertTrue("Must NEVER revoke Machine B's matching grant: $revokeTargets", revokeTargets.isEmpty())
    }

    @Test
    fun agentApprovalsOfflineComputerReportsErrorNotEmpty() = runTest {
        val live = attachLive()
        // Disconnect the paired host before loading Settings.
        live.bridge.emitChange(
            NativeClientChange(
                revision = 2L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = live.socketId, attachmentEpoch = 1L, connected = false,
            ),
        )
        runCurrent()
        val snapshot = live.load()
        assertTrue("Offline computer must mark connectors unread/failed", snapshot.connectorsLoadFailed)
        assertEquals(
            si.goat.mobile.features.settings.agentapprovals.StandingApprovalsLoadStatus.ERROR,
            si.goat.mobile.features.settings.agentapprovals.resolveStandingApprovalsStatus(snapshot),
        )
    }

    // ---- GP-03: held actions ----

    @Test
    fun gp03_aHeldActionNamesTheActionAndOffersOnlyTheScopesTheComputerAccepts() = runTest {
        val live = attachLive()
        live.snapshot.put("pendingApprovals", JSONArray().put(heldAction("apr-1", "once", "standing_grant_exact")))
        val ui = renderPage(live, SettingsRoute.CONNECTORS)
        ui.await("the held action") { ui.has("create_issue") }
        assertTrue(ui.texts().toString(), ui.has("Approve action: create_issue"))
        assertFalse("A held action is not an install", ui.has("Approve & install") || ui.has("Approve install"))
        assertFalse("A held action is not an email", ui.has("Approve & send"))
        assertTrue(ui.has("External send"))
        assertTrue(ui.has("This action sends something outside GOAT."))
        assertTrue(ui.has("linear / work"))
        assertFalse("The computer did not offer this scope", ui.has("Always allow for this bot"))

        ui.click("Always allow for ENG-42")
        ui.await("the approval") { live.posts("/api/connectors/approvals/approve").isNotEmpty() }
        val body = live.posts("/api/connectors/approvals/approve").single()
        assertEquals("standing_grant_exact", body.optString("scope"))
        assertTrue(body.getBoolean("approve"))
        assertEquals("hash-apr-1", body.getString("approvalHash"))
    }

    @Test
    fun gp03_allowOnceSendsNoStandingScopeAndAnExpiredRequestCannotBeApproved() = runTest {
        val live = attachLive()
        live.snapshot.put(
            "pendingApprovals",
            JSONArray().put(heldAction("apr-1", "once")).put(heldAction("apr-old", "once").put("toolName", "old_tool").put("expiresAtMs", 1_000L)),
        )
        val ui = renderPage(live, SettingsRoute.CONNECTORS)
        ui.await("both requests") { ui.has("Approve action: old_tool") }
        assertTrue(ui.has("This request has expired."))
        assertEquals("Only the open request can be approved", 1, ui.enabledCount("Allow once"))
        ui.clickEnabled("Allow once")
        ui.await("the approval") { live.posts("/api/connectors/approvals/approve").isNotEmpty() }
        val body = live.posts("/api/connectors/approvals/approve").single()
        assertEquals("apr-1", body.getString("approvalId"))
        assertFalse("Once is the default and is left out: $body", body.has("scope"))
    }

    @Test
    fun gp03_aScopeTheCardDoesNotOfferIsNeverSent() = runTest {
        val live = attachLive()
        live.snapshot.put("pendingApprovals", JSONArray().put(heldAction("apr-1", "once")))
        live.load()
        val refused = live.service.apply(SettingsMutation.Act("connector.alwaysBot.apr-1"))
        assertTrue("$refused", refused is M4CResult.Failure)
        assertTrue(live.posts("/api/connectors/approvals/approve").isEmpty())
    }

    // ---- GP-04: sign out and standing grants ----

    @Test
    fun gp04_personSignsOutAndRevokesBothKindsOfGrant() = runTest {
        val live = attachLive()
        live.snapshot.put("connectors", JSONArray().put(connector("linear", "connected")).put(connector("asana", "needs_auth", "needs_auth")))
            .put(
                "standingGrants",
                JSONArray().put(
                    JSONObject().put("grantId", "gr-1").put("accountId", "work").put("connectorId", "linear")
                        .put("action", "create_comment").put("recipientOrTarget", "ENG-7").put("createdAtMs", 1L),
                ),
            )
            .put(
                "botReadOnlyAllows",
                JSONArray().put(JSONObject().put("botId", "goat").put("connectorId", "linear").put("accountId", "work").put("toolName", "list_issues")),
            )
        live.emitMainBot(null)
        val ui = renderPage(live, SettingsRoute.CONNECTORS)
        ui.await("the grants") { ui.has("create_comment") && ui.has("list_issues") }
        assertEquals("Only a signed-in connector can be signed out", 1, ui.enabledCount("Sign out"))
        ui.click("Sign out")
        ui.await("the sign-out") { live.posts("/api/connectors/oauth/revoke").isNotEmpty() }
        assertEquals("linear", live.posts("/api/connectors/oauth/revoke").single().getString("server"))

        ui.await("the page to be ready again") { ui.enabledCount("Revoke") == 2 }
        ui.clickEnabled("Revoke")
        ui.await("the grant to be revoked") { live.posts("/api/connectors/standing-grants/revoke").isNotEmpty() }
        assertEquals("gr-1", live.posts("/api/connectors/standing-grants/revoke").single().getString("grantId"))

        ui.await("the page to be ready again") { ui.enabledCount("Revoke") == 2 }
        ui.clickEnabled("Revoke", index = 1)
        ui.await("the bot allowance to be revoked") { live.posts("/api/connectors/bot-readonly-allows/revoke").isNotEmpty() }
        val allow = live.posts("/api/connectors/bot-readonly-allows/revoke").single()
        assertEquals(listOf("goat", "linear", "work", "list_issues"), listOf("botId", "connectorId", "accountId", "toolName").map(allow::getString))
    }

    // ---- GP-05: returning from the browser ----

    @Test
    fun gp05_comingBackToTheAppShowsTheNewState() = runTest {
        val live = attachLive()
        live.snapshot.put("connectors", JSONArray().put(connector("linear", "needs_auth", "needs_auth")))
        val ui = renderPage(live, SettingsRoute.CONNECTORS)
        ui.await("the connector") { ui.has("Needs sign-in") }
        ui.pause()
        live.snapshot.put("connectors", JSONArray().put(connector("linear", "connected")))
        ui.resume()
        ui.await("the new state") { !ui.has("Needs sign-in") }
        assertTrue(ui.has("Re-authenticate"))
    }

    @Test
    fun gp05_theResultOfASignInIsReportedOnce() = runTest {
        for ((result, notice) in listOf("ok" to "Sign-in finished.", "cancelled" to "Sign-in was cancelled.", "error" to "Sign-in did not finish.")) {
            ConnectorOAuthReturns.resetForTests()
            val live = attachLive()
            live.snapshot.put("connectors", JSONArray().put(connector("linear", "needs_auth", "needs_auth")))
            val ui = renderPage(live, SettingsRoute.CONNECTORS)
            ui.await("the connector") { ui.has("Needs sign-in") }
            ui.click("Sign in")
            ui.await("the sign-in to start") { live.posts("/api/connectors/oauth/login").isNotEmpty() }
            ui.await("the page to be ready again") { ui.isEnabled("Sign in") }

            assertTrue(ConnectorOAuthReturns.offer("goat2://oauth/connector-callback?state=someone-else&result=error"))
            ui.settle()
            assertFalse("Another sign-in's return says nothing here", ui.has("Sign-in did not finish."))
            assertTrue(ConnectorOAuthReturns.offer("goat2://oauth/connector-callback?state=st-1&result=$result"))
            ui.await("the notice for $result") { ui.has(notice) }
            assertEquals("A result is used once", null, ConnectorOAuthReturns.result.value)
        }
    }

    @Test
    fun gp05_onlyAWellFormedCallbackIsRead() {
        fun parsed(url: String) = parseConnectorOAuthReturn(url)?.let { it.state to it.outcome }
        assertEquals("s" to ConnectorOAuthOutcome.OK, parsed("goat2://oauth/connector-callback?state=s"))
        assertEquals("s" to ConnectorOAuthOutcome.CANCELLED, parsed("goat2-dev://oauth/connector-callback?state=s&result=cancelled"))
        for (bad in listOf(
            "goat2://oauth/connector-callback", "goat2://oauth/connector-callback?state=a&state=b", "goat2://oauth/connector-callback?state=s&code=x",
            "goat2://oauth/connector-callback?state=s&result=maybe", "goat2://oauth/connector-callback?state=s#access_token=x",
            "https://oauth/connector-callback?state=s", "goat2://me@oauth/connector-callback?state=s", "goat2://oauth/callback?state=s",
        )) assertEquals(bad, null, parsed(bad))
        assertFalse("Other links stay with the app's router", ConnectorOAuthReturns.offer("goat2://oauth/callback?state=s"))
        assertFalse(ConnectorOAuthReturns.offer("goat2://threads/abc"))
    }

    // ---- BO-07: voice models ----

    @Test
    fun bo07_voiceModelsPointToTheComputerInsteadOfFailing() = runTest {
        val live = attachLive()
        val ui = renderPage(live, SettingsRoute.MICROPHONE)
        ui.await("the machine row") { ui.has("Manage models on Mac Studio") }
        assertTrue(ui.has("Voice models are managed on the computer."))
        assertFalse(ui.isEnabled("Manage models on Mac Studio"))
        assertTrue(live.requests.none { it.second.startsWith("/api/speech/catalog") || it.second.startsWith("/api/speech/models") })
    }

    // ---- PL-05: the phone's permissions ----

    @Test
    fun pl05_theMachinePageListsWhatTheComputerGranted() = runTest {
        val live = attachLive("orchestration:read", "terminal:read", "filesystem:read")
        val ui = render { SettingsEnvironmentDetailScreen(ENV, live.client, SettingsActions({ true }, {}, {})) }
        ui.await("the permissions row") { ui.has("Your permissions") }
        ui.click("Your permissions")
        val granted = setOf("Read threads & status", "Browse files", "View terminals")
        val refused = setOf("Run & approve agents", "Change phone-safe settings", "Edit files", "Control terminals", "Read usage & diagnostics")
        val rows = ui.texts()
        fun state(label: String) = rows.indexOf(label).takeIf { it >= 0 }?.let { rows.getOrNull(it + 1) }
        for (label in granted) assertEquals(label, "Allowed", state(label))
        for (label in refused) assertEquals(label, "Not granted", state(label))
        assertFalse("A fixed row says nothing about this phone", ui.has("Host maintenance"))
    }

    // ---- Harness ----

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
        const val ENV = "env-b24-a7"
        const val FAST_REPLIES = "Fast replies"
    }
}
