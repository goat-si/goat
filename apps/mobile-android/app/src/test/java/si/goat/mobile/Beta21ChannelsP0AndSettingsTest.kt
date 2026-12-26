package si.goat.mobile

import android.os.*
import androidx.activity.ComponentActivity
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.*
import androidx.compose.ui.semantics.*
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.AnnotatedString
import java.time.Duration
import kotlinx.coroutines.*
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.test.*
import org.json.*
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import org.robolectric.*
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.ffi.*
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.*
import si.goat.mobile.designsystem.theme.*
import si.goat.mobile.features.bots.parseLiveBotProfile
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.*
import si.goat.mobile.features.settings.bot.*
import si.goat.mobile.features.settings.machines.*
import si.goat.mobile.features.settings.pages.*
import si.goat.mobile.features.settings.scheduledtasks.*
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .21 lane A3: real channel operations, bot profile, default machine, computer theme, proactive bot. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
// Compose keeps one dispatcher per Robolectric sandbox. No other class renders on SDK 33, so this one cannot disturb them.
@Config(sdk = [33], qualifiers = "w411dp-h6000dp-mdpi")
class Beta21ChannelsP0AndSettingsTest {

    private var openUi: Ui? = null

    @Before
    fun setUp() {
        SettingsLiveSubscriptionStore.resetForTesting()
        ComputerThemeChoice.set(null)
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
    }

    @After
    fun tearDown() {
        closeUi()
        SettingsLiveSubscriptionStore.resetForTesting()
        RustPreferencesStoreAdapter.resetForTests()
        RustWave2SettingsAdapter.resetForTests()
    }

    // ---- P0-02: channel operations reach the computer ----

