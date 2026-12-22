package si.goat.mobile

import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.CoroutineDispatcher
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
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.AttachedLiveSettings
import si.goat.mobile.features.settings.DEFAULT_MACHINE_KEY
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.RustPreferencesStoreAdapter
import si.goat.mobile.features.settings.RustWave2SettingsAdapter
import si.goat.mobile.features.settings.SettingsChannelPlatform
import si.goat.mobile.features.settings.SettingsLiveSubscriptionStore
import si.goat.mobile.features.settings.SettingsLocalPrefsStore
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsSuiteLoadState
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settings.bot.BotChannelFailure
import si.goat.mobile.features.settings.bot.BotChannelOperationsClient
import si.goat.mobile.features.settings.bot.BotChannelOutcome
import si.goat.mobile.features.settings.bot.BotChannelsController
import si.goat.mobile.features.settings.bot.BotProfileDraft
import si.goat.mobile.features.settings.bot.ChannelBotBinding
import si.goat.mobile.features.settings.bot.ChannelConnectStarted
import si.goat.mobile.features.settings.bot.ProactiveBotController
import si.goat.mobile.features.settings.bot.ProactiveBotSettingsSection
import si.goat.mobile.features.settings.bot.SettingsChannelsScreen
import si.goat.mobile.features.settings.bot.SlackToolOptIns
import si.goat.mobile.features.settings.bot.botProfilePatch
import si.goat.mobile.features.settings.bot.channelLinkCommand
import si.goat.mobile.features.settings.bot.defaultProactiveSettings
import si.goat.mobile.features.settings.machines.DefaultMachineOption
import si.goat.mobile.features.settings.machines.DefaultMachineSection
import si.goat.mobile.features.settings.machines.defaultMachineOptions
import si.goat.mobile.features.settings.pages.ComputerThemeChoice
import si.goat.mobile.features.settings.pages.ComputerThemedApp
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.computerThemeTokens
import si.goat.mobile.features.settings.pages.safeThemeColor
import si.goat.mobile.features.settings.proactiveActionImpl
import si.goat.mobile.features.settings.saveDefaultMachineImpl
import si.goat.mobile.features.settings.saveMainBotImpl
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRecord
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.scheduledtasks.isGoatBotRoutine

