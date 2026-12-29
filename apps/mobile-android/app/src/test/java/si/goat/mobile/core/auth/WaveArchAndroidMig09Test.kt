package si.goat.mobile.core.auth

import si.goat.mobile.testsupport.InMemorySecretStore
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.FakeNativeClientBridge
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.CloudAccountStatus
import si.goat.mobile.features.pairing.pairing.AccountSessionStatus
import si.goat.mobile.features.pairing.pairing.LivePairingHost
import java.io.File
import java.math.BigInteger
import java.security.AlgorithmParameters
import java.security.KeyFactory
import java.security.Signature
import java.security.spec.ECGenParameterSpec
import java.security.spec.ECParameterSpec
import java.security.spec.ECPoint
import java.security.spec.ECPublicKeySpec
import java.util.Base64
import java.util.concurrent.ConcurrentHashMap

@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WaveArchAndroidMig09Test {


    private fun emptyWorkspace(): WorkspaceSnapshot = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Disconnected,
        activeEnvironmentName = null,
        accountInitial = "J",
        hosts = emptyList(),
        needsYouCount = 0,
        bots = emptyList(),
        threads = emptyList(),
        inboxItems = emptyList(),
        librarySections = emptyList(),
    )

    @After
    fun tearDown() {
        RustCloudAuthManagerAdapter.resetForTests()
    }

    @Test
    fun androidDpopSignerGeneratesP256JwkAndCompact64ByteEs256Signature() {
        val store = InMemorySecretStore()
        val signer = AndroidDpopSigner(store)
        val jwk = signer.publicKeyJwk()
        assertEquals("EC", jwk.kty)
        assertEquals("P-256", jwk.crv)
        val xBytes = Base64.getUrlDecoder().decode(jwk.x)
        val yBytes = Base64.getUrlDecoder().decode(jwk.y)
        assertEquals(32, xBytes.size)
        assertEquals(32, yBytes.size)

        // Persisted key survives a fresh AndroidDpopSigner over the same SecureSecretStore.
        val signer2 = AndroidDpopSigner(store)
        assertEquals(jwk, signer2.publicKeyJwk())

        // Empty signing input must fail closed.
        assertTrue(runCatching { signer.signEs256(ByteArray(0)) }.exceptionOrNull() is FfiDpopSignerError.SigningFailed)

        val input = "eyJ0eXAiOiJkcG9wK2p3dCJ9.eyJodG0iOiJQT1NUIn0".toByteArray(Charsets.UTF_8)
        val sig = signer.signEs256(input)
        assertEquals(64, sig.size)
        assertFalse(sig.copyOfRange(0, 32).all { it == 0.toByte() })
        assertFalse(sig.copyOfRange(32, 64).all { it == 0.toByte() })

        // Verify compact r||s converts back to valid ECDSA signature under the published JWK.
        val params = AlgorithmParameters.getInstance("EC").apply {
            init(ECGenParameterSpec("secp256r1"))
        }.getParameterSpec(ECParameterSpec::class.java)
        val pubKey = KeyFactory.getInstance("EC").generatePublic(
            ECPublicKeySpec(ECPoint(BigInteger(1, xBytes), BigInteger(1, yBytes)), params),
        )
        val verified = Signature.getInstance("SHA256withECDSA").run {
            initVerify(pubKey)
            update(input)
            verify(compactP1363ToDerForTest(sig))
        }
        assertTrue("ES256 signature must verify against published P-256 JWK", verified)
    }

    @Test
    fun cloudAuthManagerHandleEnforcesRedactionRefreshFenceDpopProofAndNegativeSecurityCases() {
        val store = InMemorySecretStore()
        val signer = AndroidDpopSigner(store)
        val secretBridge = AndroidSecretStoreBridge(store)
        val cfg = FfiCloudAuthConfig(
            vaultNamespace = "goat.mobile.android.test",
            allowLoopbackHttp = false,
            refreshSkewMs = 60_000L,
            maxDpopNonceOrigins = 4,
            stateDirPath = null,
        )
        val mgr = RustCloudAuthManagerAdapter.open(secretBridge, signer, cfg)
        assertEquals(FfiCloudSessionState.SIGNED_OUT, mgr.sessionState(1_000_000L))

        // Redaction invariant: opaque secret carriers must never print raw tokens/codes/proofs.
        val tokens = FfiCloudTokensInput(
            accountId = "acct-mig09",
            accessToken = "super-secret-access-token-xyz",
            refreshToken = "super-secret-refresh-token-abc",
            expiresAtMs = 1_500_000L,
            dpopThumbprint = mgr.publicKeyThumbprint(),
        )
        assertFalse(tokens.toString().contains("super-secret-access-token-xyz"))
        assertFalse(tokens.toString().contains("super-secret-refresh-token-abc"))

        val meta = mgr.signIn(tokens, nowMs = 1_000_000L)
        assertEquals("acct-mig09", meta.accountId)
        assertEquals(FfiCloudSessionState.AUTHENTICATED, meta.state)

        // OAuth callback verification rejects duplicate params, fragments, evil hosts & mismatched state fail-closed.
        val validState = "0123456789abcdef01234567"
        val cb = mgr.verifyOAuthCallback(
            callbackUrl = "goat2://oauth/callback?state=$validState&handoff=handoff-secret-42",
            expectedRedirectUri = "goat2://oauth/callback",
            expectedState = validState,
        )
        assertEquals("handoff-secret-42", cb.code())
        assertFalse(cb.toString().contains("handoff-secret-42"))
        assertFalse(cb.toString().contains(validState))

        val badCallbacks = listOf(
            "goat2://oauth/callback?state=$validState&state=$validState&handoff=h1",
            "goat2://oauth/callback?state=$validState&handoff=h1&handoff=h2",
            "goat2://oauth/callback?state=$validState&handoff=h1#frag",
            "https://evil.example/callback?state=$validState&handoff=h1",
            "goat2://oauth/callback?state=wrong-state-12345678&handoff=h1",
        )
        for (badUrl in badCallbacks) {
            val err = runCatching { mgr.verifyOAuthCallback(badUrl, "goat2://oauth/callback", validState) }.exceptionOrNull()
            assertTrue("Expected InvalidCallback for $badUrl, got $err", err is FfiCloudAuthException.InvalidCallback)
        }

        // Plaintext non-loopback HTTP must be rejected by DPoP origin policy.
        val httpErr = runCatching {
            mgr.mintDpopProof("POST", "http://auth.trygoat.ai/v1/token", null, 1_700_000_000L, true)
        }.exceptionOrNull()
        assertTrue("Expected OriginRejected for plaintext HTTP", httpErr is FfiCloudAuthException.OriginRejected)

        // DPoP proof minting strips query/fragment in htu, binds ath + nonce, and redacts toString().
        mgr.recordDpopNonce("https://auth.trygoat.ai/v1/token?foo=bar", "server-nonce-99")
        val proof = mgr.mintDpopProof("post", "https://auth.trygoat.ai/v1/token?ignored=1#frag", null, 1_700_000_000L, true)
        assertEquals("POST", proof.htm())
        assertEquals("https://auth.trygoat.ai/v1/token", proof.htu())
        assertEquals("server-nonce-99", proof.nonceUsed())
        assertEquals(mgr.publicKeyThumbprint(), proof.jwkThumbprint())
        assertFalse(proof.toString().contains(proof.proofJwt()))
        assertFalse(proof.toString().contains("server-nonce-99"))
        val jwtParts = proof.proofJwt().split('.')
        assertEquals(3, jwtParts.size)
        val payloadJson = JSONObject(String(Base64.getUrlDecoder().decode(jwtParts[1]), Charsets.UTF_8))
        assertEquals("POST", payloadJson.getString("htm"))
        assertEquals("https://auth.trygoat.ai/v1/token", payloadJson.getString("htu"))
        assertEquals("server-nonce-99", payloadJson.getString("nonce"))
        assertTrue(payloadJson.optString("ath").isNotBlank())

        // Single-flight refresh fence: fresh -> FreshTokenAvailable; forced -> Proceed then InFlight.
        assertTrue(mgr.beginRefresh(1_000_000L, force = false) is FfiRefreshStartOutcome.FreshTokenAvailable)
        val proceed = mgr.beginRefresh(1_000_000L, force = true) as FfiRefreshStartOutcome.Proceed
        assertTrue(mgr.beginRefresh(1_000_000L, force = true) is FfiRefreshStartOutcome.InFlight)
        val ticket = FfiRefreshTicket(proceed.sessionGeneration, proceed.refreshEpoch)
        val rotated = mgr.commitRefresh(
            ticket = ticket,
            newTokens = FfiCloudTokensInput("acct-mig09", "rotated-access-token-2", "rotated-refresh-token-2", 2_500_000L, mgr.publicKeyThumbprint()),
            nowMs = 1_000_010L,
        )
        assertEquals(2_500_000L, rotated.expiresAtMs)

        // Revocation wipes session, blocks stale refresh commit, and blocks restore until explicit sign-in.
        val proceed2 = mgr.beginRefresh(1_000_015L, force = true) as FfiRefreshStartOutcome.Proceed
        mgr.markRevoked()
        assertEquals(FfiCloudSessionState.REVOKED, mgr.sessionState(1_000_020L))
        assertTrue(
            runCatching {
                mgr.commitRefresh(
                    FfiRefreshTicket(proceed2.sessionGeneration, proceed2.refreshEpoch),
                    FfiCloudTokensInput("acct-mig09", "stale-token", null, 3_000_000L, mgr.publicKeyThumbprint()),
                    1_000_025L,
                )
            }.exceptionOrNull() is FfiCloudAuthException.Conflict,
        )
        assertTrue(runCatching { mgr.restoreSession(1_000_030L) }.exceptionOrNull() is FfiCloudAuthException.Conflict)

        mgr.signOut()
        assertEquals(FfiCloudSessionState.SIGNED_OUT, mgr.sessionState(1_000_040L))
        assertNull(mgr.sessionMeta(1_000_040L))
    }

    @Test
    fun controllerAndPairingHostUseCloudAuthManagerDpopAndPenPairingService() = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        val bridge = FakeNativeClientBridge()
        val store = InMemorySecretStore()
        val pairing = LiveGoatCoreClientPairing(
            bridge = bridge,
            penChannel = PenChannel.RELEASE,
            secretStore = store,
            onPairingState = {},
            onHostPaired = {},
            onOpenManagedSocket = { _, _ -> },
            ioDispatcher = dispatcher,
            clockMs = { 1_700_000_000_000L },
        )
        val penHttp = LivePenHttp(
            channel = PenChannel.RELEASE,
            socketFor = { "sock-1" },
            hostFor = { null },
            identityFor = { pairing.getOrCreatePhoneIdentity() },
            execute = { _, _ -> JSONObject().put("status", 200).put("body", "{}") },
            ioDispatcher = dispatcher,
        )
        val workspaceFlow = MutableStateFlow(emptyWorkspace())

        bridge.deviceLoginStartHandler = { _, _, provider, _ ->
            JSONObject()
                .put("provider", provider)
                .put("deviceCode", "dev-code-mig09")
                .put("userCode", "MIG9-1234")
                .toString()
        }
        bridge.deviceTokenPollHandler = { _, _, _ ->
            JSONObject()
                .put("pending", false)
                .put("accountId", "acct-mig09-live")
                .put("email", "mig09@trygoat.ai")
                .put("assertionJson", """{"v":1,"sig":"ok"}""")
                .put("entitlement", "ent-mig09-token")
                .put("meshId", "mesh-mig09")
                .put("members", JSONArray())
                .toString()
        }
        val transport = object : CloudAuthHttpTransport {
            override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?) =
                CloudHttpResponse(200, """{"ok":true}""")
            override suspend fun getJson(url: String, bearerToken: String?) =
                CloudHttpResponse(200, """{}""")
        }
        val controller = LiveCloudAuthAndQrController(
            bridge = bridge,
            penChannel = PenChannel.RELEASE,
            secretStore = store,
            pairingControllerProvider = { pairing },
            penHttp = penHttp,
            workspaceFlow = workspaceFlow,
            onReconnectHost = { CoreActionResult.Accepted },
            loginBaseUrl = "https://auth.trygoat.ai",
            redirectUri = "goat2://oauth/callback",
            httpTransport = transport,
            browserLauncher = { true },
            ioDispatcher = dispatcher,
            clockMs = { 1_700_000_000_000L },
        )
        val pairingHost = LivePairingHost(
            scope = backgroundScope,
            workspaceFlow = workspaceFlow,
            pairingController = pairing,
            cloudAuth = controller,
            isConnected = { false },
            isAuthExpired = { false },
            onSelectHost = { CoreActionResult.Accepted },
            onReconnectHost = { CoreActionResult.Accepted },
            onForgetHost = { CoreActionResult.Accepted },
        )

        assertEquals(CoreActionResult.Accepted, pairingHost.beginAccountSignIn())
        val authUrl = controller.pendingAuthUrl!!
        val state = authUrl.substringAfter("state=").substringBefore("&")
        val done = controller.completeOAuthCallback("goat2://oauth/callback?state=$state&handoff=h-mig09")
        assertTrue(done is CoreValueResult.Success)
        assertEquals(CloudAccountStatus.SIGNED_IN, (done as CoreValueResult.Success).value.status)
        assertEquals(FfiCloudSessionState.AUTHENTICATED, controller.cloudAuthSessionState())
        assertTrue(controller.dpopPublicKeyThumbprint().isNotBlank())
        val dpop = controller.mintDpopProof("POST", "https://auth.trygoat.ai/v1/relay/token")
        assertEquals("POST", dpop.htm())
        assertNotEquals("", dpop.proofJwt())

        assertEquals(CoreActionResult.Accepted, pairingHost.signOutAccount())
        assertEquals(AccountSessionStatus.SIGNED_OUT, pairingHost.accountSession.value.status)
        assertEquals(FfiCloudSessionState.SIGNED_OUT, controller.cloudAuthSessionState())
    }

    @Test
    fun cGateRound1P1AndP2SecurityParityFixesFailClosed() {
        // P1 #1: SecureSecretStore putString/remove returning false must fail closed (never fail open).
        val failingStore = object : SecureSecretStore {
            private val map = ConcurrentHashMap<String, String>()
            var failPut = true
            var failRemove = false
            override fun getString(key: String): String? = map[key]
            override fun putString(key: String, value: String): Boolean {
                if (failPut) return false
                map[key] = value
                return true
            }
            override fun remove(key: String): Boolean {
                if (failRemove) return false
                return map.remove(key) != null
            }
            override fun contains(key: String): Boolean = map.containsKey(key)
        }
        val failingBridge = AndroidSecretStoreBridge(failingStore)
        assertTrue(runCatching { failingBridge.setSecret("k", "v") }.exceptionOrNull() is FfiSecretStoreError.Storage)
        val failingSigner = AndroidDpopSigner(failingStore)
        assertTrue(runCatching { failingSigner.publicKeyJwk() }.exceptionOrNull() is FfiDpopSignerError.Unavailable)

        failingStore.failPut = false
        failingBridge.setSecret("k", "v")
        failingStore.failRemove = true
        assertTrue(runCatching { failingBridge.deleteSecret("k") }.exceptionOrNull() is FfiSecretStoreError.Storage)
        // Idempotent delete when key is absent must still succeed.
        failingBridge.deleteSecret("nonexistent")

        // P2 #2: Corrupted stored DPoP key must fail closed instead of silently regenerating.
        val corruptStore = InMemorySecretStore()
        corruptStore.putString(AndroidDpopSigner.DEFAULT_DPOP_KEY_STORAGE_KEY, "not-valid-json")
        assertTrue(runCatching { AndroidDpopSigner(corruptStore).publicKeyJwk() }.exceptionOrNull() is FfiDpopSignerError.InvalidPublicKey)

        // P1 #2: commitRefresh enforces matching accountId AND bumps sessionGeneration.
        val store = InMemorySecretStore()
        val signer = AndroidDpopSigner(store)
        val secretBridge = AndroidSecretStoreBridge(store)
        val cfg = FfiCloudAuthConfig(vaultNamespace = "goat.mobile.android.p1test")
        val mgr = RustCloudAuthManagerAdapter.open(secretBridge, signer, cfg)
        val jkt = mgr.publicKeyThumbprint()
        mgr.signIn(FfiCloudTokensInput("acct-a", "tok-1", "ref-1", 2_000_000L, jkt), 1_000_000L)

        // P1 #3: Persisted vault key matches Rust TokenVault::tokens_key and includes v=1 schema.
        val expectedVaultKey = "${MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY}.${cfg.vaultNamespace}"
        val persistedRaw = store.getString(expectedVaultKey)
        assertTrue("Expected persisted vault bundle under $expectedVaultKey", !persistedRaw.isNullOrBlank())
        assertEquals(1, JSONObject(persistedRaw!!).getInt("v"))

        val p = mgr.beginRefresh(1_000_000L, force = true) as FfiRefreshStartOutcome.Proceed
        val wrongAcctErr = runCatching {
            mgr.commitRefresh(
                FfiRefreshTicket(p.sessionGeneration, p.refreshEpoch),
                FfiCloudTokensInput("acct-other", "tok-2", null, 3_000_000L, jkt),
                1_000_010L,
            )
        }.exceptionOrNull()
        assertTrue("Mismatched accountId in commitRefresh must fail with Conflict", wrongAcctErr is FfiCloudAuthException.Conflict)

        mgr.commitRefresh(
            FfiRefreshTicket(p.sessionGeneration, p.refreshEpoch),
            FfiCloudTokensInput("acct-a", "tok-2", null, 3_000_000L, jkt),
            1_000_010L,
        )
        val pAfter = mgr.beginRefresh(1_000_020L, force = true) as FfiRefreshStartOutcome.Proceed
        assertTrue("commitRefresh must bump sessionGeneration", pAfter.sessionGeneration > p.sessionGeneration)
        mgr.abortRefresh(FfiRefreshTicket(pAfter.sessionGeneration, pAfter.refreshEpoch))

        // P1 #4: Non-canonical/padded base64url JWK coordinates must fail closed.
        val paddedSigner = object : RustDpopSignerBridge {
            override fun publicKeyJwk(): FfiDpopPublicJwk {
                val real = signer.publicKeyJwk()
                return real.copy(x = real.x + "=")
            }
            override fun signEs256(signingInput: ByteArray): ByteArray = signer.signEs256(signingInput)
        }
        val paddedMgr = RustCloudAuthManagerAdapter.open(secretBridge, paddedSigner, FfiCloudAuthConfig(vaultNamespace = "goat.mobile.android.pad"))
        assertTrue(runCatching { paddedMgr.publicKeyThumbprint() }.exceptionOrNull() is FfiCloudAuthException.DpopFailed)

        // P1-1: Benign bare empty `#` and `/callback/` are accepted; non-empty `#frag` and `/callback/extra` are rejected; signed-out markRevoked keeps sessionMeta == null; goat2-native allowed.
        val validState = "0123456789abcdef01234567"
        assertEquals("h1", mgr.verifyOAuthCallback("goat2://oauth/callback?state=$validState&handoff=h1#", "goat2://oauth/callback", validState).code())
        assertEquals("h1", mgr.verifyOAuthCallback("goat2://oauth/callback/?state=$validState&handoff=h1", "goat2://oauth/callback", validState).code())
        assertTrue(
            runCatching {
                mgr.verifyOAuthCallback("goat2://oauth/callback?state=$validState&handoff=h1#token=evil", "goat2://oauth/callback", validState)
            }.exceptionOrNull() is FfiCloudAuthException.InvalidCallback,
        )
        assertTrue(
            runCatching {
                mgr.verifyOAuthCallback("goat2://oauth/callback/extra?state=$validState&handoff=h1", "goat2://oauth/callback", validState)
            }.exceptionOrNull() is FfiCloudAuthException.InvalidCallback,
        )
        assertEquals("h1", mgr.verifyOAuthCallback("goat2-native://oauth/callback?state=$validState&handoff=h1", "goat2-native://oauth/callback", validState).code())
        val signedOutMgr = RustCloudAuthManagerAdapter.open(AndroidSecretStoreBridge(InMemorySecretStore()), signer, FfiCloudAuthConfig(vaultNamespace = "goat.mobile.android.rev"))
        signedOutMgr.markRevoked()
        assertEquals(FfiCloudSessionState.REVOKED, signedOutMgr.sessionState(1_000_000L))
        assertNull(signedOutMgr.sessionMeta(1_000_000L))
    }

    @Test
    fun ownedAuthAndPairingFilesStayUnder800LinesWithZeroReflection() {
        val mainRoot = locateAndroidMainRoot()
        val ownedDirs = listOf(File(mainRoot, "core/auth"), File(mainRoot, "features/pairing"))
        val files = ownedDirs.flatMap { dir -> dir.walkTopDown().filter { it.isFile && it.extension == "kt" }.toList() }
        assertTrue("Expected owned Kotlin files", files.isNotEmpty())
        for (file in files) {
            val lines = file.readLines()
            assertTrue("${file.name} has ${lines.size} lines (>= 800)", lines.size < 800)
            val text = lines.joinToString("\n")
            assertFalse("${file.name} must not use java.lang.reflect", text.contains("java.lang.reflect"))
            assertFalse("${file.name} must not use Class.forName", text.contains("Class.forName"))
        }
    }

    private fun locateAndroidMainRoot(): File {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile"),
            File("app/src/main/java/si/goat/mobile"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile"),
        )
        return candidates.first { it.isDirectory }
    }

    private fun compactP1363ToDerForTest(raw: ByteArray): ByteArray {
        fun derInt(bytes: ByteArray): ByteArray {
            var i = 0
            while (i < bytes.size - 1 && bytes[i] == 0.toByte()) i++
            val trimmed = bytes.copyOfRange(i, bytes.size)
            val needsPad = (trimmed[0].toInt() and 0x80) != 0
            val len = trimmed.size + if (needsPad) 1 else 0
            return ByteArray(2 + len).apply {
                this[0] = 0x02; this[1] = len.toByte()
                if (needsPad) { this[2] = 0; trimmed.copyInto(this, 3) } else trimmed.copyInto(this, 2)
            }
        }
        val r = derInt(raw.copyOfRange(0, 32))
        val s = derInt(raw.copyOfRange(32, 64))
        return ByteArray(2 + r.size + s.size).apply {
            this[0] = 0x30; this[1] = (r.size + s.size).toByte()
            r.copyInto(this, 2); s.copyInto(this, 2 + r.size)
        }
    }
}
