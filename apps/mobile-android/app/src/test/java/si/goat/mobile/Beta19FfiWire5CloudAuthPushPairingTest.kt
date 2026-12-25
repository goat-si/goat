package si.goat.mobile

import android.app.Application
import android.app.NotificationManager
import android.content.Context
import android.os.Bundle
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.AndroidDpopSigner
import si.goat.mobile.core.auth.AndroidSecretStoreBridge
import si.goat.mobile.core.auth.CloudAuthHttpTransport
import si.goat.mobile.core.auth.CloudHttpResponse
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.FfiCloudAuthConfig
import si.goat.mobile.core.auth.FfiCloudAuthException
import si.goat.mobile.core.auth.FfiCloudSessionMeta
import si.goat.mobile.core.auth.FfiCloudSessionState
import si.goat.mobile.core.auth.FfiCloudTokensInput
import si.goat.mobile.core.auth.FfiDpopProofResult
import si.goat.mobile.core.auth.FfiOAuthCallbackResult
import si.goat.mobile.core.auth.FfiRefreshStartOutcome
import si.goat.mobile.core.auth.FfiRefreshTicket
import si.goat.mobile.core.auth.LiveCloudAuthAndQrController
import si.goat.mobile.core.auth.RustCloudAuthManagerAdapter
import si.goat.mobile.core.auth.RustCloudAuthManagerBinding
import si.goat.mobile.core.auth.RustPenPairingServiceAdapter
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.RustCanonicalPushRoute
import si.goat.mobile.core.ffi.RustNormalizedPushNotification
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.push.RustPushPlatform
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PairingLinkParser
import si.goat.mobile.core.transport.PairingParseResult
import si.goat.mobile.core.transport.ParsedPairingPayload
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.artifacts.parseArtifactViewerRoute
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import java.io.File
import java.util.concurrent.ConcurrentHashMap