    @Test
    fun connectSendsStartOauthToTheComputer() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { rpc -> true to if (channelOp(rpc) == "start_oauth") oauthStart("https://slack.com/a") else emptyAnswer(rpc) }
        service.apply(SettingsMutation.Act(SettingsControlIds.CHANNEL_CONNECT_PREFIX + SettingsChannelPlatform.SLACK.name))
        runCurrent()
        val request = channelRequests(bridge).single { it.getString("op") == "start_oauth" }
        assertEquals("slack", request.getString("platform"))
        assertEquals("mobile", request.getString("clientSurface"))
    }

    @Test
    fun connectReportsTheComputersRefusal() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { rpc -> if (channelOp(rpc) == "start_oauth") false to "{}" else true to emptyAnswer(rpc) }
        val result = service.apply(SettingsMutation.Act(SettingsControlIds.CHANNEL_CONNECT_PREFIX + SettingsChannelPlatform.DISCORD.name))
        assertTrue("A refused connect must fail, got $result", result is M4CResult.Failure)
    }

    @Test
    fun signInReturnCompletesOnTheComputerThatStartedIt() = runTest {
        val opened = mutableListOf<String>()
        val sent = mutableListOf<Pair<String, JSONObject>>()
        val client = channelClient(sent, opened) { op ->
            if (op == "start_oauth") oauthStart("https://slack.com/oauth/v2/authorize?state=s") else connectionAnswer()
        }
        assertEquals(BotChannelOutcome.Ok(ChannelConnectStarted.BrowserOpened), client.connect(ENV, SettingsChannelPlatform.SLACK))
        assertEquals(listOf("https://slack.com/oauth/v2/authorize?state=s"), opened)
        assertEquals(BotChannelOperationsClient.CALLBACK_URI, sent.single().second.getString("callbackOrigin"))
        val forged = client.completeOAuth(BotChannelOperationsClient.CALLBACK_URI + "?handoff=h1&state=someone-elses-state")
        assertEquals(BotChannelFailure.STATE_MISMATCH, (forged as BotChannelOutcome.Failed).reason)
        assertEquals("A forged return must not reach the computer", 1, sent.size)
        assertEquals("Acme", (client.completeOAuth(BotChannelOperationsClient.CALLBACK_URI + "?handoff=h1&state=$OAUTH_STATE") as BotChannelOutcome.Ok).value.title)
        val request = sent.last().also { assertEquals(ENV, it.first) }.second
        assertEquals("complete_oauth", request.getString("op"))
        assertEquals("h1", request.getString("handoffCode"))
        assertEquals(OAUTH_STATE, request.getString("state"))
        assertNull(client.pendingOAuth)
    }

    @Test
    fun connectFailsWhenThePageCannotOpenOrIsUnsafe() = runTest {
        val blocked = BotChannelOperationsClient({ false }, { 0L }) { _, _, _ ->
            CoreValueResult.Success(oauthStart("https://discord.com/oauth2/authorize"))
        }
        val failed = blocked.connect(ENV, SettingsChannelPlatform.DISCORD) as BotChannelOutcome.Failed
        assertEquals(BotChannelFailure.CANNOT_OPEN, failed.reason)
        assertNull(blocked.pendingOAuth)
        val opened = mutableListOf<String>()
        val unsafe = channelClient(mutableListOf(), opened) { oauthStart("https://evil.example/start") }
        assertEquals(BotChannelOutcome.Failed(BotChannelFailure.UNSAFE_URL), unsafe.connect(ENV, SettingsChannelPlatform.TELEGRAM))
        assertTrue(opened.isEmpty())
    }

    @Test
    fun byobSendsTheTokensAndReportsRefusalWithoutLeakingThem() = runTest {
        val token = "xoxb-1111-secret"
        val sent = mutableListOf<Pair<String, JSONObject>>()
        var accept = false
        val client = BotChannelOperationsClient({ true }, { 0L }) { env, _, params ->
            sent += env to params.getJSONObject("request")
            if (accept) CoreValueResult.Success(connectionAnswer()) else CoreValueResult.Failure("invalid_token for $token")
        }
        val controller = BotChannelsController(client, ENV, this)
        var cleared = false
        fun save() = controller.saveByob(SettingsChannelPlatform.SLACK, "Mac Studio", token, "xapp-1-secret", "", null, { it.name }) { cleared = true }
        save()
        testScheduler.advanceUntilIdle()
        val refused = controller.notes.getValue("byob.SLACK")
        assertTrue(refused.error)
        assertFalse(refused.host.orEmpty().contains(token))
        assertFalse("The form keeps its text after a refusal", cleared)
        val request = sent.first().second
        assertEquals("configure_byob", request.getString("op"))
        assertEquals(token, request.getJSONObject("credentials").getString("botToken"))
        assertEquals("xapp-1-secret", request.getJSONObject("credentials").getString("appToken"))
        accept = true
        save()
        testScheduler.advanceUntilIdle()
        assertFalse(controller.notes.getValue("byob.SLACK").error)
        assertTrue(cleared)
    }

    @Test
    fun byobChecksTokensBeforeSendingAndTheAnswerAfter() = runTest {
        val sent = mutableListOf<Pair<String, JSONObject>>()
        val client = channelClient(sent) { connectionAnswer() }
        suspend fun reason(platform: SettingsChannelPlatform, bot: String, app: String = "") =
            (client.configureByob(ENV, platform, bot, app) as BotChannelOutcome.Failed).reason
        assertEquals(BotChannelFailure.SLACK_APP_TOKEN, reason(SettingsChannelPlatform.SLACK, "xoxb-1", "wrong"))
        assertEquals(BotChannelFailure.SLACK_BOT_TOKEN, reason(SettingsChannelPlatform.SLACK, "wrong", "xapp-1"))
        assertEquals(BotChannelFailure.BOT_TOKEN, reason(SettingsChannelPlatform.DISCORD, " "))
        assertTrue(sent.isEmpty())
        val empty = channelClient(sent) { "{}" }.configureByob(ENV, SettingsChannelPlatform.TELEGRAM, "123456:token")
        assertEquals("An empty answer is never success", BotChannelOutcome.Failed(BotChannelFailure.UNEXPECTED_ANSWER), empty)
    }

    @Test
    fun connectionActionsSendTheirOwnOperation() = runTest {
        val sent = mutableListOf<Pair<String, JSONObject>>()
        val client = channelClient(sent) { op ->
            when (op) {
                "list_connections" -> connectionsAnswer(connectionJson())
                "test_ping" -> answer("ping", "ping", JSONObject().put("ok", false).put("message", "token_revoked"))
                "issue_link_code" -> answer("link_code", "linkCode", JSONObject().put("code", "ABC123").put("expiresAt", "soon"))
                else -> connectionAnswer()
            }
        }
        val connection = (client.connections(ENV) as BotChannelOutcome.Ok).value.single()
        assertEquals("U1", connection.linkedUsers.single().externalUserId)
        val controller = BotChannelsController(client, ENV, this)
        controller.ping(connection)
        testScheduler.advanceUntilIdle()
        assertTrue("A failed ping is an error", controller.notes.getValue(connection.connectionId).error)
        val code = (client.issueLinkCode(ENV, connection) as BotChannelOutcome.Ok).value
        assertEquals("link ABC123", channelLinkCommand(connection, code.code))
        assertTrue(client.reconnect(ENV, connection) is BotChannelOutcome.Ok && client.unlinkUser(ENV, connection, "U1") is BotChannelOutcome.Ok)
        assertEquals("U1", sent.last().second.getString("externalUserId"))
        assertTrue(client.updateBindings(ENV, connection, listOf(ChannelBotBinding("C1", "goat"))) is BotChannelOutcome.Ok)
        assertEquals("C1", sent.last().second.getJSONArray("botBindings").getJSONObject(0).getString("scopeId"))
        assertEquals(
            listOf("list_connections", "get_connection", "test_ping", "issue_link_code", "reconnect", "unlink_user", "update_routing"),
            sent.map { it.second.getString("op") },
        )
        assertTrue(sent.drop(1).all { it.second.getString("connectionId") == "slack-1" })
    }

    @Test
    fun toolOptInsUseSlackChannelAndNeedTheSavedValuesBack() = runTest {
        val methods = mutableListOf<String>()
        var saved = JSONObject().put("members", true)
        val client = BotChannelOperationsClient({ true }, { 0L }) { _, method, params ->
            if (method == "slack_channel") {
                methods += params.getJSONObject("request").getString("op")
                CoreValueResult.Success(
                    JSONObject().put("slackChannel", JSONObject().put("config", JSONObject().put("toolOptIns", saved))).toString(),
                )
            } else CoreValueResult.Success(connectionsAnswer(connectionJson()))
        }
        val connection = (client.connections(ENV) as BotChannelOutcome.Ok).value.single()
        assertTrue(client.setToolOptIns(ENV, connection, SlackToolOptIns(members = true)) is BotChannelOutcome.Ok)
        assertEquals(listOf("set_tool_opt_ins"), methods)
        saved = JSONObject().put("members", false)
        val ignored = client.setToolOptIns(ENV, connection, SlackToolOptIns(members = true)) as BotChannelOutcome.Failed
        assertEquals(BotChannelFailure.UNEXPECTED_ANSWER, ignored.reason)
    }

    @Test
    fun toolOptInsSendTheWorkspaceWithTheLastSeenValuesOrNeither() = runTest {
        val sent = mutableListOf<JSONObject>()
        suspend fun save(connection: JSONObject) {
            val client = BotChannelOperationsClient({ true }, { 0L }) { _, method, params ->
                if (method == "slack_channel") sent += params.getJSONObject("request")
                CoreValueResult.Success(connectionsAnswer(connection))
            }
            client.setToolOptIns(ENV, (client.connections(ENV) as BotChannelOutcome.Ok).value.single(), SlackToolOptIns(search = true))
        }
        val tools = JSONObject().put("members", true)
        save(connectionJson().put("slackToolOptIns", tools).put("externalScopeId", "T1"))
        save(connectionJson().put("slackToolOptIns", tools))
        assertEquals("T1", sent[0].getString("teamId"))
        assertTrue(sent[0].getJSONObject("expectedToolOptIns").getBoolean("members"))
        assertFalse(sent[1].has("teamId") || sent[1].has("expectedToolOptIns"))
    }

    @Test
    fun aLostAnswerKeepsTheSignInAndAnAnsweredLinkIsNotReplayed() = runTest {
        var online = false
        var completions = 0
        val client = BotChannelOperationsClient({ true }, { 0L }) { _, _, params ->
            if (params.getJSONObject("request").getString("op") == "start_oauth") CoreValueResult.Success(oauthStart("https://slack.com/a"))
            else {
                completions += 1
                if (online) CoreValueResult.Success(connectionAnswer()) else CoreValueResult.Failure("offline", isUnavailable = true)
            }
        }
        val url = BotChannelOperationsClient.CALLBACK_URI + "?handoff=h1&state_ref=ref-1"
        client.connect(ENV, SettingsChannelPlatform.SLACK)
        assertTrue(client.completeOAuth(url) is BotChannelOutcome.Failed)
        assertTrue("The sign-in waits for a retry", client.pendingOAuth != null)
        assertFalse(client.isAnswered(url))
        online = true
        assertTrue(client.completeOAuth(url) is BotChannelOutcome.Ok)
        assertNull(client.pendingOAuth)
        client.connect(ENV, SettingsChannelPlatform.SLACK)
        assertFalse("The old link must not answer the new sign-in", BotChannelsController(client, ENV, this).onCallback(url))
        assertEquals(2, completions)
    }

    @Test
    fun onlyAVerifiedDeclineExpiryOrCancelEndsTheSignIn() = runTest {
        var now = 0L
        val client = BotChannelOperationsClient({ true }, { now }) { _, _, _ -> CoreValueResult.Success(oauthStart("https://slack.com/a")) }
        suspend fun answer(query: String): BotChannelFailure {
            client.connect(ENV, SettingsChannelPlatform.SLACK)
            return (client.completeOAuth(BotChannelOperationsClient.CALLBACK_URI + "?" + query) as BotChannelOutcome.Failed).reason
        }
        assertEquals(BotChannelFailure.DECLINED, answer("state_ref=x&error=1"))
        assertEquals(BotChannelFailure.DECLINED, answer("state=x&state=&state_ref=x&error=1"))
        assertTrue("Any page can open such a link", client.pendingOAuth != null)
        assertEquals(BotChannelFailure.DECLINED, answer("state=$OAUTH_STATE&error=1"))
        assertNull(client.pendingOAuth)
        now = 5_000_000_000_000L
        assertEquals(BotChannelFailure.EXPIRED, answer("state=$OAUTH_STATE&handoff=h"))
        assertNull(client.pendingOAuth)
        client.connect(ENV, SettingsChannelPlatform.SLACK)
        val controller = BotChannelsController(client, ENV, this)
        controller.cancelSignIn()
        assertNull(client.pendingOAuth)
        assertFalse(controller.onCallback(BotChannelOperationsClient.CALLBACK_URI + "?state=$OAUTH_STATE&handoff=late"))
        assertTrue("A late return says that nothing waits for it", controller.loadError!!.error)
    }

    @Test
    fun aPreviewClientNeverReachesTheComputer() = runTest {
        liveService(FakeNativeClientBridge())
        assertTrue(AttachedLiveSettings.service != null)
        SettingsSuiteViewModelHolder().forClient(PreviewGoatCoreClient(), RuntimeEnvironment.getApplication())
        assertNull(AttachedLiveSettings.service)
        assertNull(AttachedLiveSettings.roster)
    }

    // ---- P1-62: main bot profile ----

    @Test
    fun profilePatchHasOnlyWhatChanged() {
        val saved = BotProfileDraft("GOAT Bot", runtimeMode = null, finalConfirm = null)
        assertEquals(0, botProfilePatch(saved, saved).length())
        val patch = botProfilePatch(saved, saved.copy(avatar = "hex", runtimeMode = "auto", finalConfirm = false))
        assertEquals(setOf("face", "runtimeMode", "finalConfirm"), patch.keys().asSequence().toSet())
        assertEquals("hex", patch.getJSONObject("face").getString("shape"))
        assertFalse(patch.getJSONObject("face").getBoolean("goat"))
        val photo = botProfilePatch(saved, saved.copy(imageUrl = "/api/bots/avatars/a.png", imageCrop = "rounded")).getJSONObject("face")
        assertEquals("rounded", photo.getString("imageCrop"))
    }

    @Test
    fun profileSaveNeedsTheChangesBackFromTheComputer() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        var keepsFinalConfirm = false
        bridge.rpcResponder = { rpc ->
            if (rpc.method == "update_bot") {
                val bot = JSONObject(rpc.paramsJson).put("botId", "goat")
                if (!keepsFinalConfirm) bot.remove("finalConfirm")
                true to JSONObject().put("bot", bot).toString()
            } else true to emptyAnswer(rpc)
        }
        val patch = JSONObject().put("runtimeMode", "approval-required").put("finalConfirm", true)
        assertTrue("An older computer drops the field", service.saveMainBotImpl(ENV, patch) is M4CResult.Failure)
        keepsFinalConfirm = true
        assertTrue(service.saveMainBotImpl(ENV, patch) is M4CResult.Success)
        val sent = JSONObject(bridge.sentRpcs.last { it.method == "update_bot" }.paramsJson)
        assertEquals("approval-required", sent.getString("runtimeMode"))
        assertTrue(sent.getBoolean("finalConfirm"))
    }

    @Test
    fun unknownSavedTextIsNeverReplacedAndTheRosterHasTheRealValues() {
        val unknown = BotProfileDraft("GOAT Bot", instructions = null, faceKnown = false)
        assertEquals(0, botProfilePatch(unknown, unknown.copy(instructions = "new", avatar = "hex")).length())
        val row = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", "t")
        assertEquals("" to false, parseLiveBotProfile(row)?.let { it.instructions to it.finalConfirm })
        val full = parseLiveBotProfile(row.put("instructions", "Be brief").put("runtimeMode", "auto").put("finalConfirm", true))
        assertEquals(listOf("Be brief", "auto", true), listOf(full?.instructions, full?.runtimeMode, full?.finalConfirm))
    }

    @Test
    fun aRecreatedEditorComparesWithTheValuesItStartedFrom() {
        var computer = BotProfileDraft("GOAT Bot", instructions = "old")
        var registry = SaveableStateRegistry(null) { true }
        var baseline: BotProfileDraft? = null
        var time = "08:30"
        fun open() = render(registry) {
            baseline = rememberProfileBaseline { computer }
            SavedField(time, R.string.b21_proactive_title, enabled = true) {}
        }
        open()
        val state = registry.performSave()
        closeUi()
        registry = SaveableStateRegistry(state) { true }
        computer = computer.copy(instructions = "new")
        time = "07:15"
        assertFalse("An untouched field has nothing to save", open().has("Save"))
        assertEquals("Newer text on the computer must not turn the untouched draft into an edit", "old", baseline?.instructions)
    }

    // ---- P1-64: default machine ----

    @Test
    fun defaultMachineFollowsTheComputerAndCanBeSetBack() = runTest {
        var host = "last"
        val saved = mutableListOf<String>()
        val controller = DefaultMachineController(this, { JSONObject().put(DEFAULT_MACHINE_KEY, host) }) { saved += it; host = it; M4CResult.Success(Unit) }
        controller.refresh()
        host = "hub"
        controller.choose("last")
        testScheduler.advanceUntilIdle()
        assertEquals("The page still showed last, but the computer had hub", listOf("last"), saved)
        assertEquals("last", controller.value)
    }

    @Test
    fun defaultMachineIsSavedOnlyWhenTheSettingsShowIt() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        val socket = bridge.openedManagedSockets.last().second.socketId
        fun settingsFrame(value: String) =
            bridge.emitInboundFrame(ENV, socket, """{"type":"settings","settings":{"$DEFAULT_MACHINE_KEY":"$value"}}""")
        settingsFrame("last")
        bridge.rpcResponder = { rpc -> true to emptyAnswer(rpc) }
        assertTrue("Accepted but ignored is a failure", service.saveDefaultMachineImpl(ENV, "node-2") is M4CResult.Failure)
        bridge.rpcResponder = { rpc ->
            if (rpc.method == "update_settings") settingsFrame(JSONObject(rpc.paramsJson).getString(DEFAULT_MACHINE_KEY))
            true to emptyAnswer(rpc)
        }
        assertTrue(service.saveDefaultMachineImpl(ENV, "node-2") is M4CResult.Success)
    }

    @Test
    fun defaultMachineChoicesKeepAnUnknownSavedMachine() {
        val options = defaultMachineOptions(
            fleet = listOf(DefaultMachineOption("n1", "Studio", environmentId = "env-1")),
            paired = listOf(DefaultMachineOption("env-1", "Studio"), DefaultMachineOption("env-2", "Studio", online = false)),
            saved = "gone",
        )
        assertEquals(listOf("last", "hub", "n1", "env-2", "gone"), options.map { it.value })
    }

    // ---- P1-67: computer theme ----

    private fun pushAppearance(appearance: JSONObject) =
        SettingsLiveSubscriptionStore.acceptFrame(ENV, JSONObject().put("type", "appearance_updated").put("appearance", appearance))

    private fun customTheme(vararg colors: Pair<String, String>, selected: String = "agent-1") = JSONObject().put("themeId", selected).put(
        "environmentTheme",
        JSONObject().put("id", "agent-1").put("label", "Agent").put("appearance", "dark")
            .put("colors", JSONObject().apply { colors.forEach { (k, v) -> put(k, v) } }),
    )

    @Test
    fun customComputerThemeColoursTheApp() {
        val stock = GoatThemePalettes.tokensFor(GoatThemePaletteId.STOCK, true)
        val tokens = computerThemeTokens(customTheme("canvas" to "#102030", "surface" to "#182838"), darkTheme = true, phoneHasOwnTheme = true)
        assertEquals(Color(0xFF102030), tokens?.screen)
        assertEquals(Color(0xFF182838), tokens?.card)
        assertEquals("Primary controls stay neutral", stock.primary, tokens?.primary)
        assertNull("No light colours", computerThemeTokens(customTheme("canvas" to "#102030"), darkTheme = false, phoneHasOwnTheme = false))
        assertNull("Not the selected theme", computerThemeTokens(customTheme("canvas" to "#102030", selected = "other"), true, true))
        assertNull(computerThemeTokens(null, true, false))
    }

    @Test
    fun unreadableAndUnsafeThemeColoursAreReplaced() {
        val stock = GoatThemePalettes.tokensFor(GoatThemePaletteId.STOCK, true)
        val tokens = computerThemeTokens(customTheme("canvas" to "url(evil)", "text" to "#111111"), true, false)
        assertEquals(stock.screen, tokens?.screen)
        assertEquals(stock.foreground, tokens?.foreground)
        assertEquals(listOf(null, null), listOf(safeThemeColor("var(--x)"), safeThemeColor("rgb(1, 2)")))
        assertEquals(Color(0xFFFF0000), safeThemeColor("rgb(255 0 0)"))
        assertEquals(Color(0x80FF0000), safeThemeColor("#ff000080"))
        assertEquals(1f, safeThemeColor("oklch(100% 0 0)")!!.red, 0.01f)
    }

    @Test
    fun builtInComputerPaletteYieldsToThePhonesOwnTheme() {
        val ocean = JSONObject().put("themeId", "ocean")
        assertEquals(GoatThemePalettes.tokensFor(GoatThemePaletteId.OCEAN, true), computerThemeTokens(ocean, true, phoneHasOwnTheme = false))
        assertNull(computerThemeTokens(ocean, true, phoneHasOwnTheme = true))
    }

    @Test
    fun appearanceIsReadAgainWhenAPushLandsDuringTheRead() = runTest {
        var reads = 0
        SettingsLiveSubscriptionStore.refreshAppearance(ENV) {
            reads += 1
            if (reads == 1) pushAppearance(JSONObject().put("themeId", "new"))
            JSONObject().put("themeId", if (reads == 1) "old" else "new")
        }.also { assertEquals(2, reads) }
        assertEquals("new", SettingsLiveSubscriptionStore.appearanceByEnv.value[ENV]?.optString("themeId"))
    }

    @Test
    fun computerThemeChoiceSurvivesARestart() = runTest {
        liveService(FakeNativeClientBridge()).apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_SYNC_COMPUTER, false))
        assertEquals(false, ComputerThemeChoice.follow.value)
        ComputerThemeChoice.set(null)
        val restarted = liveService(FakeNativeClientBridge())
        restarted.loadSnapshot()
        assertFalse(restarted.preferencesStoreSnapshot().syncHostTheme)
        ComputerThemeChoice.load(SettingsLocalPrefsStore({ RuntimeEnvironment.getApplication() }))
        assertEquals(false, ComputerThemeChoice.follow.value)
    }

    // ---- P1-69: Proactive Bot ----

    private fun proactiveSettings() = JSONObject("""{"enabled":false,"sources":{"githubEnabled":true,"slackEnabled":false}}""")

    @Test
    fun proactiveSettingsKeepUnknownFieldsAndShowOnlySavedValues() = runTest {
        val saves = mutableListOf<JSONObject>()
        var accept = false
        val controller = ProactiveBotController(
            ENV, this,
            read = { proactiveSettings().put("futureField", 7) },
            save = { saves += it; if (accept) M4CResult.Success(Unit) else M4CResult.Failure(M4CServiceError.ValidationFailed("no")) },
            action = { M4CResult.Success(JSONObject()) },
        )
        controller.load()
        testScheduler.advanceUntilIdle()
        controller.update { put("enabled", true) }
        testScheduler.advanceUntilIdle()
        assertEquals("no", controller.error)
        assertFalse(controller.settings!!.getBoolean("enabled"))
        accept = true
        controller.updateSources { put("slackEnabled", true) }
        testScheduler.advanceUntilIdle()
        assertNull(controller.error)
        assertEquals(7, saves.last().getInt("futureField"))
        val sources = saves.last().getJSONObject("sources")
        assertTrue(sources.getBoolean("slackEnabled") && sources.getBoolean("githubEnabled"))
    }

    @Test
    fun proactiveActionsReachTheComputer() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "proactive_action") """{"proactive":{"message":"done"}}""" else emptyAnswer(rpc) }
        val result = service.proactiveActionImpl(ENV, JSONObject().put("action", "run_now").put("forceIncludeRecent", true))
        assertEquals("done", (result as M4CResult.Success).value.getString("message"))
        val sent = JSONObject(bridge.sentRpcs.last { it.method == "proactive_action" }.paramsJson)
        assertEquals("run_now", sent.getJSONObject("action").getString("action"))
    }

    @Test
    fun proactiveSaveKeepsAChangeMadeOnTheComputerMeanwhile() = runTest {
        var host = proactiveSettings()
        val saves = mutableListOf<JSONObject>()
        val controller = ProactiveBotController(
            ENV, this, read = { host }, save = { saves += it; M4CResult.Success(Unit) }, action = { M4CResult.Success(JSONObject()) },
        )
        controller.load()
        testScheduler.advanceUntilIdle()
        host = proactiveSettings().put("morningBriefingTime", "07:15")
        for (key in listOf("enabled", "paused")) {
            controller.update { put(key, true) }
            testScheduler.advanceUntilIdle()
        }
        assertEquals("07:15", saves.last().getString("morningBriefingTime"))
        assertTrue("The first change stays although no new reading came", saves.last().getBoolean("enabled"))
    }

    @Test
    fun proactiveSaveKeepsTheDeliveryModeTheComputerSent() = runTest {
        for (mode in listOf("card_only", "chat_and_card", "a_later_mode", null)) {
            val saves = mutableListOf<JSONObject>()
            val controller = ProactiveBotController(
                ENV, this,
                read = { proactiveSettings().apply { mode?.let { put("deliveryMode", it) } } },
                save = { saves += it; M4CResult.Success(Unit) },
                action = { M4CResult.Success(JSONObject()) },
            )
            controller.load()
            testScheduler.advanceUntilIdle()
            controller.update { put("enabled", true) }
            testScheduler.advanceUntilIdle()
            controller.updateSources { put("slackEnabled", true) }
            testScheduler.advanceUntilIdle()
            assertEquals(2, saves.size)
            for (sent in saves) {
                assertEquals(mode != null, sent.has("deliveryMode"))
                if (mode != null) assertEquals(mode, sent.getString("deliveryMode"))
            }
        }
    }

    @Test
    fun proactiveSwitchesWaitForTheComputerThenFollowTheHostDefaults() = runTest {
        var host: JSONObject? = null
        val saves = mutableListOf<JSONObject>()
        val controller = ProactiveBotController(
            ENV, this, read = { host }, save = { saves += it; M4CResult.Success(Unit) }, action = { M4CResult.Success(JSONObject()) },
        )
        val ui = render { ProactiveBotSettingsSection(controller, "Mac Studio", canWrite = true) }
        controller.load()
        testScheduler.advanceUntilIdle()
        ui.settle()
        assertFalse("Nothing is shown as on before the computer's settings are read", ui.has("Enable Proactive Bot"))
        controller.update { put("enabled", true) }
        testScheduler.advanceUntilIdle()
        assertTrue("Nothing is saved before the computer's settings are read", saves.isEmpty())

        host = JSONObject().put("paused", false)
        controller.load()
        testScheduler.advanceUntilIdle()
        ui.settle()
        assertTrue(ui.isOn("Enable Proactive Bot"))
        assertTrue(ui.isOn("Threads"))
        assertTrue(ui.isOn("GitHub"))
        assertFalse(ui.isOn("Slack"))
        assertFalse(ui.isOn("Discord"))
    }

    @Test
    fun savedTextNeverComesBackAsAnEditAndUnsavedTextSurvivesARestore() {
        var saved by mutableStateOf("C1")
        var registry = SaveableStateRegistry(null) { true }
        fun open() = render(registry) { SavedField(saved, R.string.b21_proactive_title, enabled = true) { saved = it } }
        open().type("C1, C2")
        val state = registry.performSave()
        closeUi()
        registry = SaveableStateRegistry(state) { true }
        val ui = open()
        ui.click("Save")
        assertEquals("C1, C2", saved)
        saved = "C1"
        ui.settle()
        assertFalse("The computer went back to C1 and nothing was typed since", ui.has("Save"))
    }

    // ---- P2-79: GOAT Bot routines ----

    @Test
    fun aRoutineBoundToABotChatIsABotRoutine() {
        val task = ScheduledTaskRecord(
            id = "t1", environmentId = ENV, title = "Daily", prompt = "Hi", enabled = true,
            schedule = ScheduledTaskSchedule.Interval(60), projectId = "p1", threadId = "thr_bot",
        )
        assertEquals("Scout", botRoutineName(task, mapOf("thr_bot" to "Scout")))
        assertNull(botRoutineName(task, mapOf("thr_other" to "Scout")))
        assertNull(botRoutineName(task.copy(threadId = null), mapOf("thr_bot" to "Scout")))
        assertEquals("GOAT Bot", botRoutineName(task.copy(goatBotRoutine = true), emptyMap()))
    }

    // ---- Rendered screens ----

    private fun TestScope.screen(
        bridge: FakeNativeClientBridge,
        content: @Composable (SettingsSuiteSnapshot, SettingsSuiteViewModel) -> Unit,
    ): Ui {
        val client = attachLiveClient(bridge, UnconfinedTestDispatcher(testScheduler))
        val viewModel = SettingsSuiteViewModelHolder().forClient(client, RuntimeEnvironment.getApplication())
        val ui = render {
            val state by viewModel.uiState.collectAsState()
            (state.loadState as? SettingsSuiteLoadState.Loaded)?.let { content(it.snapshot, viewModel) }
        }
        viewModel.load()
        testScheduler.advanceUntilIdle()
        ui.settle()
        return ui
    }

    /** Lets coroutines on both the test scheduler and the main looper finish. */
    private fun TestScope.awaitText(ui: Ui, text: String) = ui.await(text) {
        testScheduler.advanceUntilIdle()
        ui.has(text)
    }

    @Test
    fun channelsPageConnectsForRealAndShowsTheRefusal() = runTest {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc -> if (channelOp(rpc) == "start_oauth") false to "{}" else true to emptyAnswer(rpc) }
        val ui = screen(bridge) { snapshot, viewModel ->
            SettingsChannelsScreen(snapshot, viewModel.uiState.collectAsState().value, viewModel)
        }
        awaitText(ui, "Connect Slack")
        ui.click("Connect Slack")
        // The fake bridge has no field for the computer's message, so the client's own refusal text shows, without the method name.
        awaitText(ui, "The host couldn't complete this request.")
        assertFalse(ui.has("bot_channel"))
        assertEquals("slack", channelRequests(bridge).last { it.getString("op") == "start_oauth" }.getString("platform"))
        assertFalse(ui.has("connected."))
    }

    @Test
    fun goatBotPageHasProactiveSettingsAndMachinesPageHasTheDefaultMachine() = runTest {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc -> true to if (rpc.method == "proactive_action") """{"proactive":{}}""" else emptyAnswer(rpc) }
        val ui = screen(bridge) { snapshot, viewModel ->
            val controller = rememberProactiveBotController(AttachedLiveSettings.service, ENV, connected = true)
            ProactiveBotSettingsSection(controller, "Mac Studio", canWrite = true)
            DefaultMachineSection(snapshot, rememberDefaultMachineController(snapshot))
        }
        val socket = bridge.openedManagedSockets.last().second.socketId
        bridge.emitInboundFrame(ENV, socket, """{"type":"settings","settings":{"$DEFAULT_MACHINE_KEY":"last"}}""")
        awaitText(ui, "Update GOAT on Mac Studio to use Proactive Bot.")
        val both = JSONObject().put(DEFAULT_MACHINE_KEY, "last").put("proactiveBot", proactiveSettings())
        bridge.emitInboundFrame(ENV, socket, JSONObject().put("type", "settings").put("settings", both).toString())
        awaitText(ui, "Enable Proactive Bot")
        awaitText(ui, "Default machine on")
        assertTrue(ui.has("Last used"))
    }

    @Test
    fun computerThemeRecoloursTheAppWithoutResettingIt() = runTest {
        val client = attachLiveClient(FakeNativeClientBridge(), UnconfinedTestDispatcher(testScheduler))
        ComputerThemeChoice.set(true)
        var compositions = 0
        var screen = Color.Unspecified
        val ui = render {
            ComputerThemedApp(client, AppPreferences(), darkTheme = true) {
                remember { compositions += 1 }
                screen = GoatTheme.colors.screen
            }
        }
        val phone = screen
        pushAppearance(customTheme("canvas" to "#102030"))
        ui.await("the computer's colour") { screen == Color(0xFF102030) }
        ComputerThemeChoice.set(false)
        ui.await("the phone's own colour") { screen == phone }
        assertEquals("The screens inside keep their state", 1, compositions)
    }

    // ---- Harness ----

    /** Own recomposer: the default one stays bound to the first Robolectric test (Beta21SettingsUsageWorktreesTest). */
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

        fun isOn(label: String): Boolean = nodes()
            .filter { node -> textsOf(node).any { it == label } }
            .firstNotNullOf { it.config.getOrNull(SemanticsProperties.ToggleableState) } == ToggleableState.On

        private fun clickable(label: String) = nodes().filter { node ->
            textsOf(node).any { it == label } && node.config.getOrNull(SemanticsActions.OnClick) != null
        }

        fun click(label: String) {
            val target = clickable(label).lastOrNull() ?: throw AssertionError("No clickable '$label' in ${texts()}")
            target.config[SemanticsActions.OnClick].action?.invoke()
            settle()
        }

        fun type(text: String) {
            nodes().firstNotNullOf { it.config.getOrNull(SemanticsActions.SetText) }.action?.invoke(AnnotatedString(text))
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

    private fun closeUi() {
        openUi?.close()
        openUi = null
    }

    private fun render(registry: SaveableStateRegistry, content: @Composable () -> Unit) =
        render { CompositionLocalProvider(LocalSaveableStateRegistry provides registry, content) }

    private fun render(content: @Composable () -> Unit): Ui {
        closeUi()
        return Ui(content).also { openUi = it }
    }

    private fun channelClient(
        sent: MutableList<Pair<String, JSONObject>>,
        opened: MutableList<String> = mutableListOf(),
        respond: (String) -> String,
    ) = BotChannelOperationsClient({ opened += it; true }, { 0L }) { env, _, params ->
        val request = params.getJSONObject("request")
        sent += env to request
        CoreValueResult.Success(respond(request.getString("op")))
    }

    private fun answer(kind: String, field: String, value: Any, more: JSONObject.() -> Unit = {}): String =
        JSONObject().put("botChannel", JSONObject().put("kind", kind).put(field, value).apply(more)).toString()

    private fun connectionsAnswer(vararg rows: JSONObject): String = answer("connections", "connections", JSONArray(rows.toList()))

    private fun connectionJson() = JSONObject().put("connectionId", "slack-1").put("platform", "slack").put("mode", "byob")
        .put("enabled", true).put("status", "connected").put("displayName", "Acme")

    private fun connectionAnswer(): String = answer("connection", "connection", connectionJson()) {
        put("linkedUsers", JSONArray().put(JSONObject().put("externalUserId", "U1").put("goatAccountId", "acct").put("linkedAt", "now")))
    }

    private fun channelOp(rpc: FakeNativeClientBridge.SentRpc): String? =
        if (rpc.method != "bot_channel" && rpc.method != "slack_channel") null
        else JSONObject(rpc.paramsJson).optJSONObject("request")?.optString("op")

    private fun channelRequests(bridge: FakeNativeClientBridge, method: String = "bot_channel"): List<JSONObject> =
        bridge.sentRpcs.filter { it.method == method }.mapNotNull { JSONObject(it.paramsJson).optJSONObject("request") }

    private fun oauthStart(url: String): String =
        answer("oauth_start", "oauthStart", JSONObject().put("authorizeUrl", url).put("state", OAUTH_STATE).put("expiresAtMs", 4_000_000_000_000L))

    private fun emptyAnswer(rpc: FakeNativeClientBridge.SentRpc) = if (rpc.method == "bot_channel") connectionsAnswer() else "{}"

    private fun TestScope.liveService(bridge: FakeNativeClientBridge): LiveSettingsSuiteService =
        attachLiveClient(bridge, UnconfinedTestDispatcher(testScheduler)).settingsSuite as LiveSettingsSuiteService

    private fun TestScope.attachLiveClient(bridge: FakeNativeClientBridge, dispatcher: CoroutineDispatcher): LiveGoatCoreClient {
        val store = InMemorySecretStore()
        store.putString(
            LiveGoatCoreClientPairing.KEY_PAIRED_HOSTS,
            JSONArray().put(
                JSONObject().put("environmentId", ENV).put("label", "Mac Studio").put("nodeId", "node-$ENV")
                    .put("remoteNoisePubB64", ApprovalCodec.encode(ByteArray(32) { 0x11 }))
                    .put("deviceId", "phone-1").put("relays", JSONArray().put("wss://relay.example"))
                    .put("direct", JSONArray()),
            ).toString(),
        )
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = dispatcher, applicationContext = RuntimeEnvironment.getApplication(),
        )
        runCurrent()
        SettingsSuiteViewModelHolder().forClient(client, RuntimeEnvironment.getApplication())
        bridge.emitChange(
            NativeClientChange(
                revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = ENV,
                socketId = bridge.openedManagedSockets.last().second.socketId, attachmentEpoch = 1L, connected = true,
            ),
        )
        runCurrent()
        return client
    }

    private class InMemorySecretStore : SecureSecretStore {
        private val data = LinkedHashMap<String, String>()
        override fun contains(key: String) = key in data
        override fun getString(key: String) = data[key]
        override fun putString(key: String, value: String): Boolean = true.also { data[key] = value }
        override fun remove(key: String) = data.remove(key) != null
    }

    private companion object {
        const val ENV = "env-hub-1"
        const val OAUTH_STATE = "state-0123456789abcdef"
    }
}
