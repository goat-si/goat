package si.goat.mobile

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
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
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.RustPreferencesStoreAdapter
import si.goat.mobile.features.settings.RustWave2SettingsAdapter
import si.goat.mobile.features.settings.SettingsChannelPlatform
import si.goat.mobile.features.settings.SettingsLiveSubscriptionStore
import si.goat.mobile.features.settings.SettingsScope
import si.goat.mobile.features.settings.SettingsSuiteViewModelHolder
import si.goat.mobile.features.settings.bot.BotChannelFailure
import si.goat.mobile.features.settings.bot.BotChannelOperationsClient
import si.goat.mobile.features.settings.bot.BotChannelOutcome
import si.goat.mobile.features.settings.bot.BotChannelsController
import si.goat.mobile.features.settings.bot.ChannelBotBinding
import si.goat.mobile.features.settings.bot.ChannelConnectStarted
import si.goat.mobile.features.settings.bot.SlackToolOptIns
import si.goat.mobile.features.settings.bot.channelLinkCommand
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation

/** Beta .21 lane A3: real channel operations, bot profile, default machine, computer theme, proactive bot. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta21ChannelsP0AndSettingsTest {

    @Before
    fun setUp() {
        SettingsLiveSubscriptionStore.resetForTesting()
        LiveSettingsSuiteRuntimeBindings.updateScope(SettingsScope())
    }

    @After
    fun tearDown() {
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

    // ---- Harness ----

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
