package si.goat.mobile.core.auth

import android.content.Context
import android.content.Intent
import android.net.Uri
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.features.pairing.pairing.AccountBrowserFlow
import si.goat.mobile.features.pairing.pairing.AccountMachine
import si.goat.mobile.features.pairing.pairing.AccountPendingApproval
import si.goat.mobile.features.pairing.pairing.AccountRoomState
import si.goat.mobile.features.pairing.pairing.AccountSessionSnapshot
import si.goat.mobile.features.pairing.pairing.AccountSessionStatus
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.library.projects.ApprovalKeyBindResult
import si.goat.mobile.features.library.projects.ApproveQrPayload
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.BrowserFlowState
import si.goat.mobile.features.library.projects.CloudAccount
import si.goat.mobile.features.library.projects.CloudAccountSnapshot
import si.goat.mobile.features.library.projects.CloudAccountStatus
import si.goat.mobile.features.library.projects.CloudMachine
import si.goat.mobile.features.library.projects.CloudRoomState
import si.goat.mobile.features.library.projects.MeshApprovalRequest
import si.goat.mobile.features.library.projects.MeshInspect
import si.goat.mobile.features.library.projects.PendingMachineApproval
import si.goat.mobile.features.library.projects.PhoneApprovalContext
import si.goat.mobile.features.library.projects.QrHostOption
import si.goat.mobile.features.library.projects.QrVerification
import si.goat.mobile.features.library.projects.TempWebApprovalRequest
import si.goat.mobile.features.library.projects.WebInspect
import si.goat.mobile.features.library.projects.sanitizeAccountError
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.net.URLDecoder
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.ffi.PenPairingDialRequest
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.models.WorkspaceSnapshot

/**
 * Optional client seam allowing [si.goat.mobile.app.MainActivity] to deliver custom-scheme OAuth
 * callbacks (`goat2*://oauth/callback`) through [CutoverGatedGoatCoreClient] to [LiveGoatCoreClient].
 */
interface OAuthCallbackClient {
    suspend fun handleOAuthCallback(callbackUrl: String): CoreValueResult<CloudAccountSnapshot>
}

internal data class CloudHttpResponse(
    val status: Int,
    val body: String,
    val contentType: String = "application/json",
)

internal interface CloudAuthHttpTransport {
    suspend fun postJson(url: String, bodyJson: String, bearerToken: String? = null): CloudHttpResponse
    suspend fun getJson(url: String, bearerToken: String? = null): CloudHttpResponse
}

internal class UrlConnectionCloudAuthHttpTransport(
    private val allowLoopbackHttp: Boolean = false,
) : CloudAuthHttpTransport {
    override suspend fun postJson(url: String, bodyJson: String, bearerToken: String?): CloudHttpResponse =
        execute("POST", url, bodyJson, bearerToken)

    override suspend fun getJson(url: String, bearerToken: String?): CloudHttpResponse =
        execute("GET", url, null, bearerToken)

    private suspend fun execute(
        method: String,
        url: String,
        bodyJson: String?,
        bearerToken: String?,
    ): CloudHttpResponse = withContext(Dispatchers.IO) {
        MobileOAuthContract.validateHttpsOrLoopbackUrl(url, allowLoopbackHttp)
        val conn = (URL(url).openConnection() as HttpURLConnection).apply {
            requestMethod = method
            connectTimeout = 15_000
            readTimeout = 15_000
            instanceFollowRedirects = false
            setRequestProperty("Accept", "application/json")
            if (!bearerToken.isNullOrBlank()) {
                setRequestProperty("Authorization", "Bearer $bearerToken")
            }
            if (bodyJson != null) {
                doOutput = true
                setRequestProperty("Content-Type", "application/json")
            }
        }
        try {
            if (bodyJson != null) {
                conn.outputStream.use { it.write(bodyJson.toByteArray(Charsets.UTF_8)) }
            }
            val status = conn.responseCode
            val stream = if (status in 200..299) conn.inputStream else conn.errorStream
            val body = stream?.use { s ->
                BufferedReader(InputStreamReader(s, Charsets.UTF_8)).readText()
            }.orEmpty()
            val ct = conn.contentType.orEmpty()
            CloudHttpResponse(status = status, body = body, contentType = ct)
        } finally {
            conn.disconnect()
        }
    }
}

internal data class PkceSession(
    val codeVerifier: String,
    val codeChallenge: String,
    val codeChallengeMethod: String = "S256",
    val state: String,
)

internal sealed interface OAuthCallbackResult {
    data class Ok(val code: String, val state: String) : OAuthCallbackResult
    data class Error(val message: String) : OAuthCallbackResult
}

/**
 * Canonical mobile OAuth & PKCE contract mirroring RN `apps/mobile/src/features/cloud/mobileOAuth.ts`
 * and Rust `crates/goat2-client-core/src/cloud_auth/types.rs`.
 */
internal object MobileOAuthContract {
    const val DEFAULT_LOGIN_URL: String = "https://auth.trygoat.ai"
    const val CLOUD_TOKENS_SECRET_KEY: String = "goat.cloud.session.tokens.v1"
    const val CLOUD_META_SECRET_KEY: String = "goat.cloud.session.meta.v1"
    const val PENDING_OAUTH_FLOW_SECRET_KEY: String = "goat.cloud.oauth.pending_flow.v1"
    const val PENDING_OAUTH_FLOW_TTL_MS: Long = 15L * 60_000L
    const val OAUTH_CALLBACK_HOST: String = "oauth"
    const val OAUTH_CALLBACK_PATH: String = "/callback"
    val ALLOWED_OAUTH_SCHEMES: Set<String> = setOf("goat2", "goat2-dev", "goat2-preview")

    fun defaultRedirectUri(): String {
        val rnScheme = BuildConfig.RN_APP_SCHEME.trim().lowercase()
        val scheme = when {
            rnScheme in ALLOWED_OAUTH_SCHEMES -> rnScheme
            BuildConfig.GOAT_APP_CHANNEL.equals("dev", ignoreCase = true) ||
                BuildConfig.GOAT_APP_CHANNEL.equals("devCutover", ignoreCase = true) -> "goat2-dev"
            BuildConfig.GOAT_APP_CHANNEL.equals("preview", ignoreCase = true) -> "goat2-preview"
            else -> "goat2"
        }
        return "$scheme://$OAUTH_CALLBACK_HOST$OAUTH_CALLBACK_PATH"
    }

    fun isAllowedRedirectUri(raw: String): Boolean {
        val uri = runCatching { URI(raw) }.getOrNull() ?: return false
        val scheme = uri.scheme?.lowercase().orEmpty()
        if (scheme !in ALLOWED_OAUTH_SCHEMES) return false
        if (!uri.rawUserInfo.isNullOrEmpty() || uri.port != -1) return false
        if (uri.host?.lowercase() != OAUTH_CALLBACK_HOST) return false
        if (uri.path != OAUTH_CALLBACK_PATH) return false
        if (!uri.rawQuery.isNullOrEmpty() || !uri.rawFragment.isNullOrEmpty()) return false
        return true
    }

