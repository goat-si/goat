package si.goat.mobile.core.auth

import android.content.Context
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.MobileCoreStandInSeam
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.CloudAccountSnapshot
import si.goat.mobile.features.pairing.pairing.AccountSessionStatus
import si.goat.mobile.testsupport.InMemorySecretStore
import java.net.URI
import java.net.URLDecoder

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class AndroidOAuthCallbackFenceAndHydrationTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDown() {
        RustCloudAuthManagerAdapter.resetForTests()
        Dispatchers.resetMain()
    }

    private fun newWs() = MutableStateFlow(
        WorkspaceSnapshot(
            connectionState = CoreConnectionState.Disconnected,
            activeEnvironmentName = null,
            accountInitial = "J",
            hosts = emptyList(),
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
        ),
    )

    private fun extractState(authUrl: String): String =
        URI(authUrl).rawQuery.orEmpty().split('&').firstNotNullOf { pair ->
            val idx = pair.indexOf('=')
            val k = URLDecoder.decode(if (idx >= 0) pair.substring(0, idx) else pair, "UTF-8")
            if (k == "state") URLDecoder.decode(pair.substring(idx + 1), "UTF-8") else null
        }

    @Test
    fun p1A_cancelAndSupersedeDuringRedeemNeverCompleteOldFlowOrClearNewFlow() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
        )
        val penHttp = LivePenHttp(PenChannel.RELEASE, { null }, { pairing.getOrCreatePhoneIdentity() }, { null }, dispatcher)
        var loginRound = 0
        bridge.deviceLoginStartHandler = { _, _, _, _ ->
            loginRound += 1
            """{"deviceCode":"dc-$loginRound","userCode":"UC-$loginRound"}"""
        }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            JSONObject().put("pending", false).put("accountId", "acct-stale").put("assertionJson", """{"sig":"ok"}""").put("members", JSONArray()).toString()
        }

        val redeemGate = CompletableDeferred<CloudHttpResponse>()
        val gatedTransport = object : CloudAuthHttpTransport {
            override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?) = redeemGate.await()
            override suspend fun getJson(url: String, bearerToken: String?) = CloudHttpResponse(200, "{}")
        }
        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = newWs(),
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2://oauth/callback", httpTransport = gatedTransport,
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )

        // 1. Start flow 1, launch callback, then cancel while redeem is in flight.
        assertEquals(CoreActionResult.Accepted, controller.beginAccountSignIn("google"))
        val state1 = extractState(controller.pendingAuthUrl!!)
        var res1: CoreValueResult<CloudAccountSnapshot>? = null
        val job1 = launch { res1 = controller.completeOAuthCallback("goat2://oauth/callback?state=$state1&handoff=h-1") }
        runCurrent()
        assertEquals(CoreActionResult.Accepted, controller.cancelAccountSignIn())
        redeemGate.complete(CloudHttpResponse(200, """{"ok":true}"""))
        runCurrent()
        job1.join()
        assertTrue("Cancelled flow must fail instead of signing in", res1 is CoreValueResult.Failure)
        assertEquals(AccountSessionStatus.SIGNED_OUT, controller.accountSession.value.status)

        // 2. Start flow 2, launch callback, supersede with flow 3 while flow 2 redeem fails -> must NOT clear flow 3!
        val redeemGate2 = CompletableDeferred<CloudHttpResponse>()
        val controller2 = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = newWs(),
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2://oauth/callback",
            httpTransport = object : CloudAuthHttpTransport {
                override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?) = redeemGate2.await()
                override suspend fun getJson(url: String, bearerToken: String?) = CloudHttpResponse(200, "{}")
            },
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )
        assertEquals(CoreActionResult.Accepted, controller2.beginAccountSignIn("google"))
        val state2 = extractState(controller2.pendingAuthUrl!!)
        var res2: CoreValueResult<CloudAccountSnapshot>? = null
        val job2 = launch { res2 = controller2.completeOAuthCallback("goat2://oauth/callback?state=$state2&handoff=h-2") }
        runCurrent()

        assertEquals(CoreActionResult.Accepted, controller2.beginAccountSignIn("google"))
        val url3 = controller2.pendingAuthUrl!!
        redeemGate2.complete(CloudHttpResponse(500, """{"error":"stale error"}"""))
        runCurrent()
        job2.join()
        assertTrue(res2 is CoreValueResult.Failure)
        assertEquals("Superseded flow failure must NOT clear flow 3", url3, controller2.pendingAuthUrl)
        assertEquals(AccountSessionStatus.SIGNING_IN, controller2.accountSession.value.status)
        assertNull("Superseded flow failure must NOT surface error on flow 3", controller2.accountSession.value.error)
    }

    @Test
    fun p1A_nonInvalidCallbackVerifierErrorIsCaughtCleanlyWithoutCrashing() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
        )
        val realAdapter = MobileCoreStandInSeam.openCloudAuth(
            AndroidSecretStoreBridge(store), AndroidDpopSigner(store), FfiCloudAuthConfig(),
        )
        RustCloudAuthManagerAdapter.setFactoryOverrideForTests { _, _, _ ->
            object : RustCloudAuthManagerBinding by realAdapter {
                override fun verifyOAuthCallback(callbackUrl: String, expectedRedirectUri: String, expectedState: String): FfiOAuthCallbackResult {
                    throw FfiCloudAuthException.SecretStoreFailed("keystore unavailable")
                }
            }
        }
        bridge.deviceLoginStartHandler = { _, _, _, _ -> """{"deviceCode":"dc-err","userCode":"UC-ERR"}""" }
        val penHttp = LivePenHttp(PenChannel.RELEASE, { null }, { pairing.getOrCreatePhoneIdentity() }, { null }, dispatcher)
        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = newWs(),
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2://oauth/callback",
            httpTransport = object : CloudAuthHttpTransport {
                override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?) = CloudHttpResponse(200, "{}")
                override suspend fun getJson(url: String, bearerToken: String?) = CloudHttpResponse(200, "{}")
            },
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )
        assertEquals(CoreActionResult.Accepted, controller.beginAccountSignIn("google"))
        val state = extractState(controller.pendingAuthUrl!!)
        val res = controller.completeOAuthCallback("goat2://oauth/callback?state=$state&handoff=h-err")
        assertTrue("Non-InvalidCallback FFI error must return CoreValueResult.Failure instead of throwing", res is CoreValueResult.Failure)
        assertEquals(AccountSessionStatus.SIGNED_OUT, controller.accountSession.value.status)
    }

    @Test
    fun p1B_legacyPersistedMetaWithStaleOnlineFalseHealsToOnlineOnHydration() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
        )
        val penHttp = LivePenHttp(PenChannel.RELEASE, { null }, { pairing.getOrCreatePhoneIdentity() }, { null }, dispatcher)
        val mgr = RustCloudAuthManagerAdapter.open(
            AndroidSecretStoreBridge(store), AndroidDpopSigner(store), FfiCloudAuthConfig(),
        )
        mgr.signIn(FfiCloudTokensInput("acct-legacy", "pen-session-acct-legacy", null, 1_800_000_000_000L, null), 1_700_000_000_000L)

        // Pre-fix persisted CLOUD_META_SECRET_KEY (no schemaVersion, "online": false saved by old bug).
        store.putString(
            MobileOAuthContract.CLOUD_META_SECRET_KEY,
            JSONObject()
                .put("accountId", "acct-legacy")
                .put("email", "jun@trygoat.ai")
                .put(
                    "machines",
                    JSONArray()
                        .put(JSONObject().put("nodeId", "node-studio").put("name", "Mac Studio").put("online", false).put("revoked", false))
                        .put(JSONObject().put("nodeId", "node-revoked").put("name", "Revoked").put("online", false).put("revoked", true)),
                )
                .toString(),
        )

        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = newWs(),
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2://oauth/callback",
            httpTransport = object : CloudAuthHttpTransport {
                override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?) = CloudHttpResponse(200, "{}")
                override suspend fun getJson(url: String, bearerToken: String?) = CloudHttpResponse(200, "{}")
            },
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )

        val refreshed = (controller.refreshCloudAccount() as CoreValueResult.Success).value
        val studio = refreshed.account!!.machines.first { it.nodeId == "node-studio" }
        val revoked = refreshed.account!!.machines.first { it.nodeId == "node-revoked" }
        assertTrue("Legacy cached online=false for non-revoked member must heal to online=true", studio.online)
        assertFalse("Revoked member must remain online=false", revoked.online)
        val upgraded = JSONObject(store.getString(MobileOAuthContract.CLOUD_META_SECRET_KEY)!!)
        assertEquals(CloudAuthMemberCodec.CLOUD_META_SCHEMA_VERSION, upgraded.getInt("schemaVersion"))
        assertNotNull(upgraded.getJSONArray("machines"))
    }
}