/**
 * Android Beta .19 FFI Wire Lane 5 contract & fail-closed regression suite:
 * - CloudAuth Rust FFI cutover (`DirectCloudAuthUniFfi.openCloudAuthManager` / `defaultCloudAuthConfig`
 *   + Android app-private `stateDirPath` + zero error swallowing).
 * - R-17C `PairingLinkParser` cutover (`DirectCloudAuthUniFfi.parsePairingLinkJson` + fail-closed
 *   rejection when Rust returns `PenServiceException`).
 * - R-19D Push Deep-Link & `GoatFcmMessagingService` cutover (`DirectWave19BinaryWsAndPushUniFfi.normalizePushPayloadMap`
 *   across all `RustCanonicalPushRoute` variants + fail-closed security gates).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [32], application = Application::class)
class Beta19FfiWire5CloudAuthPushPairingTest {

    private val context: Context = ApplicationProvider.getApplicationContext()

    private class InMemorySecretStore : SecureSecretStore {
        private val map = ConcurrentHashMap<String, String>()
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean { map[key] = value; return true }
        override fun remove(key: String): Boolean = map.remove(key) != null
        override fun contains(key: String): Boolean = map.containsKey(key)
    }

    private class RecordingCloudAuthBinding : RustCloudAuthManagerBinding {
        val calls = mutableListOf<String>()
        var state: FfiCloudSessionState = FfiCloudSessionState.SIGNED_OUT
        override fun restoreSession(nowMs: Long): FfiCloudSessionMeta? { calls += "restoreSession"; return null }
        override fun signIn(tokens: FfiCloudTokensInput, nowMs: Long): FfiCloudSessionMeta {
            calls += "signIn:${tokens.accountId}"
            state = FfiCloudSessionState.AUTHENTICATED
            return FfiCloudSessionMeta(tokens.accountId, state, tokens.expiresAtMs)
        }
        override fun sessionMeta(nowMs: Long): FfiCloudSessionMeta? { calls += "sessionMeta"; return null }
        override fun sessionState(nowMs: Long): FfiCloudSessionState { calls += "sessionState"; return state }
        override fun verifyOAuthCallback(callbackUrl: String, expectedRedirectUri: String, expectedState: String): FfiOAuthCallbackResult {
            calls += "verifyOAuthCallback"
            return FfiOAuthCallbackResult("rust-handoff-code", expectedState)
        }
        override fun beginRefresh(nowMs: Long, force: Boolean): FfiRefreshStartOutcome = FfiRefreshStartOutcome.Proceed(1L, 1L)
        override fun commitRefresh(ticket: FfiRefreshTicket, newTokens: FfiCloudTokensInput, nowMs: Long): FfiCloudSessionMeta =
            FfiCloudSessionMeta(newTokens.accountId, FfiCloudSessionState.AUTHENTICATED, newTokens.expiresAtMs)
        override fun abortRefresh(ticket: FfiRefreshTicket): Boolean = true
        override fun recordDpopNonce(targetUrl: String, nonce: String): String = "https://auth.trygoat.ai"
        override fun mintDpopProof(httpMethod: String, targetUrl: String, nonce: String?, issuedAtSecs: Long, bindAccessToken: Boolean): FfiDpopProofResult {
            calls += "mintDpopProof:$httpMethod"
            return FfiDpopProofResult("rust.jwt.sig", "rust-jkt", httpMethod, targetUrl, "jti-1", issuedAtSecs, nonce)
        }
        override fun publicKeyThumbprint(): String { calls += "publicKeyThumbprint"; return "rust-jkt" }
        override fun signOut() { calls += "signOut"; state = FfiCloudSessionState.SIGNED_OUT }
        override fun markRevoked() { calls += "markRevoked"; state = FfiCloudSessionState.REVOKED }
    }

    @After
    fun tearDown() {
        RustCloudAuthManagerAdapter.resetForTests()
        PairingLinkParser.resetForTests()
        GoatDeepLink.resetPushNormalizerForTests()
        GoatPushMessageHandler.resetForegroundCheckForTests()
        context.getSystemService(NotificationManager::class.java)?.cancelAll()
    }

    // ---- 1. CloudAuth Rust FFI Cutover ----

    @Test
    fun cloudAuthAdapterDelegatesToDirectUniFfiAndNeverSwallowsRustErrors() {
        val store = InMemorySecretStore()
        val secretBridge = AndroidSecretStoreBridge(store)
        val signer = AndroidDpopSigner(store)
        val rustBinding = RecordingCloudAuthBinding()
        var capturedConfig: FfiCloudAuthConfig? = null

        RustCloudAuthManagerAdapter.directDefaultConfigProvider = {
            FfiCloudAuthConfig(vaultNamespace = "goat.cloud.rust", allowLoopbackHttp = false, refreshSkewMs = 45_000L, maxDpopNonceOrigins = 32)
        }
        assertEquals("goat.cloud.rust", RustCloudAuthManagerAdapter.defaultConfig().vaultNamespace)
        assertEquals(45_000L, RustCloudAuthManagerAdapter.defaultConfig().refreshSkewMs)

        RustCloudAuthManagerAdapter.directOpener = { _, _, cfg ->
            capturedConfig = cfg
            rustBinding
        }
        val opened = RustCloudAuthManagerAdapter.open(secretBridge, signer, FfiCloudAuthConfig(stateDirPath = "/data/user/0/app/no_backup/goat-cloud-auth"))
        assertSame("open() must return the direct Rust binding when available", rustBinding, opened)
        assertEquals("/data/user/0/app/no_backup/goat-cloud-auth", capturedConfig?.stateDirPath)

        // Fail-closed: Rust FfiCloudAuthException MUST propagate (never silently fall back to JVM!).
        RustCloudAuthManagerAdapter.directOpener = { _, _, _ ->
            throw FfiCloudAuthException.Conflict("namespace policy conflict in Rust")
        }
        val err = runCatching { RustCloudAuthManagerAdapter.open(secretBridge, signer) }.exceptionOrNull()
        assertTrue("Rust Conflict must propagate directly, got $err", err is FfiCloudAuthException.Conflict)

        // P3 #6 parity: vaultNamespace containing ".." must fail closed with InvalidInput.
        assertTrue(
            runCatching {
                RustCloudAuthManagerAdapter.open(secretBridge, signer, FfiCloudAuthConfig(vaultNamespace = "goat..evil"))
            }.exceptionOrNull() is FfiCloudAuthException.InvalidInput,
        )

        // Standalone PenPairingService seam compiles & returns null safely in headless stub mode.
        assertNull(RustPenPairingServiceAdapter.openStandaloneService(PenChannel.RELEASE))
    }

    @Test
    fun liveCloudAuthControllerFailsClosedOnSecretStoreFailedAndRetriesAfterUnlock() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        // Pre-seed metadata as if a prior session existed before keystore locked / state marker tampered.
        store.putString(
            si.goat.mobile.core.auth.MobileOAuthContract.CLOUD_META_SECRET_KEY,
            JSONObject().put("accountId", "acct-persisted").put("email", "a@goat.si").put("machines", JSONArray()).toString(),
        )
        var failRestore = true
        val binding = object : RustCloudAuthManagerBinding by RecordingCloudAuthBinding() {
            override fun restoreSession(nowMs: Long): FfiCloudSessionMeta? {
                if (failRestore) throw FfiCloudAuthException.SecretStoreFailed("keystore locked")
                return FfiCloudSessionMeta("acct-persisted", FfiCloudSessionState.AUTHENTICATED, 2_000_000L)
            }
        }
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
            ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )
        val penHttp = LivePenHttp(
            channel = PenChannel.RELEASE, socketFor = { "s1" }, hostFor = { null },
            identityFor = { pairing.getOrCreatePhoneIdentity() },
            execute = { _, _ -> JSONObject().put("status", 200).put("body", "{}") },
            ioDispatcher = dispatcher,
        )
        val wsFlow = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected, activeEnvironmentName = null, accountInitial = "J",
                hosts = emptyList(), needsYouCount = 0, bots = emptyList(), threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(),
            ),
        )
        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = wsFlow,
            onReconnectHost = { CoreActionResult.Accepted }, cloudAuthManager = binding,
            ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )

        // While Rust restoreSession throws SecretStoreFailed, controller MUST stay SIGNED_OUT (fail closed).
        val whileLocked = controller.refreshCloudAccount() as CoreValueResult.Success
        assertEquals(si.goat.mobile.features.library.projects.CloudAccountStatus.SIGNED_OUT, whileLocked.value.status)

        // Once keystore unlocks, hydrated was not latched so retry hydrates cleanly.
        failRestore = false
        val afterUnlock = controller.refreshCloudAccount() as CoreValueResult.Success
        assertEquals(si.goat.mobile.features.library.projects.CloudAccountStatus.SIGNED_IN, afterUnlock.value.status)
        assertEquals("acct-persisted", afterUnlock.value.account?.accountId)
    }

    @Test
    fun concurrentEnsureHydratedSerializesRestoreSessionWithoutRustLeaseConflict() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        store.putString(
            si.goat.mobile.core.auth.MobileOAuthContract.CLOUD_META_SECRET_KEY,
            JSONObject().put("accountId", "acct-concurrent").put("email", "c@goat.si").put("machines", JSONArray()).toString(),
        )
        store.putString(
            si.goat.mobile.core.auth.MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY,
            JSONObject().put("entitlement", "ent-concurrent").put("assertionJson", """{"v":1}""").toString(),
        )
        val inFlight = java.util.concurrent.atomic.AtomicBoolean(false)
        val restoreCalls = java.util.concurrent.atomic.AtomicInteger(0)
        val restoreEntered = java.util.concurrent.CountDownLatch(1)
        val releaseRestore = java.util.concurrent.CountDownLatch(1)
        val singleFlightBinding = object : RustCloudAuthManagerBinding by RecordingCloudAuthBinding() {
            override fun restoreSession(nowMs: Long): FfiCloudSessionMeta? {
                if (!inFlight.compareAndSet(false, true)) {
                    throw FfiCloudAuthException.Conflict("another cloud auth vault operation is already in progress")
                }
                try {
                    restoreCalls.incrementAndGet()
                    restoreEntered.countDown()
                    releaseRestore.await(5, java.util.concurrent.TimeUnit.SECONDS)
                    return FfiCloudSessionMeta("acct-concurrent", FfiCloudSessionState.AUTHENTICATED, 2_000_000L)
                } finally {
                    inFlight.set(false)
                }
            }
        }
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
            ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )
        val penHttp = LivePenHttp(
            channel = PenChannel.RELEASE, socketFor = { "s1" }, hostFor = { null },
            identityFor = { pairing.getOrCreatePhoneIdentity() },
            execute = { _, _ -> JSONObject().put("status", 200).put("body", "{}") },
            ioDispatcher = dispatcher,
        )
        val wsFlow = MutableStateFlow(
            WorkspaceSnapshot(
                connectionState = CoreConnectionState.Disconnected, activeEnvironmentName = null, accountInitial = "J",
                hosts = emptyList(), needsYouCount = 0, bots = emptyList(), threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(),
            ),
        )
        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = wsFlow,
            onReconnectHost = { CoreActionResult.Accepted }, cloudAuthManager = singleFlightBinding,
            ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )

        val entA = java.util.concurrent.atomic.AtomicReference<String>()
        val entB = java.util.concurrent.atomic.AtomicReference<String>()
        val tA = Thread { entA.set(controller.currentEntitlement()) }
        val tB = Thread {
            assertTrue(restoreEntered.await(5, java.util.concurrent.TimeUnit.SECONDS))
            entB.set(controller.currentEntitlement())
        }
        tA.start()
        tB.start()
        assertTrue(restoreEntered.await(5, java.util.concurrent.TimeUnit.SECONDS))
        releaseRestore.countDown()
        tA.join(5_000L)
        tB.join(5_000L)

        assertEquals("restoreSession must be called strictly once under hydrateLock", 1, restoreCalls.get())
        assertEquals("ent-concurrent", entA.get())
        assertEquals("ent-concurrent", entB.get())
        assertEquals(
            si.goat.mobile.features.library.projects.CloudAccountStatus.SIGNED_IN,
            controller.toCloudAccountSnapshot().status,
        )
    }

    @Test
    fun liveCloudAuthControllerPassesStableAppPrivateStateDirToRustCloudAuthHandle() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val rustBinding = RecordingCloudAuthBinding()
        var openedCfg: FfiCloudAuthConfig? = null
        RustCloudAuthManagerAdapter.directOpener = { _, _, cfg ->
            openedCfg = cfg
            rustBinding
        }

        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
            ioDispatcher = dispatcher, clockMs = { 1_700_000_000_000L },
        )
        val penHttp = LivePenHttp(
            channel = PenChannel.RELEASE, socketFor = { "s1" }, hostFor = { null },
            identityFor = { pairing.getOrCreatePhoneIdentity() },
            execute = { _, _ -> JSONObject().put("status", 200).put("body", "{}") },
            ioDispatcher = dispatcher,
        )
        val wsFlow = MutableStateFlow(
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
        bridge.deviceLoginStartHandler = { _, _, _, _ -> JSONObject().put("deviceCode", "dc-1").put("userCode", "UC-1").toString() }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            JSONObject().put("pending", false).put("accountId", "acct-rust-1").put("assertionJson", """{"v":1}""").put("members", JSONArray()).toString()
        }
        val transport = object : CloudAuthHttpTransport {
            override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?) = CloudHttpResponse(200, """{"ok":true}""")
            override suspend fun getJson(url: String, bearerToken: String?) = CloudHttpResponse(200, "{}")
        }

        val controller = LiveCloudAuthAndQrController(
            bridge = bridge, penChannel = PenChannel.RELEASE, secretStore = store,
            pairingControllerProvider = { pairing }, penHttp = penHttp, workspaceFlow = wsFlow,
            onReconnectHost = { CoreActionResult.Accepted }, applicationContext = context,
            loginBaseUrl = "https://auth.trygoat.ai", redirectUri = "goat2://oauth/callback",
            httpTransport = transport, browserLauncher = { true }, ioDispatcher = dispatcher,
            clockMs = { 1_700_000_000_000L },
        )

        val stateDir = openedCfg?.stateDirPath
        assertNotNull("Controller with Android Context MUST provide stable stateDirPath to Rust CloudAuthManagerHandle", stateDir)
        assertTrue("stateDirPath must be absolute: $stateDir", File(stateDir!!).isAbsolute)
        assertTrue("stateDirPath must live in app-private goat-cloud-auth folder: $stateDir", stateDir.endsWith("/goat-cloud-auth"))

        assertEquals(CoreActionResult.Accepted, controller.beginAccountSignIn("google"))
        val state = controller.pendingAuthUrl!!.substringAfter("state=").substringBefore("&")
        val done = controller.completeOAuthCallback("goat2://oauth/callback?state=$state&handoff=h-1")
        assertTrue("Expected Success, got $done", done is CoreValueResult.Success)
        assertEquals("rust-jkt", controller.dpopPublicKeyThumbprint())
        assertEquals("rust.jwt.sig", controller.mintDpopProof("POST", "https://auth.trygoat.ai/v1/token").proofJwt())
        assertEquals(CoreActionResult.Accepted, controller.signOutAccount())

        assertTrue(rustBinding.calls.contains("restoreSession"))
        assertTrue(rustBinding.calls.contains("verifyOAuthCallback"))
        assertTrue(rustBinding.calls.contains("signIn:acct-rust-1"))
        assertTrue(rustBinding.calls.contains("mintDpopProof:POST"))
        assertTrue(rustBinding.calls.contains("signOut"))
    }

    // ---- 2. R-17C PairingLinkParser Rust FFI Cutover ----

    @Test
    fun pairingLinkParserDelegatesToRustJsonAndFailsClosedWhenRustRejects() {
        var capturedOptionsJson: String? = null
        PairingLinkParser.directRustAvailableProbe = { true }

        // 2a. pen_qr JSON parity
        PairingLinkParser.directParsePairingLinkJson = { _, opts ->
            capturedOptionsJson = opts
            JSONObject()
                .put("schemaVersion", 1)
                .put("kind", "pen_qr")
                .put("scheme", "goat2")
                .put("routeKind", "tailscale_direct")
                .put(
                    "penQr",
                    JSONObject()
                        .put("version", 2)
                        .put("nodeId", "abcdefghijklmnop")
                        .put("serverNoisePubB64", "pub-b64")
                        .put("secretB64", "sec-b64")
                        .put("expiresAtUnixSeconds", 1_900_000_000L)
                        .put("relays", JSONArray().put("wss://relay.goat.si"))
                        .put("direct", JSONArray().put("100.64.1.2:47021")),
                ).toString()
        }
        val qrRes = PairingLinkParser.parse("goat2://pair?pen=dummy", listOf("wss://relay.goat.si"), 1_800_000_000L)
        assertTrue(qrRes is PairingParseResult.Valid)
        val qr = ((qrRes as PairingParseResult.Valid).payload as ParsedPairingPayload.PenQr).qr
        assertEquals(2, qr.version)
        assertEquals("abcdefghijklmnop", qr.nodeId)
        assertEquals("sec-b64", qr.inviteSecretB64)
        assertEquals(listOf("100.64.1.2:47021"), qr.direct)
        val sentOpts = JSONObject(capturedOptionsJson!!)
        assertEquals(1_800_000_000L, sentOpts.getLong("nowUnixSeconds"))
        assertEquals("wss://relay.goat.si", sentOpts.getJSONArray("compiledRelays").getString(0))

        // 2b. pen_token_link, direct_host_url, and manual_code JSON parity
        PairingLinkParser.directParsePairingLinkJson = { _, _ ->
            """{"schemaVersion":1,"kind":"pen_token_link","scheme":"goat2-native","routeKind":"direct_lan","token":"tok-1"}"""
        }
        val tok = (PairingLinkParser.parse("goat2-native://pair?pen=tok-1&route=lan") as PairingParseResult.Valid).payload as ParsedPairingPayload.PenTokenLink
        assertEquals(ConnectionRouteKind.DIRECT_LAN, tok.routeHint)
        assertEquals("tok-1", tok.token)

        PairingLinkParser.directParsePairingLinkJson = { _, _ ->
            """{"schemaVersion":1,"kind":"direct_host_url","scheme":"https","routeKind":"tailscale_direct","hostOrigin":"https://studio.ts.net","token":"t-9"}"""
        }
        val host = (PairingLinkParser.parse("https://studio.ts.net/#token=t-9") as PairingParseResult.Valid).payload as ParsedPairingPayload.DirectHostUrl
        assertEquals("https://studio.ts.net", host.hostOrigin)
        assertEquals("t-9", host.token)
        assertEquals(ConnectionRouteKind.TAILSCALE, host.routeKind)

        PairingLinkParser.directParsePairingLinkJson = { _, _ ->
            """{"schemaVersion":1,"kind":"manual_code","routeKind":"pen_relay","code":"ABCD-1234"}"""
        }
        val manual = (PairingLinkParser.parse("ABCD-1234") as PairingParseResult.Valid).payload as ParsedPairingPayload.ManualCode
        assertEquals("ABCD-1234", manual.code)

        // 2c. Fail-closed: when native Rust is available and rejects (returns null), NEVER fall back to JVM!
        PairingLinkParser.directParsePairingLinkJson = { _, _ -> null }
        val rejected = PairingLinkParser.parse("ABCDEF12")
        assertTrue("Rust rejection must fail closed without JVM fallback, got $rejected", rejected is PairingParseResult.Invalid)

        // 2d. Malformed, wrong-schema, or JSON-null Rust payloads fail closed / never produce literal "null"
        assertTrue(PairingLinkParser.decodeRustParsedJson("not-json") is PairingParseResult.Invalid)
        assertTrue(PairingLinkParser.decodeRustParsedJson("""{"schemaVersion":2,"kind":"manual_code","code":"ABCDEF"}""") is PairingParseResult.Invalid)
        assertTrue(PairingLinkParser.decodeRustParsedJson("""{"schemaVersion":1,"kind":"pen_qr","penQr":{"version":2}}""") is PairingParseResult.Invalid)
        assertTrue(PairingLinkParser.decodeRustParsedJson("""{"schemaVersion":1,"kind":"manual_code","code":null}""") is PairingParseResult.Invalid)
        val nullTokenHost = (PairingLinkParser.decodeRustParsedJson("""{"schemaVersion":1,"kind":"direct_host_url","hostOrigin":"https://studio.ts.net","token":null}""") as PairingParseResult.Valid).payload as ParsedPairingPayload.DirectHostUrl
        assertEquals("", nullTokenHost.token)
    }

    // ---- 3. R-19D Push Deep-Link & GoatFcmMessagingService Cutover ----

    @Test
    fun pushDeepLinkAndFcmServiceDelegateToRustNormalizePushPayloadMapAcrossAllRoutes() {
        GoatDeepLink.directPushAvailableProbe = { true }
        var seenPlatform: RustPushPlatform? = null

        fun setRustRoute(
            route: RustCanonicalPushRoute,
            kind: String? = null,
            envId: String? = "env-1",
            threadId: String? = null,
            eventId: String? = "ev-rust-1",
            botId: String? = null,
            requestId: String? = null,
        ) {
            GoatDeepLink.directPushNormalizer = { platform, _ ->
                seenPlatform = platform
                RustNormalizedPushNotification(
                    platform = platform, eventId = eventId, kind = kind, environmentId = envId,
                    machineId = envId, threadId = threadId, botId = botId, requestId = requestId,
                    badgeCount = null, route = route, canonicalPath = null,
                )
            }
        }

        // Thread route (with delimiter-containing threadId)
        setRustRoute(RustCanonicalPushRoute.Thread("env-1", "env-1", "slack::C123::ts", null), kind = "needs_you", threadId = "slack::C123::ts")
        assertEquals("${BuildConfig.APP_SCHEME}://threads/env-1/slack%3A%3AC123%3A%3Ats", GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("kind" to "needs_you")))
        assertEquals(RustPushPlatform.FCM, seenPlatform)

        // Bot route
        setRustRoute(RustCanonicalPushRoute.Bot("env-1", "env-1", "bot-7", null), kind = "bot_reply", botId = "bot-7")
        assertEquals("${BuildConfig.APP_SCHEME}://bot?botId=bot-7&rosterEnvironmentId=env-1", GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("kind" to "bot_reply")))

        // Bot route with a thread: the chat that answered, one of several the bot can have
        setRustRoute(RustCanonicalPushRoute.Bot("env-1", "env-1", "bot-7", "thr-tab-2"), kind = "bot_reply", threadId = "thr-tab-2", botId = "bot-7")
        assertEquals(
            GoatDeepLink.Detail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "thr-tab-2")))),
            GoatDeepLink.fromNotificationData(mapOf("kind" to "bot_reply")),
        )

        // Decision route (no threadId -> decisions; with threadId -> thread?requestId=...)
        setRustRoute(RustCanonicalPushRoute.Decision("env-1", "env-1", "dec-1", "req-9", null), kind = "decision", requestId = "req-9")
        assertEquals(GoatDeepLink.Route(GoatRoute.Decisions), GoatDeepLink.fromNotificationData(mapOf("kind" to "decision")))
        setRustRoute(RustCanonicalPushRoute.Decision("env-1", "env-1", null, "req-9", "t-5"), kind = "decision", threadId = "t-5", requestId = "req-9")
        val decThread = GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("kind" to "decision"))!!
        assertTrue(decThread.contains("requestId=req-9"))
        assertEquals(GoatDeepLink.Detail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "t-5")))), GoatDeepLink.parse(decThread))

        // Handoff route
        setRustRoute(RustCanonicalPushRoute.Handoff("env-1", "env-1", "hnd-2", null), kind = "handoff", requestId = "hnd-2")
        assertEquals(GoatDeepLink.Route(GoatRoute.Decisions), GoatDeepLink.fromNotificationData(mapOf("kind" to "handoff")))

        // PullRequest route (owner/repo + projectId)
        setRustRoute(RustCanonicalPushRoute.PullRequest("env-1", "env-1", "goat-si/goat", 6996L, null, null), kind = "pr")
        val prUrl = GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("kind" to "pr", "projectId" to "proj-1"))!!
        assertEquals(GoatDeepLink.Detail(GoatRoute.PullRequest("env-1", "proj-1", "goat-si/goat", 6996)), GoatDeepLink.parse(prUrl))

        // Artifact route (preserves version & posts via GoatPushMessageHandler)
        setRustRoute(RustCanonicalPushRoute.Artifact("env-1", "env-1", "art-55", null), kind = "artifact", eventId = "ev-rust-art")
        val manager = context.getSystemService(NotificationManager::class.java)!!
        manager.cancelAll()
        GoatPushMessageHandler.isAppInForeground = { false }
        GoatPushMessageHandler.onPushData(context, mapOf("kind" to "artifact", "version" to "4"))
        val posted = manager.activeNotifications.single { it.tag.endsWith("ev-rust-art") }
        val artLink = GoatDeepLink.parse(shadowOf(posted.notification.contentIntent).savedIntent.dataString!!) as GoatDeepLink.Route
        assertEquals(4, parseArtifactViewerRoute(artLink.route as GoatRoute.ArtifactViewer)?.version)

        // Inbox, Pairing, Settings, SilentDismiss, Ignore
        setRustRoute(RustCanonicalPushRoute.Inbox("env-1", "env-1", "artifacts"), kind = "artifact")
        assertEquals("${BuildConfig.APP_SCHEME}://library", GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("kind" to "artifact")))
        setRustRoute(RustCanonicalPushRoute.Pairing("CODE99", null))
        assertEquals("${BuildConfig.APP_SCHEME}://pair?code=CODE99", GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("kind" to "pairing")))
        setRustRoute(RustCanonicalPushRoute.Settings("usage"))
        assertEquals("${BuildConfig.APP_SCHEME}://settings/usage", GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("kind" to "settings")))

        setRustRoute(RustCanonicalPushRoute.SilentDismiss("env-1", "env-1", "t-1", null, 0), kind = "dismiss")
        assertTrue(GoatDeepLink.isSilentNotificationDismiss(mapOf("kind" to "dismiss")))
        assertNull(GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("kind" to "dismiss")))

        setRustRoute(RustCanonicalPushRoute.Ignore("test_notification"), kind = "settings_test")
        assertNull(GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("kind" to "settings_test")))

        // Fail-closed: when Rust rejects (returns null while native .so available), ALL payloads fail closed (zero fallback)
        GoatDeepLink.directPushNormalizer = { _, _ -> null }
        assertNull(GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("kind" to "needs_you", "environmentId" to "env-1", "threadId" to "t-1")))
        assertNull(GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("url" to "/threads/env-1/t-1/files/.%2e/secret")))
        assertNull(GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("kind" to "pr", "environmentId" to "env-1", "projectId" to "p1", "repository" to "goat", "prNumber" to "42")))

        // P1 #1: Hardened explicit URL validator rejects .%2e, %2e., %00-%1f, %7f, custom port, and >2048 chars
        for (unsafe in listOf(
            "/threads/env-1/t-1/files/.%2e/secret",
            "/threads/env-1/t-1/files/%2e./secret",
            "/threads/env-1/t-1%00",
            "/threads/env-1/t-1%1f",
            "/threads/env-1/t-1%7f",
            "goat2://threads:8443/env-1/t-1",
            "/" + "a".repeat(2050),
        )) {
            assertNull("Unsafe explicit URL must fail closed: $unsafe", GoatDeepLink.validateNotificationExplicitUrl(unsafe))
        }

        // P2 #2 & #3: Allowlisted HTTPS universal link normalized by Rust preserves route-level envId/threadId, and Thread uses machineId
        setRustRoute(RustCanonicalPushRoute.Thread("env-uni", null, "t-uni", null), envId = null)
        val uniResolved = GoatDeepLink.resolvePushNotification(mapOf("url" to "https://app.goat.si/threads/env-uni/t-uni"))
        assertNotNull("Rust-normalized HTTPS universal link must succeed", uniResolved)
        assertEquals("${BuildConfig.APP_SCHEME}://threads/env-uni/t-uni", uniResolved!!.deepLinkUrl)
        assertEquals("env-uni", uniResolved.environmentId)
        assertEquals("t-uni", uniResolved.threadId)

        setRustRoute(RustCanonicalPushRoute.Thread(null, "mach-7", "t-7", null), envId = null)
        val machResolved = GoatDeepLink.resolvePushNotification(mapOf("kind" to "needs_you"))
        assertEquals("${BuildConfig.APP_SCHEME}://threads/mach-7/t-7", machResolved?.deepLinkUrl)
        assertEquals("mach-7", machResolved?.environmentId)

        // Blocked Settings sections fail closed even when Rust returns Settings(section)
        setRustRoute(RustCanonicalPushRoute.Settings("auth"))
        assertNull(GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("url" to "goat2://settings/auth")))
        setRustRoute(RustCanonicalPushRoute.Settings("waitlist"))
        assertNull(GoatDeepLink.buildNotificationDeepLinkUrl(mapOf("url" to "goat2://settings/waitlist")))

        // Fail-closed: foreign native flavor scheme rejected even if Rust returned a route
        val foreignScheme = (setOf("goat2-native", "goat2-native-dev") - BuildConfig.APP_SCHEME).first()
        setRustRoute(RustCanonicalPushRoute.Thread("env-1", "env-1", "t-1", null))
        assertNull(
            GoatPushMessageHandler.extractDeepLinkFromPushExtras(
                Bundle().apply { putString("deepLink", "$foreignScheme://threads/env-1/t-1") },
            ),
        )
    }

    // ---- 4. Ownership Hygiene & Ratchet Guard ----

    @Test
    fun allSixOwnedProductionFilesStayUnder800LinesWithZeroReflectionBase64OrBeta7Stubs() {
        val candidates = listOf(File("src/main/java/si/goat/mobile"), File("app/src/main/java/si/goat/mobile"), File("apps/mobile-android/app/src/main/java/si/goat/mobile"))
        val root = candidates.first { it.isDirectory }
        val owned = listOf(
            "core/auth/RustCloudAuthBindings.kt",
            "core/auth/RustDpopAndPairingBindings.kt",
            "core/auth/LiveCloudAuthAndQrController.kt",
            "core/push/GoatFcmMessagingService.kt",
            "navigation/GoatDeepLink.kt",
            "core/transport/PairingLinkParser.kt",
        )
        for (rel in owned) {
            val text = File(root, rel).readText()
            assertTrue("$rel must be < 800 lines", text.lines().size < 800)
            assertFalse("$rel must not contain java.lang.reflect", text.contains("java.lang.reflect"))
            assertFalse("$rel must not contain Class.forName", text.contains("Class.forName"))
            assertFalse("$rel must not contain java.util.Base64", text.contains("java.util.Base64"))
            assertFalse("$rel must not retain obsolete BETA7_DIRECT_UNIFFI_BIND comment", text.contains("BETA7_DIRECT_UNIFFI_BIND"))
        }
    }
}