    /** True when [raw] targets an allowlisted GOAT OAuth callback URI (with or without query params). */
    fun isOAuthCallbackUrl(raw: String): Boolean {
        val uri = runCatching { URI(raw) }.getOrNull() ?: return false
        val scheme = uri.scheme?.lowercase().orEmpty()
        return scheme in ALLOWED_OAUTH_SCHEMES &&
            uri.rawUserInfo.isNullOrEmpty() &&
            uri.port == -1 &&
            uri.host?.lowercase() == OAUTH_CALLBACK_HOST &&
            uri.path == OAUTH_CALLBACK_PATH &&
            uri.rawFragment.isNullOrEmpty()
    }

    fun sanitizeLoginBaseUrl(raw: String?, allowLoopbackHttp: Boolean = false): String {
        val candidate = (raw ?: DEFAULT_LOGIN_URL).trim().trimEnd('/')
        validateHttpsOrLoopbackUrl(candidate, allowLoopbackHttp)
        return candidate
    }

    fun validateHttpsOrLoopbackUrl(raw: String, allowLoopbackHttp: Boolean = false) {
        val uri = runCatching { URI(raw) }.getOrNull()
            ?: throw IllegalArgumentException("Invalid login service URL.")
        val scheme = uri.scheme?.lowercase().orEmpty()
        val host = uri.host?.lowercase().orEmpty()
        val isLoopback = host == "127.0.0.1" || host == "localhost" || host == "[::1]" || host == "::1"
        if (scheme != "https" && !(allowLoopbackHttp && scheme == "http" && isLoopback)) {
            throw IllegalArgumentException("Login service must use HTTPS.")
        }
        if (!uri.rawUserInfo.isNullOrEmpty()) {
            throw IllegalArgumentException("Login service URL must not embed credentials.")
        }
    }

    fun createPkceSession(random: SecureRandom = SecureRandom()): PkceSession {
        val verifierBytes = ByteArray(32).also(random::nextBytes)
        val stateBytes = ByteArray(24).also(random::nextBytes)
        val codeVerifier = ApprovalCodec.encode(verifierBytes)
        val state = ApprovalCodec.encode(stateBytes)
        val challengeDigest = MessageDigest.getInstance("SHA-256")
            .digest(codeVerifier.toByteArray(Charsets.UTF_8))
        val codeChallenge = ApprovalCodec.encode(challengeDigest)
        return PkceSession(
            codeVerifier = codeVerifier,
            codeChallenge = codeChallenge,
            codeChallengeMethod = "S256",
            state = state,
        )
    }

    fun buildDirectPkceOAuthUrl(
        loginUrl: String?,
        provider: String,
        redirectUri: String,
        pkce: PkceSession,
        userCode: String? = null,
        allowLoopbackHttp: Boolean = false,
    ): String {
        val base = sanitizeLoginBaseUrl(loginUrl, allowLoopbackHttp)
        require(isAllowedRedirectUri(redirectUri)) {
            "Redirect URI is not in the GOAT mobile allowlist."
        }
        val cleanProvider = if (provider == "github") "github" else "google"
        val enc = { v: String -> URLEncoder.encode(v, "UTF-8") }
        val params = buildList {
            add("callback=${enc(redirectUri)}")
            add("code_challenge=${enc(pkce.codeChallenge)}")
            add("code_challenge_method=${enc(pkce.codeChallengeMethod)}")
            add("state=${enc(pkce.state)}")
            if (!userCode.isNullOrBlank()) add("code=${enc(userCode.trim())}")
            if (cleanProvider == "google") add("prompt=select_account")
        }
        return "$base/v1/oauth/$cleanProvider/start?${params.joinToString("&")}"
    }

    fun constantTimeEqual(a: String, b: String): Boolean {
        if (a.isEmpty() || b.isEmpty()) return false
        return MessageDigest.isEqual(a.toByteArray(Charsets.UTF_8), b.toByteArray(Charsets.UTF_8))
    }

    fun parseOAuthCallback(
        callbackUrl: String,
        expectedRedirectUri: String,
        expectedState: String,
    ): OAuthCallbackResult {
        if (!isAllowedRedirectUri(expectedRedirectUri) || expectedState.length < 16) {
            return OAuthCallbackResult.Error("Invalid OAuth session parameters.")
        }
        val parsed = runCatching { URI(callbackUrl) }.getOrNull()
            ?: return OAuthCallbackResult.Error("Malformed OAuth callback URL.")
        val expected = runCatching { URI(expectedRedirectUri) }.getOrNull()
            ?: return OAuthCallbackResult.Error("Invalid OAuth redirect URI.")
        if (
            !parsed.scheme.equals(expected.scheme, ignoreCase = true) ||
            !parsed.host.equals(expected.host, ignoreCase = true) ||
            parsed.path != expected.path ||
            !parsed.rawUserInfo.isNullOrEmpty() ||
            parsed.port != -1 ||
            !parsed.rawFragment.isNullOrEmpty()
        ) {
            return OAuthCallbackResult.Error("OAuth callback did not match the allowlisted app redirect URI.")
        }
        val params = parseQueryParams(parsed.rawQuery.orEmpty())
        val returnedState = params["state"].orEmpty()
        if (!constantTimeEqual(returnedState, expectedState)) {
            return OAuthCallbackResult.Error("OAuth state mismatch. Please try signing in again.")
        }
        val errParam = params["error"]
        if (!errParam.isNullOrBlank()) {
            return OAuthCallbackResult.Error(sanitizeAccountError(IllegalStateException(errParam)))
        }
        val code = (params["handoff"] ?: params["code"] ?: params["handoff_code"]).orEmpty().trim()
        if (code.isEmpty()) {
            return OAuthCallbackResult.Error("OAuth callback did not include an authorization code.")
        }
        return OAuthCallbackResult.Ok(code = code, state = returnedState)
    }

    fun isHtmlContentType(contentType: String): Boolean {
        val lower = contentType.lowercase()
        return lower.contains("text/html") || lower.contains("application/xhtml+xml")
    }

    private fun parseQueryParams(rawQuery: String): Map<String, String> {
        if (rawQuery.isBlank()) return emptyMap()
        val out = LinkedHashMap<String, String>()
        for (pair in rawQuery.split('&')) {
            if (pair.isEmpty()) continue
            val eq = pair.indexOf('=')
            val key = if (eq >= 0) pair.substring(0, eq) else pair
            val value = if (eq >= 0) pair.substring(eq + 1) else ""
            val decodedKey = runCatching { URLDecoder.decode(key, "UTF-8") }.getOrDefault(key)
            val decodedVal = runCatching { URLDecoder.decode(value, "UTF-8") }.getOrDefault(value)
            if (decodedKey.isNotEmpty()) out[decodedKey] = decodedVal
        }
        return out
    }
}

