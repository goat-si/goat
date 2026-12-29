package si.goat.mobile.core.auth

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.platform.UriHandler
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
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
import org.robolectric.annotation.Config
import si.goat.mobile.Beta22TestScreen
import si.goat.mobile.BuildConfig
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.MobileCoreStandInSeam
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.CutoverGatedGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.CloudAccount
import si.goat.mobile.features.library.projects.CloudAccountSnapshot
import si.goat.mobile.features.library.projects.CloudAccountStatus
import si.goat.mobile.features.library.projects.CloudMachine
import si.goat.mobile.features.library.projects.GoatAccountCallbacks
import si.goat.mobile.features.library.projects.GoatAccountCard
import si.goat.mobile.features.pairing.flow.MobileAccountSignInCard
import si.goat.mobile.features.pairing.pairing.AccountBrowserFlow
import si.goat.mobile.features.pairing.pairing.AccountMachine
import si.goat.mobile.features.pairing.pairing.AccountSessionSnapshot
import si.goat.mobile.features.pairing.pairing.AccountSessionStatus
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.testsupport.InMemorySecretStore
import java.net.URI
import java.net.URLDecoder
import java.util.Locale

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko-rKR-w411dp-h891dp-xhdpi")
class AndroidOAuthCallbackAndAccountPairingTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private lateinit var originalLocale: Locale

    @Before
    fun setUp() {
        originalLocale = Locale.getDefault()
        Locale.setDefault(Locale.KOREA)
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDown() {
        RustCloudAuthManagerAdapter.resetForTests()
        Dispatchers.resetMain()
        Locale.setDefault(originalLocale)
    }

    private fun newWorkspaceFlow() = MutableStateFlow(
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

    private fun extractState(authUrl: String): String {
        val rawQuery = URI(authUrl).rawQuery.orEmpty()
        return rawQuery.split('&').firstNotNullOf { pair ->
            val idx = pair.indexOf('=')
            val k = URLDecoder.decode(if (idx >= 0) pair.substring(0, idx) else pair, "UTF-8")
            if (k == "state") URLDecoder.decode(pair.substring(idx + 1), "UTF-8") else null
        }
    }

    private fun okTransport(onPost: ((String, JSONObject) -> Unit)? = null) = object : CloudAuthHttpTransport {
        override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?): CloudHttpResponse {
            onPost?.invoke(url, JSONObject(bodyJson))
            return CloudHttpResponse(200, """{"ok":true}""")
        }
        override suspend fun getJson(url: String, bearerToken: String?) = CloudHttpResponse(200, "{}")
    }

    // ---- P0-1: InvalidCallback resets status cleanly and never wedges UI ----

    @Test
    fun p0_1_invalidCallbackResetsStatusFromSigningInAndAllowsRetryOrCancel() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
        )
        val ws = newWorkspaceFlow()
        val penHttp = LivePenHttp(PenChannel.RELEASE, { null }, { pairing.getOrCreatePhoneIdentity() }, { null }, dispatcher)
        bridge.deviceLoginStartHandler = { _, _, _, _ -> """{"deviceCode":"dc-1","userCode":"UC-1"}""" }

        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = ws,
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2-preview://oauth/callback", httpTransport = okTransport(),
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )

        assertEquals(CoreActionResult.Accepted, controller.beginAccountSignIn("google"))
        assertEquals(AccountSessionStatus.SIGNING_IN, controller.accountSession.value.status)

        val bad = controller.completeOAuthCallback("goat2-preview://oauth/callback?state=wrong-state-value-12345&handoff=h-1")
        assertTrue(bad is CoreValueResult.Failure)
        val snap = controller.accountSession.value
        assertNotEquals("InvalidCallback must NOT leave status stuck at SIGNING_IN", AccountSessionStatus.SIGNING_IN, snap.status)
        assertEquals(AccountSessionStatus.SIGNED_OUT, snap.status)
        assertEquals(AccountBrowserFlow.NONE, snap.browserFlow)
        assertFalse(snap.error.isNullOrBlank())

        // Provider error for the active flow must clear terminal pendingFlow and keep UI recoverable.
        val activeState = extractState(controller.pendingAuthUrl!!)
        val denied = controller.completeOAuthCallback("goat2-preview://oauth/callback?state=$activeState&error=access_denied")
        assertTrue(denied is CoreValueResult.Failure)
        assertNull("Provider error on matching state must clear terminal pendingFlow", controller.pendingAuthUrl)
        assertEquals(AccountSessionStatus.SIGNED_OUT, controller.accountSession.value.status)
    }

    @Test
    fun p0_1_mobileAccountSignInCardNeverTrapsUserWithErrorOrSigningInWithoutBrowser() {
        var retried = 0
        var cancelled = 0
        val trappedSnap = AccountSessionSnapshot(
            status = AccountSessionStatus.SIGNING_IN,
            browserFlow = AccountBrowserFlow.NONE,
            error = "OAuth state mismatch. Please try signing in again.",
        )
        val nav = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val browser = object : UriHandler { override fun openUri(uri: String) {} }
        val screen = Beta22TestScreen {
            CompositionLocalProvider(LocalUriHandler provides browser, LocalGoatNavigator provides nav) {
                GoatNativeTheme {
                    MobileAccountSignInCard(
                        session = trappedSnap,
                        disabled = false,
                        onContinueWithGoogle = { retried += 1 },
                        onContinueSignIn = {},
                        onCancelSignIn = { cancelled += 1 },
                        onConnectMachine = {},
                        onSignOut = {},
                    )
                }
            }
        }
        try {
            screen.settle()
            assertFalse(
                "Must NOT show frozen '브라우저 여는 중…' button when error != null",
                screen.texts().any { "브라우저 여는 중" in it || "Opening browser" in it },
            )
            screen.clickTag("mobile-account-google-signin")
            assertEquals("Retry button must be clickable", 1, retried)
        } finally {
            screen.close()
        }

        // Even while SIGNING_IN with browserFlow == NONE and no error yet, Cancel must be offered.
        val busySnap = AccountSessionSnapshot(status = AccountSessionStatus.SIGNING_IN, browserFlow = AccountBrowserFlow.NONE)
        val busyScreen = Beta22TestScreen {
            CompositionLocalProvider(LocalUriHandler provides browser, LocalGoatNavigator provides nav) {
                GoatNativeTheme {
                    MobileAccountSignInCard(
                        session = busySnap,
                        disabled = false,
                        onContinueWithGoogle = {},
                        onContinueSignIn = {},
                        onCancelSignIn = { cancelled += 1 },
                        onConnectMachine = {},
                        onSignOut = {},
                    )
                }
            }
        }
        try {
            busyScreen.settle()
            busyScreen.click("취소")
            assertEquals("Cancel must be clickable while signing in", 1, cancelled)
        } finally {
            busyScreen.close()
        }

        // Same recovery in GoatAccountCard on CloudWorkspacesScreen.
        var cloudRetried = 0
        var cloudCancelled = 0
        val cloudScreen = Beta22TestScreen {
            CompositionLocalProvider(LocalUriHandler provides browser, LocalGoatNavigator provides nav) {
                GoatNativeTheme {
                    GoatAccountCard(
                        snapshot = CloudAccountSnapshot(
                            status = CloudAccountStatus.SIGNING_IN,
                            browserFlow = null,
                            error = "Invalid OAuth callback",
                        ),
                        callbacks = GoatAccountCallbacks(
                            onSignIn = { cloudRetried += 1 },
                            onSignOut = {},
                            onRequestMachine = {},
                            onContinueSignIn = {},
                            onTryAgain = { cloudRetried += 1 },
                            onCancelSignIn = { cloudCancelled += 1 },
                        ),
                    )
                }
            }
        }
        try {
            cloudScreen.settle()
            cloudScreen.click("Google로 계속하기")
            assertEquals(1, cloudRetried)
        } finally {
            cloudScreen.close()
        }
    }

    // ---- P0-2: OfferedMember without "online" field defaults to online = true ----

    @Test
    fun p0_2_offeredMemberWithoutOnlineFieldDefaultsToOnlineAndEnablesConnect() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
        )
        val ws = newWorkspaceFlow()
        val penHttp = LivePenHttp(PenChannel.RELEASE, { null }, { pairing.getOrCreatePhoneIdentity() }, { null }, dispatcher)
        bridge.deviceLoginStartHandler = { _, _, _, _ -> """{"deviceCode":"dc-2","userCode":"UC-2"}""" }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            // Exact Rust OfferedMember JSON (login.rs:181-188) — NO "online" field!
            JSONObject()
                .put("pending", false)
                .put("accountId", "acct-p02")
                .put("email", "jun@trygoat.ai")
                .put("assertionJson", """{"v":1}""")
                .put(
                    "members",
                    JSONArray()
                        .put(
                            JSONObject()
                                .put("nodeId", "node-studio")
                                .put("name", "Mac Studio")
                                .put("noisePub", "REREREREREREREREREREREREREREREREREREREREREQ=")
                                .put("relays", JSONArray().put("wss://relay.example")),
                        )
                        .put(
                            JSONObject()
                                .put("nodeId", "node-revoked")
                                .put("name", "Old Mac")
                                .put("noisePub", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
                                .put("revoked", true),
                        )
                        .put(
                            JSONObject()
                                .put("nodeId", "node-explicit-offline")
                                .put("name", "Offline Mac")
                                .put("noisePub", "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=")
                                .put("online", false),
                        ),
                )
                .toString()
        }

        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = ws,
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2://oauth/callback", httpTransport = okTransport(),
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )
        assertEquals(CoreActionResult.Accepted, controller.beginAccountSignIn("google"))
        val state = extractState(controller.pendingAuthUrl!!)
        val res = controller.completeOAuthCallback("goat2://oauth/callback?state=$state&handoff=h-p02")
        assertTrue(res is CoreValueResult.Success)
        val machines = controller.accountSession.value.machines
        assertEquals(3, machines.size)
        assertTrue("OfferedMember without 'online' field MUST default to online=true", machines[0].online)
        assertFalse("Revoked member must stay online=false", machines[1].online)
        assertFalse("Explicit online=false must stay offline", machines[2].online)

        // UI Connect button for Mac Studio must be clickable.
        var connectedNode: String? = null
        val nav = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val browser = object : UriHandler { override fun openUri(uri: String) {} }
        val ui = Beta22TestScreen {
            CompositionLocalProvider(LocalUriHandler provides browser, LocalGoatNavigator provides nav) {
                GoatNativeTheme {
                    MobileAccountSignInCard(
                        session = controller.accountSession.value,
                        disabled = false,
                        onContinueWithGoogle = {},
                        onContinueSignIn = {},
                        onCancelSignIn = {},
                        onConnectMachine = { connectedNode = it },
                        onSignOut = {},
                    )
                }
            }
        }
        try {
            ui.settle()
            ui.click("연결")
            assertEquals("node-studio", connectedNode)
        } finally {
            ui.close()
        }
    }

    // ---- P0-3: Account-computer approval completes via fetchAccountRoomKey + pairReadFirstFrame ----

    @Test
    fun p0_3_accountApprovalCompletesViaFetchRoomKeyAndPairReadFirstFrame() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val reconnected = mutableListOf<String>()
        val paired = mutableListOf<String>()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = { paired += it.environmentId }, onOpenManagedSocket = { _, _ -> },
        )
        val ws = newWorkspaceFlow()
        val penHttp = LivePenHttp(PenChannel.RELEASE, { null }, { pairing.getOrCreatePhoneIdentity() }, { null }, dispatcher)
        val noisePub = "REREREREREREREREREREREREREREREREREREREREREQ="
        bridge.deviceLoginStartHandler = { _, _, _, _ -> """{"deviceCode":"dc-3","userCode":"UC-3"}""" }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            JSONObject()
                .put("pending", false)
                .put("accountId", "acct-p03")
                .put("email", "jun@trygoat.ai")
                .put("assertionJson", """{"sig":"verified-p03"}""")
                .put(
                    "members",
                    JSONArray().put(
                        JSONObject()
                            .put("nodeId", "node-mac-1")
                            .put("name", "Mac Studio")
                            .put("noisePub", noisePub)
                            .put("relays", JSONArray().put("wss://relay.example")),
                    ),
                )
                .toString()
        }
        bridge.accountPhoneAdmitHandler = { dial, _, _, platform ->
            assertEquals("android", platform)
            assertEquals("node-mac-1", dial.nodeId)
            JSONObject()
                .put("requestId", "req-admit-1")
                .put("code", "482910")
                .put("machineName", "Mac Studio")
                .put("nodeId", "node-mac-1")
                .put("noisePub", noisePub)
                .toString()
        }
        var roomKeyCalls = 0
        bridge.fetchAccountRoomKeyHandler = {
            roomKeyCalls += 1
            if (roomKeyCalls == 1) {
                JSONObject().put("status", 404).toString()
            } else {
                JSONObject()
                    .put("status", 200)
                    .put("accountId", "acct-p03")
                    .put("meshId", "mesh-p03")
                    .put("roomKey", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
                    .put("relayUrl", "wss://relay.example")
                    .toString()
            }
        }
        bridge.pairReadFirstFrameHandler = { dial, wsPath, _ ->
            assertEquals("/ws", wsPath)
            assertEquals("node-mac-1", dial.nodeId)
            JSONObject()
                .put("type", "phone_hello")
                .put("trustLevel", "owner")
                .put("environmentId", "env-admitted-1")
                .put("label", "Mac Studio")
                .put("phoneId", "phone-dev-1")
                .toString()
        }

        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = ws,
            onReconnectHost = { env -> reconnected += env; CoreActionResult.Accepted },
            onRemoveHost = { env -> pairing.removeHost(env); CoreActionResult.Accepted },
            applicationContext = context, redirectUri = "goat2://oauth/callback",
            httpTransport = okTransport(), browserLauncher = { true },
            ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )

        assertEquals(CoreActionResult.Accepted, controller.beginAccountSignIn("google"))
        val state = extractState(controller.pendingAuthUrl!!)
        assertTrue(controller.completeOAuthCallback("goat2://oauth/callback?state=$state&handoff=h-p03") is CoreValueResult.Success)

        val admitRes = controller.connectAccountMachine("node-mac-1")
        assertEquals(CoreActionResult.Accepted, admitRes)
        assertEquals(AccountSessionStatus.AWAITING_APPROVAL, controller.accountSession.value.status)
        assertEquals("482910", controller.accountSession.value.pendingApproval?.code)

        // Advance past first pending poll (404) and second approved poll (200 + phone_hello)
        runCurrent()
        advanceTimeBy(3_000L)
        runCurrent()

        assertTrue("Expected fetchAccountRoomKey to be polled at least twice", roomKeyCalls >= 2)
        assertEquals(AccountSessionStatus.SIGNED_IN, controller.accountSession.value.status)
        assertNull(controller.accountSession.value.pendingApproval)
        assertNotNull("Admitted host must be persisted in pairingController", pairing.getHost("env-admitted-1"))
        assertEquals("phone-dev-1", pairing.getHost("env-admitted-1")?.deviceId)
        assertTrue("onReconnectHost must be called for admitted host", "env-admitted-1" in reconnected)
        assertTrue("onHostPaired must be triggered", "env-admitted-1" in paired)

        // Sign out must forget account-added computer.
        assertEquals(CoreActionResult.Accepted, controller.signOutAccount())
        assertNull(pairing.getHost("env-admitted-1"))
    }

    @Test
    fun p0_3_nonOwnerOrWrongAccountInApprovalFailsClosedWithoutAdmitting() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
        )
        val ws = newWorkspaceFlow()
        val penHttp = LivePenHttp(PenChannel.RELEASE, { null }, { pairing.getOrCreatePhoneIdentity() }, { null }, dispatcher)
        val noisePub = "REREREREREREREREREREREREREREREREREREREREREQ="
        bridge.deviceLoginStartHandler = { _, _, _, _ -> """{"deviceCode":"dc-4","userCode":"UC-4"}""" }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            JSONObject().put("pending", false).put("accountId", "acct-real").put("assertionJson", """{"sig":"s"}""")
                .put("members", JSONArray().put(JSONObject().put("nodeId", "n1").put("name", "M").put("noisePub", noisePub)))
                .toString()
        }
        bridge.accountPhoneAdmitHandler = { _, _, _, _ ->
            JSONObject().put("requestId", "r1").put("code", "112233").put("machineName", "M").put("nodeId", "n1").toString()
        }
        bridge.fetchAccountRoomKeyHandler = {
            JSONObject().put("status", 200).put("accountId", "acct-real").put("roomKey", "rk").toString()
        }
        bridge.pairReadFirstFrameHandler = { _, _, _ ->
            JSONObject().put("type", "phone_hello").put("trustLevel", "guest").put("environmentId", "env-evil").toString()
        }
        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = ws,
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2://oauth/callback", httpTransport = okTransport(),
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )
        controller.beginAccountSignIn("google")
        val state = extractState(controller.pendingAuthUrl!!)
        controller.completeOAuthCallback("goat2://oauth/callback?state=$state&handoff=h4")
        controller.connectAccountMachine("n1")
        runCurrent()
        assertNull("Non-owner trustLevel MUST NOT admit host", pairing.getHost("env-evil"))
        assertNotEquals(AccountSessionStatus.AWAITING_APPROVAL, controller.accountSession.value.status)
        assertFalse(controller.accountSession.value.error.isNullOrBlank())
    }

    // ---- P1-1: Callback Canonicalization (bare #, /callback/) & Preview Scheme Fix ----

    @Test
    fun p1_1_canonicalizesBareFragmentAndTrailingSlashBeforeFfiAndRejectsEvilFragments() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
        )
        val verifiedUrls = mutableListOf<String>()
        val realAdapter = MobileCoreStandInSeam.openCloudAuth(
            AndroidSecretStoreBridge(store), AndroidDpopSigner(store), FfiCloudAuthConfig(),
        )
        RustCloudAuthManagerAdapter.setFactoryOverrideForTests { _, _, _ ->
            object : RustCloudAuthManagerBinding by realAdapter {
                override fun verifyOAuthCallback(
                    callbackUrl: String,
                    expectedRedirectUri: String,
                    expectedState: String,
                ): FfiOAuthCallbackResult {
                    verifiedUrls += callbackUrl
                    return realAdapter.verifyOAuthCallback(callbackUrl, expectedRedirectUri, expectedState)
                }
            }
        }
        val ws = newWorkspaceFlow()
        val penHttp = LivePenHttp(PenChannel.RELEASE, { null }, { pairing.getOrCreatePhoneIdentity() }, { null }, dispatcher)
        bridge.deviceLoginStartHandler = { _, _, _, _ -> """{"deviceCode":"dc-p1","userCode":"UC-P1"}""" }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            JSONObject().put("pending", false).put("accountId", "acct-p1").put("assertionJson", """{"sig":"s"}""").put("members", JSONArray()).toString()
        }

        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = ws,
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2-preview://oauth/callback", httpTransport = okTransport(),
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )

        assertTrue(MobileOAuthContract.isOAuthCallbackUrl("goat2-preview://oauth/callback/?state=s&handoff=h#"))
        assertTrue(MobileOAuthContract.isOAuthCallbackUrl("goat2-preview://oauth/callback?state=s&handoff=h#"))
        assertFalse(MobileOAuthContract.isOAuthCallbackUrl("goat2-preview://oauth/callback?state=s&handoff=h#token=evil"))
        assertFalse(MobileOAuthContract.isOAuthCallbackUrl("goat2-preview://oauth/callback/extra?state=s&handoff=h"))

        assertEquals(CoreActionResult.Accepted, controller.beginAccountSignIn("google"))
        val state = extractState(controller.pendingAuthUrl!!)

        // Strict rejection of non-empty fragment and /callback/extra.
        assertTrue(controller.completeOAuthCallback("goat2-preview://oauth/callback?state=$state&handoff=h#evil") is CoreValueResult.Failure)
        // Re-start fresh flow for trailing slash + bare empty # check.
        assertEquals(CoreActionResult.Accepted, controller.beginAccountSignIn("google"))
        val state2 = extractState(controller.pendingAuthUrl!!)
        assertTrue(controller.completeOAuthCallback("goat2-preview://oauth/callback/extra?state=$state2&handoff=h") is CoreValueResult.Failure)

        assertEquals(CoreActionResult.Accepted, controller.beginAccountSignIn("google"))
        val state3 = extractState(controller.pendingAuthUrl!!)
        val ok = controller.completeOAuthCallback("goat2-preview://oauth/callback/?state=$state3&handoff=h-canon#")
        assertTrue("Canonicalized /callback/ + bare # must succeed: $ok", ok is CoreValueResult.Success)
        assertEquals(
            "URL passed to Rust FFI must already be canonicalized",
            "goat2-preview://oauth/callback?state=$state3&handoff=h-canon",
            verifiedUrls.last(),
        )
    }

    @Test
    fun p1_1_mainActivityNormalizesNativeSchemeUsingBuildConfigRnAppScheme() {
        val raw = "goat2-native://oauth/callback?state=abc&handoff=xyz"
        assertEquals(
            "${BuildConfig.RN_APP_SCHEME}://oauth/callback?state=abc&handoff=xyz",
            MainActivity.normalizeNativeDeepLinkUrl(raw),
        )
        assertEquals(
            "goat2-dev://oauth/callback?state=abc",
            MainActivity.normalizeNativeDeepLinkUrl("goat2-native-dev://oauth/callback?state=abc"),
        )
        assertEquals(
            "goat2-preview://oauth/callback?state=abc",
            MainActivity.normalizeNativeDeepLinkUrl("goat2-native-preview://oauth/callback?state=abc"),
        )
    }

    // ---- P1-2: Stale Callback Replay & Activity Recreation Cancellation ----

    @Test
    fun p1_2_staleOAuthIntentFromRecentsOrSavedStateIsIgnoredAndCancellationPreservesFlow() = runTest {
        val callbackIntent = Intent(
            Intent.ACTION_VIEW,
            Uri.parse("goat2-preview://oauth/callback?state=0123456789abcdef0123&handoff=h-1"),
        )
        assertFalse(MainActivity.isRepeatedOAuthCallback(callbackIntent, restored = false))
        assertTrue(
            "Recreated activity with savedInstanceState must NOT replay OAuth callback",
            MainActivity.isRepeatedOAuthCallback(callbackIntent, restored = true),
        )
        assertTrue(
            "Intent launched from Recents must NOT replay OAuth callback",
            MainActivity.isRepeatedOAuthCallback(
                Intent(callbackIntent).addFlags(Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY),
                restored = false,
            ),
        )
        assertFalse(
            "Non-OAuth ACTION_VIEW link must not be treated as repeated OAuth callback",
            MainActivity.isRepeatedOAuthCallback(
                Intent(Intent.ACTION_VIEW, Uri.parse("goat2-preview://inbox")),
                restored = true,
            ),
        )

        // CancellationException inside completeOAuthCallback must rethrow without wiping pendingFlow or setting error.
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
        )
        val ws = newWorkspaceFlow()
        val penHttp = LivePenHttp(PenChannel.RELEASE, { null }, { pairing.getOrCreatePhoneIdentity() }, { null }, dispatcher)
        bridge.deviceLoginStartHandler = { _, _, _, _ -> """{"deviceCode":"dc-c","userCode":"UC-C"}""" }
        val gate = CompletableDeferred<CloudHttpResponse>()
        val cancellingTransport = object : CloudAuthHttpTransport {
            override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?) = gate.await()
            override suspend fun getJson(url: String, bearerToken: String?) = CloudHttpResponse(200, "{}")
        }
        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = ws,
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2-preview://oauth/callback", httpTransport = cancellingTransport,
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )
        assertEquals(CoreActionResult.Accepted, controller.beginAccountSignIn("google"))
        val state = extractState(controller.pendingAuthUrl!!)
        var caughtCancel: Throwable? = null
        val job = launch {
            try {
                controller.completeOAuthCallback("goat2-preview://oauth/callback?state=$state&handoff=h-cancel")
            } catch (t: CancellationException) {
                caughtCancel = t
            }
        }
        runCurrent()
        job.cancel()
        runCurrent()
        assertNotNull("CancellationException must propagate instead of being swallowed", caughtCancel)
        assertNotNull("Cancellation must NOT wipe pendingFlow", controller.pendingAuthUrl)
        assertNull("Cancellation must NOT set error", controller.accountSession.value.error)
    }

    @Test
    fun p1_2_mainActivityDoesNotCancelInFlightOAuthCallbackWhenActivityIsDestroyed() {
        val gate = CompletableDeferred<CoreValueResult<CloudAccountSnapshot>>()
        val calls = mutableListOf<String>()
        val activityController = Robolectric.buildActivity(MainActivity::class.java).setup()
        val activity = activityController.get()
        val fakeClient = object : OAuthCallbackClient {
            override suspend fun handleOAuthCallback(callbackUrl: String): CoreValueResult<CloudAccountSnapshot> {
                calls += callbackUrl
                return gate.await()
            }
        }
        val job = activity.launchOAuthCallback(fakeClient, "goat2-preview://oauth/callback?state=s1234567890123456&handoff=h1")
        activityController.pause().stop().destroy()
        assertFalse("Destroying MainActivity must NOT cancel in-flight OAuth callback", job.isCancelled)
        gate.complete(CoreValueResult.Success(CloudAccountSnapshot(status = CloudAccountStatus.SIGNED_IN)))
        kotlinx.coroutines.runBlocking { job.join() }
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idle()
        assertEquals(1, calls.size)
        assertTrue(job.isCompleted && !job.isCancelled)
    }

    // ---- P1-3: Bounded Token Poll Retry, Hydration Pending-Flow Restore, Cutover Queuing ----

    @Test
    fun p1_3_tokenPollRetriesBoundedlyOnPendingAndSlowDown() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
        )
        val ws = newWorkspaceFlow()
        val penHttp = LivePenHttp(PenChannel.RELEASE, { null }, { pairing.getOrCreatePhoneIdentity() }, { null }, dispatcher)
        bridge.deviceLoginStartHandler = { _, _, _, _ ->
            """{"deviceCode":"dc-poll","userCode":"UC-P","intervalSec":1,"expiresInSec":120}"""
        }
        var polls = 0
        bridge.deviceTokenPollHandler = { _, _, _ ->
            polls += 1
            if (polls < 3) {
                JSONObject().put("pending", true).put("slowDown", polls == 1).toString()
            } else {
                JSONObject().put("pending", false).put("accountId", "acct-poll").put("assertionJson", """{"sig":"ok"}""").put("members", JSONArray()).toString()
            }
        }
        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = ws,
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2://oauth/callback", httpTransport = okTransport(),
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )
        assertEquals(CoreActionResult.Accepted, controller.beginAccountSignIn("google"))
        val state = extractState(controller.pendingAuthUrl!!)
        val res = controller.completeOAuthCallback("goat2://oauth/callback?state=$state&handoff=h-poll")
        assertTrue("Bounded poll loop must retry pending responses and succeed: $res", res is CoreValueResult.Success)
        assertEquals(3, polls)
    }

    @Test
    fun p1_3_ensureHydratedRestoresPendingFlowEvenWhenRestoreSessionThrowsRecoverableError() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
        )
        val ws = newWorkspaceFlow()
        val penHttp = LivePenHttp(PenChannel.RELEASE, { null }, { pairing.getOrCreatePhoneIdentity() }, { null }, dispatcher)
        bridge.deviceLoginStartHandler = { _, _, _, _ -> """{"deviceCode":"dc-hyd","userCode":"UC-H"}""" }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            JSONObject().put("pending", false).put("accountId", "acct-hyd").put("assertionJson", """{"sig":"ok"}""").put("members", JSONArray()).toString()
        }

        val c1 = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = ws,
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2://oauth/callback", httpTransport = okTransport(),
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )
        assertEquals(CoreActionResult.Accepted, c1.beginAccountSignIn("google"))
        val authUrl = c1.pendingAuthUrl!!
        val state = extractState(authUrl)

        // Simulate transient SecretStoreFailed on restoreSession during process restart.
        val realAdapter = MobileCoreStandInSeam.openCloudAuth(
            AndroidSecretStoreBridge(store), AndroidDpopSigner(store), FfiCloudAuthConfig(),
        )
        var failRestore = true
        RustCloudAuthManagerAdapter.setFactoryOverrideForTests { _, _, _ ->
            object : RustCloudAuthManagerBinding by realAdapter {
                override fun restoreSession(nowMs: Long): FfiCloudSessionMeta? {
                    if (failRestore) throw FfiCloudAuthException.SecretStoreFailed("keystore temporarily locked")
                    return realAdapter.restoreSession(nowMs)
                }
            }
        }

        val c2 = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = ws,
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            redirectUri = "goat2://oauth/callback", httpTransport = okTransport(),
            browserLauncher = { true }, ioDispatcher = dispatcher, clockMs = { 1_700_000_010_000L },
        )
        assertEquals(
            "pendingAuthUrl must be restored even when restoreSession throws recoverable error",
            authUrl,
            c2.pendingAuthUrl,
        )
        assertNull("SIGNED_IN must remain fail-closed when restoreSession failed", c2.accountSession.value.accountId)
        failRestore = false
        val done = c2.completeOAuthCallback("goat2://oauth/callback?state=$state&handoff=h-hyd")
        assertTrue("Callback must succeed using restored pendingFlow: $done", done is CoreValueResult.Success)
    }

    @Test
    fun p1_3_cutoverGatedClientQueuesOAuthCallbackUntilCutoverSettles() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val cutoverFlow = MutableStateFlow<CutoverMigrationState>(CutoverMigrationState.Running)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        bridge.deviceLoginStartHandler = { _, _, _, _ -> """{"deviceCode":"dc-cut","userCode":"UC-CUT"}""" }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            JSONObject().put("pending", false).put("accountId", "acct-cut").put("assertionJson", """{"sig":"ok"}""").put("members", JSONArray()).toString()
        }
        val live = LiveGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            bridge = bridge,
            secretStore = store,
            ioDispatcher = dispatcher,
            alertContext = context,
            cloudHttpTransport = okTransport(),
            browserLauncher = { true },
        )
        assertEquals(CoreActionResult.Accepted, live.pairingHost.beginAccountSignIn())
        val state = extractState(live.cloudAuthController.pendingAuthUrl!!)
        val gated = CutoverGatedGoatCoreClient(
            penChannel = PenChannel.RELEASE,
            cutoverState = cutoverFlow,
            underlyingProvider = { live },
            scope = backgroundScope,
            ioDispatcher = dispatcher,
        )

        var result: CoreValueResult<CloudAccountSnapshot>? = null
        val job = launch {
            result = (gated as OAuthCallbackClient).handleOAuthCallback(
                "${MobileOAuthContract.defaultRedirectUri()}?state=$state&handoff=h-cut",
            )
        }
        runCurrent()
        assertNull("OAuth callback must await cutover settlement instead of failing immediately", result)

        cutoverFlow.value = CutoverMigrationState.NoLegacyData
        runCurrent()
        job.join()
        assertTrue("Queued OAuth callback must succeed after cutover settles: $result", result is CoreValueResult.Success)
    }
}