/** Beta .21 lane A3: real channel operations, bot profile, default machine, computer theme, proactive bot. */
@OptIn(ExperimentalCoroutinesApi::class, ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h6000dp-mdpi")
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
        openUi?.close()
        SettingsLiveSubscriptionStore.resetForTesting()
        RustPreferencesStoreAdapter.resetForTests()
        RustWave2SettingsAdapter.resetForTests()
    }

    // ---- P0-02: channel operations reach the computer ----

    @Test
    fun connectSendsStartOauthToTheComputer() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { rpc ->
            if (channelOp(rpc) == "start_oauth") true to oauthStart("https://slack.com/oauth/v2/authorize?state=s")
            else true to emptyAnswer(rpc)
        }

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
        bridge.rpcResponder = { rpc ->
            if (channelOp(rpc) == "start_oauth") {
                false to JSONObject().put("code", "invalid_request").put("message", "owner_missing").toString()
            } else true to emptyAnswer(rpc)
        }

        val result = service.apply(
            SettingsMutation.Act(SettingsControlIds.CHANNEL_CONNECT_PREFIX + SettingsChannelPlatform.DISCORD.name),
        )

        assertTrue("A refused connect must fail, got $result", result is M4CResult.Failure)
    }

    @Test
    fun signInReturnCompletesOnTheComputerThatStartedIt() = runTest {
        val opened = mutableListOf<String>()
        val sent = mutableListOf<Pair<String, JSONObject>>()
        val client = channelClient(sent, opened) { op ->
            if (op == "start_oauth") oauthStart("https://slack.com/oauth/v2/authorize?state=s") else connectionAnswer()
        }

        val started = client.connect(ENV, SettingsChannelPlatform.SLACK)
        assertEquals(BotChannelOutcome.Ok(ChannelConnectStarted.BrowserOpened), started)
        assertEquals(listOf("https://slack.com/oauth/v2/authorize?state=s"), opened)
        assertEquals(BotChannelOperationsClient.CALLBACK_URI, sent.single().second.getString("callbackOrigin"))

        val forged = client.completeOAuth(BotChannelOperationsClient.CALLBACK_URI + "?handoff=h1&state=someone-elses-state")
        assertEquals(BotChannelFailure.STATE_MISMATCH, (forged as BotChannelOutcome.Failed).reason)
        assertEquals("A forged return must not reach the computer", 1, sent.size)

        val done = client.completeOAuth(BotChannelOperationsClient.CALLBACK_URI + "?handoff=h1&state=$OAUTH_STATE")
        assertEquals("Acme", (done as BotChannelOutcome.Ok).value.title)
        val (environment, request) = sent.last()
        assertEquals(ENV, environment)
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
        val rejected = unsafe.connect(ENV, SettingsChannelPlatform.TELEGRAM) as BotChannelOutcome.Failed
        assertEquals(BotChannelFailure.UNSAFE_URL, rejected.reason)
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
        fun save() = controller.saveByob(
            SettingsChannelPlatform.SLACK, "Mac Studio", token, "xapp-1-secret", "", null, { it.name },
        ) { cleared = true }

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
    fun byobChecksSlackTokensBeforeSending() = runTest {
        val sent = mutableListOf<Pair<String, JSONObject>>()
        val client = channelClient(sent) { connectionAnswer() }
        val app = client.configureByob(ENV, SettingsChannelPlatform.SLACK, "xoxb-1", "wrong") as BotChannelOutcome.Failed
        val bot = client.configureByob(ENV, SettingsChannelPlatform.SLACK, "wrong", "xapp-1") as BotChannelOutcome.Failed
        val empty = client.configureByob(ENV, SettingsChannelPlatform.DISCORD, " ") as BotChannelOutcome.Failed
        assertEquals(
            listOf(BotChannelFailure.SLACK_APP_TOKEN, BotChannelFailure.SLACK_BOT_TOKEN, BotChannelFailure.BOT_TOKEN),
            listOf(app.reason, bot.reason, empty.reason),
        )
        assertTrue(sent.isEmpty())
    }

    @Test
    fun connectionActionsSendTheirOwnOperation() = runTest {
        val sent = mutableListOf<Pair<String, JSONObject>>()
        val client = channelClient(sent) { op ->
            when (op) {
                "list_connections" -> answer(JSONObject().put("kind", "connections").put("connections", JSONArray().put(connectionJson())))
                "test_ping" -> answer(
                    JSONObject().put("kind", "ping").put("ping", JSONObject().put("ok", false).put("message", "token_revoked")),
                )
                "issue_link_code" -> answer(
                    JSONObject().put("kind", "link_code").put("linkCode", JSONObject().put("code", "ABC123").put("expiresAt", "soon")),
                )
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
        assertTrue(client.reconnect(ENV, connection) is BotChannelOutcome.Ok)
        assertTrue(client.unlinkUser(ENV, connection, "U1") is BotChannelOutcome.Ok)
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
            } else CoreValueResult.Success(
                answer(JSONObject().put("kind", "connections").put("connections", JSONArray().put(connectionJson()))),
            )
        }
        val connection = (client.connections(ENV) as BotChannelOutcome.Ok).value.single()
        assertTrue(client.setToolOptIns(ENV, connection, SlackToolOptIns(members = true)) is BotChannelOutcome.Ok)
        assertEquals(listOf("set_tool_opt_ins"), methods)

        saved = JSONObject().put("members", false)
        val ignored = client.setToolOptIns(ENV, connection, SlackToolOptIns(members = true)) as BotChannelOutcome.Failed
        assertEquals(BotChannelFailure.UNEXPECTED_ANSWER, ignored.reason)
    }

    @Test
    fun anEmptyAnswerIsNeverSuccess() = runTest {
        val client = channelClient(mutableListOf()) { "{}" }
        val result = client.configureByob(ENV, SettingsChannelPlatform.TELEGRAM, "123456:token")
        assertEquals(BotChannelOutcome.Failed(BotChannelFailure.UNEXPECTED_ANSWER), result)
    }

    @Test
    fun toolOptInsSendTheWorkspaceWithTheLastSeenValuesOrNeither() = runTest {
        val sent = mutableListOf<JSONObject>()
        suspend fun save(connection: JSONObject) {
            val client = BotChannelOperationsClient({ true }, { 0L }) { _, method, params ->
                if (method == "slack_channel") sent += params.getJSONObject("request")
                CoreValueResult.Success(answer(JSONObject().put("kind", "connections").put("connections", JSONArray().put(connection))))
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

    // ---- P1-62: main bot profile ----

    @Test
    fun profilePatchHasOnlyWhatChanged() {
        val saved = BotProfileDraft("GOAT Bot", runtimeMode = null, finalConfirm = null)
        assertEquals(0, botProfilePatch(saved, saved).length())
        val patch = botProfilePatch(saved, saved.copy(avatar = "hex", color = "#3E9DA0", runtimeMode = "auto", finalConfirm = false))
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

    // ---- P1-64: default machine ----

    @Test
    fun defaultMachineIsSavedOnlyWhenTheSettingsShowIt() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        val socket = bridge.openedManagedSockets.last().second.socketId
        fun settingsFrame(value: String) = bridge.emitInboundFrame(
            ENV, socket, JSONObject().put("type", "settings").put("settings", JSONObject().put(DEFAULT_MACHINE_KEY, value)).toString(),
        )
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
            fleet = listOf(DefaultMachineOption("n1", "Studio")),
            paired = listOf(DefaultMachineOption("env-1", "Studio"), DefaultMachineOption("env-2", "Laptop", online = false)),
            saved = "gone",
        )
        assertEquals(listOf("last", "hub", "n1", "env-2", "gone"), options.map { it.value })
    }

    // ---- P1-67: computer theme ----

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
        assertNull(safeThemeColor("var(--x)"))
        assertNull(safeThemeColor("rgb(1, 2)"))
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
            if (reads == 1) SettingsLiveSubscriptionStore.acceptFrame(
                ENV, JSONObject().put("type", "appearance_updated").put("appearance", JSONObject().put("themeId", "new")),
            )
            JSONObject().put("themeId", if (reads == 1) "old" else "new")
        }
        assertEquals(2, reads)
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

    @Test
    fun proactiveSettingsKeepUnknownFieldsAndShowOnlySavedValues() = runTest {
        val saves = mutableListOf<JSONObject>()
        var accept = false
        val controller = ProactiveBotController(
            ENV, this,
            read = { defaultProactiveSettings().put("futureField", 7) },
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
        val saved = saves.last()
        assertEquals(7, saved.getInt("futureField"))
        assertTrue(saved.getJSONObject("sources").getBoolean("slackEnabled"))
        assertTrue(saved.getJSONObject("sources").getBoolean("githubEnabled"))
    }

    @Test
    fun proactiveActionsReachTheComputer() = runTest {
        val bridge = FakeNativeClientBridge()
        val service = liveService(bridge)
        bridge.rpcResponder = { rpc ->
            if (rpc.method == "proactive_action") true to JSONObject().put("proactive", JSONObject().put("message", "done")).toString()
            else true to emptyAnswer(rpc)
        }
        val result = service.proactiveActionImpl(ENV, JSONObject().put("action", "run_now").put("forceIncludeRecent", true))
        assertEquals("done", (result as M4CResult.Success).value.getString("message"))
        val sent = JSONObject(bridge.sentRpcs.last { it.method == "proactive_action" }.paramsJson)
        assertEquals("run_now", sent.getJSONObject("action").getString("action"))
    }

    // ---- P2-79: GOAT Bot routines ----

    @Test
    fun aRoutineBoundToABotChatIsABotRoutine() {
        val task = ScheduledTaskRecord(
            id = "t1", environmentId = ENV, title = "Daily", prompt = "Hi", enabled = true,
            schedule = ScheduledTaskSchedule.Interval(60), projectId = "p1", threadId = "thr_bot",
        )
        assertTrue(isGoatBotRoutine(task, setOf("thr_bot")))
        assertFalse(isGoatBotRoutine(task, setOf("thr_other")))
        assertFalse(isGoatBotRoutine(task.copy(threadId = null), setOf("thr_bot")))
        assertFalse(isGoatBotRoutine(null, setOf("thr_bot")))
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
        bridge.rpcResponder = { rpc ->
            if (channelOp(rpc) == "start_oauth") {
                false to "{}"
            } else true to emptyAnswer(rpc)
        }
        val ui = screen(bridge) { snapshot, viewModel ->
            SettingsChannelsScreen(snapshot, viewModel.uiState.collectAsState().value, viewModel)
        }
        awaitText(ui, "Connect Slack")
        ui.click("Connect Slack")
        // The fake bridge has no field for the computer's message, so the client's own refusal text shows.
        awaitText(ui, "Host rejected 'bot_channel'")
        assertEquals("slack", channelRequests(bridge).last { it.getString("op") == "start_oauth" }.getString("platform"))
        assertFalse(ui.has("connected."))
    }

    @Test
    fun goatBotPageHasProactiveSettingsAndMachinesPageHasTheDefaultMachine() = runTest {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            if (rpc.method == "proactive_action") true to JSONObject().put("proactive", JSONObject()).toString() else true to emptyAnswer(rpc)
        }
        val ui = screen(bridge) { snapshot, viewModel ->
            val service = AttachedLiveSettings.service
            ProactiveBotSettingsSection(service, ENV, "Mac Studio", connected = true, canWrite = true)
            DefaultMachineSection(snapshot)
        }
        val socket = bridge.openedManagedSockets.last().second.socketId
        bridge.emitInboundFrame(
            ENV, socket,
            JSONObject().put("type", "settings").put("settings", JSONObject().put(DEFAULT_MACHINE_KEY, "last")).toString(),
        )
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
        SettingsLiveSubscriptionStore.acceptFrame(
            ENV, JSONObject().put("type", "appearance_updated").put("appearance", customTheme("canvas" to "#102030")),
        )
        ui.await("the computer's colour") { screen == Color(0xFF102030) }
        ComputerThemeChoice.set(false)
        ui.await("the phone's own colour") { screen == phone }
        assertEquals("The screens inside keep their state", 1, compositions)
    }

    // ---- Harness ----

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


    private fun channelClient(
        sent: MutableList<Pair<String, JSONObject>>,
        opened: MutableList<String> = mutableListOf(),
        respond: (String) -> String,
    ) = BotChannelOperationsClient({ opened += it; true }, { 0L }) { env, _, params ->
        val request = params.getJSONObject("request")
        sent += env to request
        CoreValueResult.Success(respond(request.getString("op")))
    }

    private fun answer(result: JSONObject): String = JSONObject().put("botChannel", result).toString()

    private fun connectionJson() = JSONObject().put("connectionId", "slack-1").put("platform", "slack").put("mode", "byob")
        .put("enabled", true).put("status", "connected").put("displayName", "Acme")

    private fun connectionAnswer(): String = answer(
        JSONObject().put("kind", "connection").put("connection", connectionJson()).put(
            "linkedUsers",
            JSONArray().put(JSONObject().put("externalUserId", "U1").put("goatAccountId", "acct").put("linkedAt", "now")),
        ),
    )

    private fun channelOp(rpc: FakeNativeClientBridge.SentRpc): String? =
        if (rpc.method != "bot_channel" && rpc.method != "slack_channel") null
        else JSONObject(rpc.paramsJson).optJSONObject("request")?.optString("op")

    private fun channelRequests(bridge: FakeNativeClientBridge, method: String = "bot_channel"): List<JSONObject> =
        bridge.sentRpcs.filter { it.method == method }.mapNotNull { JSONObject(it.paramsJson).optJSONObject("request") }

    private fun oauthStart(url: String): String = JSONObject().put(
        "botChannel",
        JSONObject().put("kind", "oauth_start").put(
            "oauthStart",
            JSONObject().put("authorizeUrl", url).put("state", OAUTH_STATE).put("expiresAtMs", 4_000_000_000_000L)
                .put("manualHandoffSupported", true),
        ),
    ).toString()

    private fun emptyAnswer(rpc: FakeNativeClientBridge.SentRpc): String = when (rpc.method) {
        "bot_channel" -> JSONObject().put(
            "botChannel", JSONObject().put("kind", "connections").put("connections", JSONArray()),
        ).toString()
        else -> "{}"
    }

    private fun TestScope.liveService(bridge: FakeNativeClientBridge): LiveSettingsSuiteService =
        attachLiveClient(bridge, UnconfinedTestDispatcher(testScheduler)).settingsSuite as LiveSettingsSuiteService

    private fun TestScope.attachLiveClient(
        bridge: FakeNativeClientBridge,
        dispatcher: CoroutineDispatcher,
    ): LiveGoatCoreClient {
        val app = RuntimeEnvironment.getApplication()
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
            penChannel = PenChannel.DEV,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            applicationContext = app,
        )
        runCurrent()
        SettingsSuiteViewModelHolder().forClient(client, app)
        bridge.emitChange(
            NativeClientChange(
                revision = 1L,
                kind = NativeChangeKind.SOCKET_STATE_CHANGED,
                environmentId = ENV,
                socketId = bridge.openedManagedSockets.last().second.socketId,
                attachmentEpoch = 1L,
                connected = true,
            ),
        )
        runCurrent()
        return client
    }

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

    private companion object {
        const val ENV = "env-hub-1"
        const val OAUTH_STATE = "state-0123456789abcdef"
    }
}