/**
 * Unified live Google Cloud Auth & QR Approval controller shared by [si.goat.mobile.features.pairing.pairing.LivePairingHost]
 * and [LiveCloudAndNewTaskCalls].
 */
internal class LiveCloudAuthAndQrController(
    private val bridge: NativeClientBridge,
    private val penChannel: PenChannel,
    private val secretStore: SecureSecretStore?,
    private val pairingControllerProvider: () -> LiveGoatCoreClientPairing,
    private val penHttp: LivePenHttp,
    private val workspaceFlow: StateFlow<WorkspaceSnapshot>,
    private val onReconnectHost: suspend (String) -> CoreActionResult,
    private val applicationContext: Context? = null,
    private val loginBaseUrl: String = MobileOAuthContract.DEFAULT_LOGIN_URL,
    private val allowLoopbackHttp: Boolean = false,
    private val redirectUri: String = MobileOAuthContract.defaultRedirectUri(),
    private val httpTransport: CloudAuthHttpTransport = UrlConnectionCloudAuthHttpTransport(allowLoopbackHttp),
    private val browserLauncher: (String) -> Boolean = { url -> launchSystemBrowser(applicationContext, url) },
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) {
    private data class PendingSignInFlow(
        val pkce: PkceSession,
        val deviceCode: String,
        val authUrl: String,
        val noiseKeyB64: String,
        val createdAtMs: Long = 0L,
    )

    private data class CloudMemberMeta(
        val nodeId: String,
        val name: String,
        val noisePub: String,
        val relays: List<String>,
        val direct: List<String>,
    )

    private val lock = Any()
    private var hydrated: Boolean = false
    private var pendingFlow: PendingSignInFlow? = null
    private var cachedMeshId: String? = null
    private var cachedEntitlement: String? = null
    private var cachedAssertionJson: String? = null
    private val memberMetaByNodeId = LinkedHashMap<String, CloudMemberMeta>()

    private val _accountSession = MutableStateFlow(AccountSessionSnapshot())
    val accountSession: StateFlow<AccountSessionSnapshot> = _accountSession.asStateFlow()

    val pendingAuthUrl: String?
        get() {
            ensureHydrated()
            return synchronized(lock) { activePendingFlowLocked()?.authUrl }
        }

    fun currentEntitlement(): String {
        ensureHydrated()
        return synchronized(lock) { cachedEntitlement.orEmpty() }
    }

    fun toCloudAccountSnapshot(snap: AccountSessionSnapshot = _accountSession.value): CloudAccountSnapshot {
        val status = when (snap.status) {
            AccountSessionStatus.SIGNED_OUT -> CloudAccountStatus.SIGNED_OUT
            AccountSessionStatus.SIGNING_IN -> CloudAccountStatus.SIGNING_IN
            AccountSessionStatus.AWAITING_APPROVAL -> CloudAccountStatus.AWAITING_APPROVAL
            AccountSessionStatus.SIGNED_IN -> CloudAccountStatus.SIGNED_IN
        }
        val account = snap.accountId?.let { acctId ->
            CloudAccount(
                accountId = acctId,
                email = snap.email,
                machines = snap.machines.map { m ->
                    CloudMachine(nodeId = m.nodeId, name = m.name, online = m.online, revoked = m.revoked)
                },
            )
        }
        val roomState = when (snap.roomState) {
            AccountRoomState.CONNECTED -> CloudRoomState.CONNECTED
            AccountRoomState.CONNECTING -> CloudRoomState.CONNECTING
            AccountRoomState.PAUSED -> CloudRoomState.PAUSED
            AccountRoomState.DISCONNECTED, AccountRoomState.ERROR -> CloudRoomState.IDLE
        }
        val pending = snap.pendingApproval?.let {
            PendingMachineApproval(nodeId = it.nodeId, machineName = it.machineName, code = it.code)
        }
        val browserFlow = when (snap.browserFlow) {
            AccountBrowserFlow.OPEN -> BrowserFlowState.WAITING
            AccountBrowserFlow.PAUSED -> BrowserFlowState.PAUSED
            AccountBrowserFlow.NONE -> null
        }
        return CloudAccountSnapshot(
            status = status,
            account = account,
            roomState = roomState,
            pendingApproval = pending,
            error = snap.error,
            browserFlow = browserFlow,
            busyMachineId = snap.busyMachineId,
        )
    }

    private fun ensureHydrated() {
        synchronized(lock) {
            if (hydrated) return
            hydrated = true
        }
        val rawMeta = runCatching { secretStore?.getString(MobileOAuthContract.CLOUD_META_SECRET_KEY) }.getOrNull()
        val rawTokens = runCatching { secretStore?.getString(MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY) }.getOrNull()
        val rawPending = runCatching { secretStore?.getString(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }.getOrNull()
        val tokenObj = rawTokens?.let { runCatching { JSONObject(it) }.getOrNull() }
        if (tokenObj != null) {
            synchronized(lock) {
                cachedEntitlement = tokenObj.optString("entitlement", "").trim().ifEmpty { null }
                cachedAssertionJson = tokenObj.optString("assertionJson", "").trim().ifEmpty { null }
            }
        }
        val restoredPending = parsePersistedPendingFlow(rawPending)
        if (restoredPending != null) {
            synchronized(lock) {
                if (pendingFlow == null) pendingFlow = restoredPending
            }
        } else if (!rawPending.isNullOrBlank()) {
            runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
        }
        val meta = rawMeta?.takeIf { it.isNotBlank() }?.let { runCatching { JSONObject(it) }.getOrNull() }
        val accountId = meta?.optString("accountId", "")?.trim().orEmpty()
        if (accountId.isEmpty()) {
            if (restoredPending != null) {
                _accountSession.update { current ->
                    if (current.status == AccountSessionStatus.SIGNED_OUT) {
                        current.copy(
                            status = AccountSessionStatus.SIGNING_IN,
                            browserFlow = AccountBrowserFlow.OPEN,
                        )
                    } else {
                        current
                    }
                }
            }
            return
        }
        val email = meta!!.optString("email", "").trim().ifEmpty { null }
        val meshId = meta.optString("meshId", "").trim().ifEmpty { null }
        val machines = parseAccountMachines(meta.optJSONArray("machines"))
        val memberMetas = parseCloudMemberMetas(meta.optJSONArray("machines"))
        synchronized(lock) {
            cachedMeshId = meshId
            memberMetaByNodeId.clear()
            memberMetas.forEach { memberMetaByNodeId[it.nodeId] = it }
        }
        _accountSession.value = AccountSessionSnapshot(
            status = if (restoredPending != null) AccountSessionStatus.SIGNING_IN else AccountSessionStatus.SIGNED_IN,
            accountId = accountId,
            email = email,
            machines = mergeOnlineWorkspaceMachines(machines),
            roomState = if (machines.any { it.online }) AccountRoomState.CONNECTED else AccountRoomState.DISCONNECTED,
            browserFlow = if (restoredPending != null) AccountBrowserFlow.OPEN else AccountBrowserFlow.NONE,
        )
    }

    private fun parsePersistedPendingFlow(raw: String?): PendingSignInFlow? {
        if (raw.isNullOrBlank()) return null
        val obj = runCatching { JSONObject(raw) }.getOrNull() ?: return null
        val createdAtMs = obj.optLong("createdAtMs", 0L)
        val now = clockMs()
        if (createdAtMs <= 0L || now - createdAtMs > MobileOAuthContract.PENDING_OAUTH_FLOW_TTL_MS || createdAtMs - now > 60_000L) {
            return null
        }
        val codeVerifier = obj.optString("codeVerifier", "").trim()
        val codeChallenge = obj.optString("codeChallenge", "").trim()
        val codeChallengeMethod = obj.optString("codeChallengeMethod", "S256").trim().ifEmpty { "S256" }
        val state = obj.optString("state", "").trim()
        val deviceCode = obj.optString("deviceCode", "").trim()
        val authUrl = obj.optString("authUrl", "").trim()
        if (codeVerifier.isEmpty() || codeChallenge.isEmpty() || state.length < 16 ||
            deviceCode.isEmpty() || authUrl.isEmpty()
        ) {
            return null
        }
        return PendingSignInFlow(
            pkce = PkceSession(
                codeVerifier = codeVerifier,
                codeChallenge = codeChallenge,
                codeChallengeMethod = codeChallengeMethod,
                state = state,
            ),
            deviceCode = deviceCode,
            authUrl = authUrl,
            // Recover phone identity Noise key lazily on callback instead of duplicating key material.
            noiseKeyB64 = "",
            createdAtMs = createdAtMs,
        )
    }

    private fun activePendingFlowLocked(): PendingSignInFlow? {
        val current = pendingFlow ?: return null
        val now = clockMs()
        if (current.createdAtMs > 0L &&
            (now - current.createdAtMs > MobileOAuthContract.PENDING_OAUTH_FLOW_TTL_MS || current.createdAtMs - now > 60_000L)
        ) {
            pendingFlow = null
            runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
            return null
        }
        return current
    }

    private fun persistPendingFlow(flow: PendingSignInFlow) {
        val payload = JSONObject()
            .put("codeVerifier", flow.pkce.codeVerifier)
            .put("codeChallenge", flow.pkce.codeChallenge)
            .put("codeChallengeMethod", flow.pkce.codeChallengeMethod)
            .put("state", flow.pkce.state)
            .put("deviceCode", flow.deviceCode)
            .put("authUrl", flow.authUrl)
            .put("createdAtMs", flow.createdAtMs)
            .toString()
        runCatching { secretStore?.putString(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY, payload) }
    }

    private fun clearPendingFlow() {
        synchronized(lock) { pendingFlow = null }
        runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
    }

    suspend fun refreshCloudAccount(): CoreValueResult<CloudAccountSnapshot> {
        ensureHydrated()
        val current = _accountSession.value
        if (current.accountId != null) {
            val merged = mergeOnlineWorkspaceMachines(current.machines)
            _accountSession.update {
                it.copy(
                    machines = merged,
                    roomState = if (merged.any { m -> m.online }) AccountRoomState.CONNECTED else AccountRoomState.DISCONNECTED,
                )
            }
        }
        return CoreValueResult.Success(toCloudAccountSnapshot())
    }

    suspend fun beginAccountSignIn(provider: String = "google"): CoreActionResult {
        ensureHydrated()
        return try {
            val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
            val pkce = MobileOAuthContract.createPkceSession()
            val identity = pairingControllerProvider().getOrCreatePhoneIdentity()
            if (identity.noiseKeyB64.isBlank()) {
                throw IllegalStateException("Phone Pen identity key is unavailable.")
            }
            val cleanProvider = if (provider == "github") "github" else "google"
            val startJson = withContext(ioDispatcher) {
                bridge.startDeviceLogin(
                    noiseKeyB64 = identity.noiseKeyB64,
                    loginUrl = base,
                    provider = cleanProvider,
                    deviceName = "GOAT Android",
                )
            }
            val parsed = JSONObject(startJson)
            val deviceCode = parsed.optString("deviceCode", "").trim()
            val userCode = parsed.optString("userCode", "").trim().ifEmpty { null }
            if (deviceCode.isEmpty() || userCode.isNullOrEmpty()) {
                throw IllegalStateException("Auth service did not return a valid device login start.")
            }
            val authUrl = MobileOAuthContract.buildDirectPkceOAuthUrl(
                loginUrl = base,
                provider = cleanProvider,
                redirectUri = redirectUri,
                pkce = pkce,
                userCode = userCode,
                allowLoopbackHttp = allowLoopbackHttp,
            )
            val flow = PendingSignInFlow(
                pkce = pkce,
                deviceCode = deviceCode,
                authUrl = authUrl,
                noiseKeyB64 = identity.noiseKeyB64,
                createdAtMs = clockMs(),
            )
            synchronized(lock) {
                pendingFlow = flow
            }
            persistPendingFlow(flow)
            val launched = browserLauncher(authUrl)
            if (!launched) {
                clearPendingFlow()
                val msg = sanitizeAccountError(IllegalStateException("ERR_NO_MATCHING_ACTIVITY"))
                _accountSession.update { it.copy(status = AccountSessionStatus.SIGNED_OUT, browserFlow = AccountBrowserFlow.NONE, error = msg) }
                return CoreActionResult.Unavailable(msg)
            }
            _accountSession.update {
                it.copy(
                    status = AccountSessionStatus.SIGNING_IN,
                    browserFlow = AccountBrowserFlow.OPEN,
                    error = null,
                )
            }
            CoreActionResult.Accepted
        } catch (t: Throwable) {
            val safe = sanitizeAccountError(t)
            _accountSession.update {
                it.copy(
                    status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT,
                    browserFlow = AccountBrowserFlow.NONE,
                    error = safe,
                )
            }
            CoreActionResult.Unavailable(safe)
        }
    }

    suspend fun continueAccountSignIn(): CoreActionResult {
        ensureHydrated()
        val existing = synchronized(lock) { activePendingFlowLocked() }
        if (existing == null) return beginAccountSignIn()
        val launched = browserLauncher(existing.authUrl)
        if (!launched) {
            val msg = sanitizeAccountError(IllegalStateException("ERR_NO_MATCHING_ACTIVITY"))
            _accountSession.update { it.copy(browserFlow = AccountBrowserFlow.PAUSED, error = msg) }
            return CoreActionResult.Unavailable(msg)
        }
        _accountSession.update {
            it.copy(
                status = AccountSessionStatus.SIGNING_IN,
                browserFlow = AccountBrowserFlow.OPEN,
                error = null,
            )
        }
        return CoreActionResult.Accepted
    }

    suspend fun completeOAuthCallback(callbackUrl: String): CoreValueResult<CloudAccountSnapshot> {
        ensureHydrated()
        val active = synchronized(lock) { activePendingFlowLocked() }
            ?: return CoreValueResult.Failure("No active sign-in session is waiting for a callback.")
        val parsedCb = MobileOAuthContract.parseOAuthCallback(callbackUrl, redirectUri, active.pkce.state)
        if (parsedCb is OAuthCallbackResult.Error) {
            _accountSession.update { it.copy(browserFlow = AccountBrowserFlow.NONE, error = parsedCb.message) }
            return CoreValueResult.Failure(parsedCb.message)
        }
        val handoffCode = (parsedCb as OAuthCallbackResult.Ok).code
        return try {
            val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
            val redeemBody = JSONObject()
                .put("deviceCode", active.deviceCode)
                .put("handoffCode", handoffCode)
                .put("codeVerifier", active.pkce.codeVerifier)
                .toString()
            val redeemResp = httpTransport.postJson("$base/v1/device/complete-handoff", redeemBody)
            if (MobileOAuthContract.isHtmlContentType(redeemResp.contentType)) {
                throw IllegalStateException("Received an HTML page instead of the GOAT auth service.")
            }
            if (redeemResp.status !in 200..299) {
                val safe = extractSafeError(redeemResp.body, "Sign-in handoff failed (${redeemResp.status}).")
                if (safe.contains(active.deviceCode) || safe.contains(handoffCode) || safe.contains(active.pkce.codeVerifier)) {
                    throw IllegalStateException("Sign-in handoff was rejected by the auth service.")
                }
                throw IllegalStateException(safe)
            }
            // Poll via Rust PenPairingService.poll_device_token (Ed25519 PollMessage proof +
            // full cryptographic Assertion::verify + issuer/key/account checks).
            val pollNoiseKeyB64 = active.noiseKeyB64.ifBlank {
                pairingControllerProvider().getOrCreatePhoneIdentity().noiseKeyB64
            }
            if (pollNoiseKeyB64.isBlank()) {
                throw IllegalStateException("Phone Pen identity key is unavailable.")
            }
            val pollJson = withContext(ioDispatcher) {
                bridge.pollDeviceToken(
                    noiseKeyB64 = pollNoiseKeyB64,
                    loginUrl = base,
                    deviceCode = active.deviceCode,
                )
            }
            val tokenJson = JSONObject(pollJson)
            if (tokenJson.optBoolean("pending", false)) {
                val slowDown = tokenJson.optBoolean("slowDown", false)
                val msg = if (slowDown) {
                    "Sign-in is still pending confirmation. Wait a moment and try again."
                } else {
                    "Sign-in is still waiting for authorization to finish."
                }
                _accountSession.update { it.copy(browserFlow = AccountBrowserFlow.PAUSED, error = msg) }
                return CoreValueResult.Failure(msg)
            }
            val accountId = tokenJson.optString("accountId", "").trim()
            val assertionJson = tokenJson.optString("assertionJson", "").trim()
            if (accountId.isEmpty() || assertionJson.isEmpty()) {
                throw IllegalStateException("Sign-in response did not contain a valid verified assertion.")
            }
            val email = tokenJson.optString("email", "").trim().ifEmpty { null }
            val meshId = tokenJson.optString("meshId", "").trim().ifEmpty { null }
            val entitlement = tokenJson.optString("entitlement", "").trim().ifEmpty { null }
            val membersArr = tokenJson.optJSONArray("members") ?: tokenJson.optJSONArray("machines")
            val memberMetas = parseCloudMemberMetas(membersArr)
            val machines = mergeOnlineWorkspaceMachines(parseAccountMachines(membersArr))
            synchronized(lock) {
                pendingFlow = null
                cachedMeshId = meshId
                cachedEntitlement = entitlement
                cachedAssertionJson = assertionJson
                memberMetaByNodeId.clear()
                memberMetas.forEach { memberMetaByNodeId[it.nodeId] = it }
            }
            runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
            secretStore?.putString(
                MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY,
                JSONObject().apply {
                    put("accountId", accountId)
                    put("assertionJson", assertionJson)
                    entitlement?.let { put("entitlement", it) }
                    put("updatedAtMs", clockMs())
                }.toString(),
            )
            _accountSession.value = AccountSessionSnapshot(
                status = AccountSessionStatus.SIGNED_IN,
                accountId = accountId,
                email = email,
                machines = machines,
                roomState = if (machines.any { it.online }) AccountRoomState.CONNECTED else AccountRoomState.DISCONNECTED,
                pendingApproval = null,
                browserFlow = AccountBrowserFlow.NONE,
                busyMachineId = null,
                error = null,
            )
            persistMetaLocked()
            CoreValueResult.Success(toCloudAccountSnapshot())
        } catch (t: Throwable) {
            val safe = sanitizeAccountError(t)
            clearPendingFlow()
            _accountSession.update {
                it.copy(
                    status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT,
                    browserFlow = AccountBrowserFlow.NONE,
                    error = safe,
                )
            }
            CoreValueResult.Failure(safe)
        }
    }

    fun cancelAccountSignIn(): CoreActionResult {
        clearPendingFlow()
        _accountSession.update { current ->
            current.copy(
                status = if (current.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT,
                browserFlow = AccountBrowserFlow.NONE,
                busyMachineId = null,
                error = null,
            )
        }
        return CoreActionResult.Accepted
    }

    suspend fun connectAccountMachine(nodeId: String): CoreActionResult {
        ensureHydrated()
        val trimmed = nodeId.trim()
        if (trimmed.isEmpty()) return CoreActionResult.Rejected("Missing machine node id.")
        val paired = pairingControllerProvider().allHosts().firstOrNull {
            it.nodeId == trimmed || it.environmentId == trimmed
        }
        if (paired != null) {
            return onReconnectHost(paired.environmentId)
        }
        val current = _accountSession.value
        if (current.accountId == null) {
            return CoreActionResult.Unavailable("Sign in to GOAT Cloud before connecting an account machine.")
        }
        val assertionJson = synchronized(lock) { cachedAssertionJson }.orEmpty()
        if (assertionJson.isBlank()) {
            return CoreActionResult.Unavailable("Sign in to GOAT Cloud again to refresh your account assertion.")
        }
        val memberMeta = synchronized(lock) { memberMetaByNodeId[trimmed] }
            ?: return CoreActionResult.Unavailable("Machine connection details are not available yet. Refresh account machines.")
        if (memberMeta.noisePub.isBlank()) {
            return CoreActionResult.Unavailable("Machine public key is missing; pair by QR code instead.")
        }
        val machineName = current.machines.firstOrNull { it.nodeId == trimmed }?.name ?: memberMeta.name
        _accountSession.update { it.copy(busyMachineId = trimmed, error = null) }
        return try {
            val identity = pairingControllerProvider().getOrCreatePhoneIdentity()
            val relays = memberMeta.relays.ifEmpty {
                runCatching { bridge.compiledRelays() }.getOrDefault(penChannel.compiledDefaultRelays())
            }
            val admitJson = withContext(ioDispatcher) {
                bridge.requestAccountPhoneAdmit(
                    dial = PenPairingDialRequest(
                        nodeId = memberMeta.nodeId,
                        remoteNoisePubB64 = memberMeta.noisePub,
                        localNoiseKeyB64 = identity.noiseKeyB64,
                        relays = relays,
                        direct = memberMeta.direct,
                        service = LiveGoatCoreClientPairing.PEN_SERVICE_NAME,
                        timeoutMs = 30_000L,
                    ),
                    assertionJson = assertionJson,
                    deviceName = "GOAT Android",
                    platform = "android",
                )
            }
            val parsed = JSONObject(admitJson)
            val requestId = parsed.optString("requestId", "").trim()
            val code = parsed.optString("code", "").trim()
            val resolvedName = parsed.optString("machineName", "").trim().ifEmpty { machineName }
            val admitted = parsed.optBoolean("admitted", false)
            if (admitted) {
                _accountSession.update {
                    it.copy(
                        status = AccountSessionStatus.SIGNED_IN,
                        pendingApproval = null,
                        busyMachineId = null,
                        error = null,
                    )
                }
            } else {
                val compactCode = code.filter { it in '0'..'9' }
                if (requestId.isEmpty() || compactCode.length != 6) {
                    throw IllegalStateException("Machine did not return a valid 6-digit approval code.")
                }
                _accountSession.update {
                    it.copy(
                        status = AccountSessionStatus.AWAITING_APPROVAL,
                        pendingApproval = AccountPendingApproval(
                            requestId = requestId,
                            nodeId = trimmed,
                            machineName = resolvedName,
                            code = compactCode,
                        ),
                        busyMachineId = null,
                        error = null,
                    )
                }
            }
            CoreActionResult.Accepted
        } catch (t: Throwable) {
            val safe = sanitizeAccountError(t)
            _accountSession.update { it.copy(busyMachineId = null, error = safe) }
            CoreActionResult.Unavailable(safe)
        }
    }

    suspend fun signOutAccount(): CoreActionResult {
        synchronized(lock) {
            pendingFlow = null
            cachedMeshId = null
            cachedEntitlement = null
            cachedAssertionJson = null
            memberMetaByNodeId.clear()
            hydrated = true
        }
        runCatching { secretStore?.remove(MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY) }
        runCatching { secretStore?.remove(MobileOAuthContract.CLOUD_META_SECRET_KEY) }
        runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
        _accountSession.value = AccountSessionSnapshot()
        return CoreActionResult.Accepted
    }

    // ---- Real QR Approval (1:1 with RN apps/mobile/src/features/qr-approval/qrApprovalClient.ts) ----

    suspend fun inspectMeshJoinQr(payload: ApproveQrPayload.MeshJoin): CoreValueResult<MeshInspect> {
        ensureHydrated()
        val host = resolveHostForNode(payload.approverNodeId)
            ?: return CoreValueResult.Failure("Approver computer '${payload.approverNodeId}' is not paired.", isUnavailable = true)
        val accountId = _accountSession.value.accountId?.trim()?.ifEmpty { null }
            ?: (resolvePhoneApprovalContext(payload.approverNodeId) as? CoreValueResult.Success)
                ?.value?.accountId?.trim()?.ifEmpty { null }
            ?: return CoreValueResult.Failure(
                "Account identity is unavailable for '${host.label}'. Sign in or check host account status.",
                isUnavailable = true,
            )
        val body = JSONObject().apply {
            put("requestId", payload.requestId)
            put("challenge", payload.joinChallenge)
            put("devicePubKeyHash", payload.pubKeyHash)
            put("targetMeshId", payload.meshId)
            put("accountId", accountId)
        }.toString().toByteArray(Charsets.UTF_8)
        return try {
            val (status, raw) = penHttp.post(host.environmentId, "/api/account/qr/mesh-join/inspect", "application/json", body)
            if (status !in 200..299) {
                return CoreValueResult.Failure(extractSafeError(raw, "Mesh join inspect failed ($status)."))
            }
            val rec = JSONObject(raw)
            val newDeviceSignPub = rec.optString("newDeviceSignPub", "").trim()
            val newDeviceNoisePub = rec.optString("newDeviceNoisePub", "").trim()
            val hostFingerprint = rec.optString("hostFingerprint", "").trim()
            if (newDeviceSignPub.isEmpty() || newDeviceNoisePub.isEmpty() || hostFingerprint.isEmpty()) {
                return CoreValueResult.Failure("Host returned incomplete device keys or fingerprint.")
            }
            if (!QrVerification.pubKeyHashMatches(newDeviceSignPub, newDeviceNoisePub, payload.pubKeyHash)) {
                return CoreValueResult.Failure(QrVerification.userMessage("pubkey_hash_mismatch", null))
            }
            val expiresAtMs = rec.optLong("qrExpiresAtMs", 0L).takeIf { it > 0L }
                ?: rec.optLong("expiresAtMs", 0L).takeIf { it > 0L }
                ?: (payload.expSec * 1000L)
            CoreValueResult.Success(
                MeshInspect(
                    deviceName = rec.optString("deviceName", "New device").trim().ifEmpty { "New device" },
                    os = rec.optString("os", "").trim().ifEmpty { null },
                    observedIp = rec.optString("observedIp", "").trim().ifEmpty { null },
                    region = rec.optString("region", "").trim().ifEmpty { null },
                    email = rec.optString("email", "").trim().ifEmpty { null },
                    hostFingerprint = hostFingerprint,
                    qrExpiresAtMs = expiresAtMs,
                    requestId = rec.optString("requestId", payload.requestId).trim().ifEmpty { payload.requestId },
                    meshId = rec.optString("meshId", payload.meshId).trim().ifEmpty { payload.meshId },
                    accountId = rec.optString("accountId", accountId).trim(),
                    approverNodeId = rec.optString("approverNodeId", payload.approverNodeId).trim().ifEmpty { payload.approverNodeId },
                    devicePubKeyHash = rec.optString("devicePubKeyHash", payload.pubKeyHash).trim().ifEmpty { payload.pubKeyHash },
                    newDeviceSignPub = newDeviceSignPub,
                    newDeviceNoisePub = newDeviceNoisePub,
                ),
            )
        } catch (t: Throwable) {
            CoreValueResult.Failure(sanitizeAccountError(t), isUnavailable = true)
        }
    }

    suspend fun approveMeshJoinQr(nodeId: String, body: MeshApprovalRequest): CoreActionResult {
        val host = resolveHostForNode(nodeId)
            ?: return CoreActionResult.Unavailable("Approver computer '$nodeId' is not paired.")
        val json = JSONObject()
            .put("requestId", body.requestId)
            .put("challenge", body.challenge)
            .put("verifyCode", body.verifyCode)
            .put("devicePubKeyHash", body.devicePubKeyHash)
            .put("signature", body.signature)
            .put("approvedAtMs", body.approvedAtMs)
            .toString()
            .toByteArray(Charsets.UTF_8)
        return try {
            val (status, raw) = penHttp.post(host.environmentId, "/api/account/qr/mesh-join/approve", "application/json", json)
            if (status in 200..299) {
                CoreActionResult.Accepted
            } else {
                CoreActionResult.Rejected(extractQrError(raw, "Mesh join approval failed ($status)."))
            }
        } catch (t: Throwable) {
            CoreActionResult.Unavailable(sanitizeAccountError(t))
        }
    }

    suspend fun requestApprovalKeyBinding(
        nodeId: String,
        body: BindApprovalKeyRequest,
    ): CoreValueResult<ApprovalKeyBindResult> {
        val host = resolveHostForNode(nodeId)
            ?: return CoreValueResult.Failure("Computer '$nodeId' is not paired.", isUnavailable = true)
        val json = JSONObject()
            .put("meshId", body.meshId)
            .put("pairingGen", body.pairingGen)
            .put("signPub", body.signPub)
            .put("proof", body.proof)
            .toString()
            .toByteArray(Charsets.UTF_8)
        return try {
            val (status, raw) = penHttp.post(host.environmentId, "/api/account/phone/bind-sign-key", "application/json", json)
            if (status !in 200..299) {
                return CoreValueResult.Failure(extractQrError(raw, "Approval key binding failed ($status)."))
            }
            val rec = JSONObject(raw)
            val state = rec.optString("state", "").trim()
            CoreValueResult.Success(ApprovalKeyBindResult(alreadyBoundSameKey = state == "already_bound_same_key"))
        } catch (t: Throwable) {
            CoreValueResult.Failure(sanitizeAccountError(t), isUnavailable = true)
        }
    }

    suspend fun resolvePhoneApprovalContext(nodeId: String): CoreValueResult<PhoneApprovalContext> {
        ensureHydrated()
        val host = resolveHostForNode(nodeId)
            ?: return CoreValueResult.Failure("Phone approval identity is not bound for '$nodeId'.", isUnavailable = true)
        val identity = runCatching { pairingControllerProvider().phoneIdentityFor(host) }.getOrNull()
            ?: return CoreValueResult.Failure("Phone key is unavailable for '${host.label}'.", isUnavailable = true)

        // P0-20: Query GET /api/account/room-key first (returns top-level accountId + meshId),
        // then fall back to GET /api/account/status reading nested account.accountId and meshJoin.meshId.
        val roomKeyPair = runCatching { penHttp.get(host.environmentId, "/api/account/room-key") }.getOrNull()
        val roomKeyObj = roomKeyPair?.takeIf { it.first in 200..299 }?.second?.let { runCatching { JSONObject(it) }.getOrNull() }
        var accountId = roomKeyObj?.optString("accountId", "")?.trim()?.ifEmpty { null }
        var meshId = roomKeyObj?.optString("meshId", "")?.trim()?.ifEmpty { null }

        var statusObj: JSONObject? = null
        if (accountId == null || meshId == null) {
            val statusPair = runCatching { penHttp.get(host.environmentId, "/api/account/status") }.getOrNull()
            statusObj = statusPair?.takeIf { it.first in 200..299 }?.second?.let { runCatching { JSONObject(it) }.getOrNull() }
            if (accountId == null) {
                accountId = statusObj?.optJSONObject("account")?.optString("accountId", "")?.trim()?.ifEmpty { null }
                    ?: statusObj?.optString("accountId", "")?.trim()?.ifEmpty { null }
            }
            if (meshId == null) {
                meshId = statusObj?.optJSONObject("meshJoin")?.optString("meshId", "")?.trim()?.ifEmpty { null }
                    ?: statusObj?.optString("meshId", "")?.trim()?.ifEmpty { null }
            }
        }

        val resolvedAccountId = accountId
            ?: _accountSession.value.accountId?.trim()?.ifEmpty { null }
            ?: ""
        val resolvedMeshId = meshId
            ?: synchronized(lock) { cachedMeshId }
            ?: ""
        if (resolvedMeshId.isNotEmpty()) {
            synchronized(lock) { cachedMeshId = resolvedMeshId }
        }
        val phoneId = statusObj?.optString("phoneId", "")?.trim()?.ifEmpty { null }
            ?: host.deviceId.trim()
        val noisePub = identity.noisePubB64.trim()
        if (resolvedAccountId.isEmpty() || resolvedMeshId.isEmpty() || phoneId.isEmpty() || noisePub.isEmpty()) {
            return CoreValueResult.Failure(
                "Phone approval context is incomplete for '${host.label}'.",
                isUnavailable = true,
            )
        }
        return CoreValueResult.Success(
            PhoneApprovalContext(
                accountId = resolvedAccountId,
                meshId = resolvedMeshId,
                phoneId = phoneId,
                noisePub = noisePub,
            ),
        )
    }

    suspend fun inspectTempWebQr(payload: ApproveQrPayload.TempWeb): CoreValueResult<WebInspect> {
        return try {
            val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
            val req = JSONObject()
                .put("qrSessionId", payload.session)
                .put("nonce", payload.nonce)
                .put("webPubKeyHash", payload.pubKeyHash)
                .toString()
            val resp = httpTransport.postJson("$base/v1/web/qr/inspect", req)
            if (MobileOAuthContract.isHtmlContentType(resp.contentType)) {
                return CoreValueResult.Failure("Received an HTML page instead of the temporary web QR broker.")
            }
            if (resp.status !in 200..299) {
                return CoreValueResult.Failure(extractQrError(resp.body, "Temporary web QR inspect failed (${resp.status})."))
            }
            val rec = JSONObject(resp.body)
            val origin = rec.optString("origin", payload.origin).trim()
            if (origin != payload.origin) {
                return CoreValueResult.Failure(QrVerification.userMessage("origin_not_allowed", null))
            }
            val webSignPub = rec.optString("webSignPub", "").trim()
            val webNoisePub = rec.optString("webNoisePub", "").trim()
            val webPubKeyHash = rec.optString("webPubKeyHash", payload.pubKeyHash).trim()
            if (webSignPub.isEmpty() || webNoisePub.isEmpty() || webPubKeyHash != payload.pubKeyHash ||
                !QrVerification.pubKeyHashMatches(webSignPub, webNoisePub, payload.pubKeyHash)
            ) {
                return CoreValueResult.Failure(QrVerification.userMessage("pubkey_hash_mismatch", null))
            }
            val computers = pairingControllerProvider().allHosts().map { h ->
                QrHostOption(environmentId = h.environmentId, label = h.label, nodeId = h.nodeId)
            }
            val expiresAtMs = rec.optLong("expiresAtMs", 0L).takeIf { it > 0L } ?: (payload.expSec * 1000L)
            CoreValueResult.Success(
                WebInspect(
                    origin = origin,
                    browserLabel = rec.optString("browserLabel", "").trim().ifEmpty { null },
                    ipRegion = rec.optString("ipRegion", "").trim().ifEmpty { null },
                    computers = computers,
                    expiresAtMs = expiresAtMs,
                    qrSessionId = rec.optString("qrSessionId", payload.session).trim().ifEmpty { payload.session },
                    webSignPub = webSignPub,
                    webNoisePub = webNoisePub,
                    webPubKeyHash = webPubKeyHash,
                ),
            )
        } catch (t: Throwable) {
            CoreValueResult.Failure(sanitizeAccountError(t), isUnavailable = true)
        }
    }

    suspend fun approveTempWebQr(body: TempWebApprovalRequest): CoreActionResult {
        return try {
            val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
            val g = body.grant
            val grantJson = JSONObject().apply {
                put("v", g.v)
                put("scope", g.scope)
                put("grantId", g.grantId)
                put("accountId", g.accountId)
                put("meshId", g.meshId)
                put("targetNodeId", g.targetNodeId)
                put("sessionId", g.sessionId)
                put("nonce", g.nonce)
                put("origin", g.origin)
                put("webSignPub", g.webSignPub)
                put("webNoisePub", g.webNoisePub)
                put("issuedAtMs", g.issuedAtMs)
                put("expiresAtMs", g.expiresAtMs)
                put("idleTimeoutMs", g.idleTimeoutMs)
                put("approverPhoneId", g.approverPhoneId)
                put("approverSignPub", g.approverSignPub)
                g.browserLabel?.let { put("browserLabel", it) }
                g.ipRegion?.let { put("ipRegion", it) }
                g.sig?.let { put("sig", it) }
            }
            val payload = JSONObject()
                .put("qrSessionId", body.qrSessionId)
                .put("nonce", body.nonce)
                .put("numberMatch", body.numberMatch)
                .put("grant", grantJson)
                .toString()
            val resp = httpTransport.postJson("$base/v1/web/qr/approve", payload)
            if (MobileOAuthContract.isHtmlContentType(resp.contentType)) {
                return CoreActionResult.Unavailable("Received an HTML page instead of the temporary web QR broker.")
            }
            if (resp.status in 200..299) {
                CoreActionResult.Accepted
            } else {
                CoreActionResult.Rejected(extractQrError(resp.body, "Temporary web login approval failed (${resp.status})."))
            }
        } catch (t: Throwable) {
            CoreActionResult.Unavailable(sanitizeAccountError(t))
        }
    }

    private fun resolveHostForNode(nodeOrEnvId: String): PersistedPairedHost? {
        val trimmed = nodeOrEnvId.trim()
        if (trimmed.isEmpty()) return null
        val hosts = pairingControllerProvider().allHosts()
        return hosts.firstOrNull { it.environmentId == trimmed || it.nodeId == trimmed }
    }

    private fun mergeOnlineWorkspaceMachines(existing: List<AccountMachine>): List<AccountMachine> {
        val onlineIds = workspaceFlow.value.hosts.filter { it.isOnline }.mapTo(HashSet()) { it.id }
        return existing.map { m -> if (m.nodeId in onlineIds) m.copy(online = true) else m }
    }

    private fun parseAccountMachines(arr: JSONArray?): List<AccountMachine> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val nodeId = obj.optString("nodeId", "").trim()
                if (nodeId.isEmpty()) continue
                add(
                    AccountMachine(
                        nodeId = nodeId,
                        name = obj.optString("name", nodeId).trim().ifEmpty { nodeId },
                        online = obj.optBoolean("online", false),
                        revoked = obj.optBoolean("revoked", obj.has("revokedAt") && !obj.isNull("revokedAt")),
                    ),
                )
            }
        }
    }

    private fun parseCloudMemberMetas(arr: JSONArray?): List<CloudMemberMeta> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val nodeId = obj.optString("nodeId", "").trim()
                if (nodeId.isEmpty()) continue
                add(
                    CloudMemberMeta(
                        nodeId = nodeId,
                        name = obj.optString("name", nodeId).trim().ifEmpty { nodeId },
                        noisePub = obj.optString("noisePub", "").trim(),
                        relays = LiveGoatCoreClientProjections.parseStringList(obj.optJSONArray("relays")),
                        direct = LiveGoatCoreClientProjections.parseStringList(obj.optJSONArray("direct")),
                    ),
                )
            }
        }
    }

    private fun persistMetaLocked() {
        val snap = _accountSession.value
        val accountId = snap.accountId ?: return
        val (meshId, memberCopy) = synchronized(lock) { cachedMeshId to memberMetaByNodeId.toMap() }
        val machinesArr = JSONArray().apply {
            for (m in snap.machines) {
                val extra = memberCopy[m.nodeId]
                put(
                    JSONObject().apply {
                        put("nodeId", m.nodeId)
                        put("name", m.name)
                        put("online", m.online)
                        put("revoked", m.revoked)
                        extra?.noisePub?.takeIf { it.isNotBlank() }?.let { put("noisePub", it) }
                        if (!extra?.relays.isNullOrEmpty()) put("relays", JSONArray(extra!!.relays))
                        if (!extra?.direct.isNullOrEmpty()) put("direct", JSONArray(extra!!.direct))
                    },
                )
            }
        }
        val meta = JSONObject().apply {
            put("accountId", accountId)
            snap.email?.let { put("email", it) }
            meshId?.let { put("meshId", it) }
            put("machines", machinesArr)
        }
        runCatching { secretStore?.putString(MobileOAuthContract.CLOUD_META_SECRET_KEY, meta.toString()) }
    }

    private fun extractSafeError(rawBody: String, fallback: String): String {
        val rec = runCatching { JSONObject(rawBody) }.getOrNull()
        val raw = rec?.optString("message", "")?.trim()?.ifEmpty {
            rec.optString("error", "").trim()
        }.orEmpty()
        return sanitizeAccountError(IllegalStateException(raw.ifEmpty { fallback }))
    }

    private fun extractQrError(rawBody: String, fallback: String): String {
        val rec = runCatching { JSONObject(rawBody) }.getOrNull()
        val code = rec?.optString("error", "")?.trim()?.ifEmpty { null }
        val msg = rec?.optString("message", "")?.trim()?.ifEmpty { null }
        return QrVerification.userMessage(code, msg ?: fallback)
    }

    companion object {
        private fun launchSystemBrowser(context: Context?, url: String): Boolean {
            if (context == null) return false
            return runCatching {
                val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url))
                    .addCategory(Intent.CATEGORY_BROWSABLE)
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                context.startActivity(intent)
                true
            }.getOrDefault(false)
        }
    }
}
