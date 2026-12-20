package si.goat.mobile.core

import android.content.Context
import android.content.Intent
import android.net.Uri
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.pairing.AccountBrowserFlow
import si.goat.mobile.core.pairing.AccountMachine
import si.goat.mobile.core.pairing.AccountPendingApproval
import si.goat.mobile.core.pairing.AccountRoomState
import si.goat.mobile.core.pairing.AccountSessionSnapshot
import si.goat.mobile.core.pairing.AccountSessionStatus
import si.goat.mobile.cutover.SecureSecretStore
import si.goat.mobile.features.cloudprojects.ApprovalCodec
import si.goat.mobile.features.cloudprojects.ApprovalKeyBindResult
import si.goat.mobile.features.cloudprojects.ApproveQrPayload
import si.goat.mobile.features.cloudprojects.BindApprovalKeyRequest
import si.goat.mobile.features.cloudprojects.BrowserFlowState
import si.goat.mobile.features.cloudprojects.CloudAccount
import si.goat.mobile.features.cloudprojects.CloudAccountSnapshot
import si.goat.mobile.features.cloudprojects.CloudAccountStatus
import si.goat.mobile.features.cloudprojects.CloudMachine
import si.goat.mobile.features.cloudprojects.CloudRoomState
import si.goat.mobile.features.cloudprojects.MeshApprovalRequest
import si.goat.mobile.features.cloudprojects.MeshInspect
import si.goat.mobile.features.cloudprojects.PendingMachineApproval
import si.goat.mobile.features.cloudprojects.PhoneApprovalContext
import si.goat.mobile.features.cloudprojects.QrHostOption
import si.goat.mobile.features.cloudprojects.QrVerification
import si.goat.mobile.features.cloudprojects.TempWebApprovalRequest
import si.goat.mobile.features.cloudprojects.WebInspect
import si.goat.mobile.features.cloudprojects.sanitizeAccountError
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.HttpURLConnection
import java.net.URI
import java.net.URL
import java.net.URLDecoder
import java.net.URLEncoder
import java.security.MessageDigest
import java.security.SecureRandom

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
    const val OAUTH_CALLBACK_HOST: String = "oauth"
    const val OAUTH_CALLBACK_PATH: String = "/callback"
    val ALLOWED_OAUTH_SCHEMES: Set<String> = setOf("goat2", "goat2-dev", "goat2-preview")

    fun defaultRedirectUri(): String {
        val scheme = when {
            BuildConfig.APPLICATION_ID.endsWith(".dev") -> "goat2-dev"
            BuildConfig.APPLICATION_ID.contains("preview") -> "goat2-preview"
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
 * Unified live Google Cloud Auth & QR Approval controller shared by [si.goat.mobile.core.pairing.LivePairingHost]
 * and [LiveCloudAndNewTaskCalls].
 */
internal class LiveCloudAuthAndQrController(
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
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) {
    private data class PendingSignInFlow(
        val pkce: PkceSession,
        val deviceCode: String,
        val authUrl: String,
    )

    private val lock = Any()
    private var hydrated: Boolean = false
    private var pendingFlow: PendingSignInFlow? = null
    private var cachedMeshId: String? = null
    private var cachedEntitlement: String? = null

    private val _accountSession = MutableStateFlow(AccountSessionSnapshot())
    val accountSession: StateFlow<AccountSessionSnapshot> = _accountSession.asStateFlow()

    val pendingAuthUrl: String?
        get() = synchronized(lock) { pendingFlow?.authUrl }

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
        if (rawMeta.isNullOrBlank()) return
        val meta = runCatching { JSONObject(rawMeta) }.getOrNull() ?: return
        val accountId = meta.optString("accountId", "").trim()
        if (accountId.isEmpty()) return
        val email = meta.optString("email", "").trim().ifEmpty { null }
        val meshId = meta.optString("meshId", "").trim().ifEmpty { null }
        val machines = parseAccountMachines(meta.optJSONArray("machines"))
        val tokenObj = rawTokens?.let { runCatching { JSONObject(it) }.getOrNull() }
        synchronized(lock) {
            cachedMeshId = meshId
            cachedEntitlement = tokenObj?.optString("entitlement", "")?.trim()?.ifEmpty { null }
        }
        _accountSession.value = AccountSessionSnapshot(
            status = AccountSessionStatus.SIGNED_IN,
            accountId = accountId,
            email = email,
            machines = mergeOnlineWorkspaceMachines(machines),
            roomState = if (machines.any { it.online }) AccountRoomState.CONNECTED else AccountRoomState.DISCONNECTED,
        )
    }

    suspend fun refreshCloudAccount(): CoreValueResult<CloudAccountSnapshot> {
        ensureHydrated()
        val current = _accountSession.value
        val entitlement = synchronized(lock) { cachedEntitlement }
        if (current.accountId != null && !entitlement.isNullOrBlank()) {
            runCatching {
                val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
                val resp = httpTransport.getJson("$base/v1/account/machines", bearerToken = entitlement)
                if (resp.status in 200..299 && !MobileOAuthContract.isHtmlContentType(resp.contentType)) {
                    val obj = JSONObject(resp.body)
                    val machines = parseAccountMachines(obj.optJSONArray("machines") ?: obj.optJSONArray("members"))
                    val merged = mergeOnlineWorkspaceMachines(machines)
                    _accountSession.update {
                        it.copy(
                            machines = merged,
                            roomState = if (merged.any { m -> m.online }) AccountRoomState.CONNECTED else AccountRoomState.DISCONNECTED,
                            error = null,
                        )
                    }
                    persistMetaLocked()
                }
            }
        } else if (current.accountId != null) {
            _accountSession.update { it.copy(machines = mergeOnlineWorkspaceMachines(it.machines)) }
        }
        return CoreValueResult.Success(toCloudAccountSnapshot())
    }

    suspend fun beginAccountSignIn(provider: String = "google"): CoreActionResult {
        ensureHydrated()
        return try {
            val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
            val pkce = MobileOAuthContract.createPkceSession()
            val identity = runCatching { pairingControllerProvider().getOrCreatePhoneIdentity() }.getOrNull()
            val startReq = JSONObject().apply {
                put("provider", if (provider == "github") "github" else "google")
                put("deviceName", "GOAT Android")
                put("platform", "android")
                identity?.noisePubB64?.takeIf { it.isNotBlank() }?.let { put("noisePub", it) }
                identity?.signPubB64?.takeIf { it.isNotBlank() }?.let { put("signPub", it) }
            }
            val startResp = httpTransport.postJson("$base/v1/device/start", startReq.toString())
            if (MobileOAuthContract.isHtmlContentType(startResp.contentType)) {
                throw IllegalStateException("Received an HTML page instead of the GOAT auth service.")
            }
            if (startResp.status !in 200..299) {
                val msg = extractSafeError(startResp.body, "Sign-in could not be started (${startResp.status}).")
                throw IllegalStateException(msg)
            }
            val parsed = JSONObject(startResp.body)
            val deviceCode = parsed.optString("deviceCode", "").trim()
            val userCode = parsed.optString("userCode", "").trim().ifEmpty { null }
            if (deviceCode.isEmpty()) {
                throw IllegalStateException("Auth service did not return a device login code.")
            }
            val authUrl = MobileOAuthContract.buildDirectPkceOAuthUrl(
                loginUrl = base,
                provider = provider,
                redirectUri = redirectUri,
                pkce = pkce,
                userCode = userCode,
                allowLoopbackHttp = allowLoopbackHttp,
            )
            synchronized(lock) {
                pendingFlow = PendingSignInFlow(pkce = pkce, deviceCode = deviceCode, authUrl = authUrl)
            }
            val launched = browserLauncher(authUrl)
            if (!launched) {
                synchronized(lock) { pendingFlow = null }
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
        val existing = synchronized(lock) { pendingFlow }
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
        val active = synchronized(lock) { pendingFlow }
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
                throw IllegalStateException(safe)
            }
            val tokenResp = httpTransport.postJson(
                "$base/v1/device/token",
                JSONObject().put("deviceCode", active.deviceCode).toString(),
            )
            if (MobileOAuthContract.isHtmlContentType(tokenResp.contentType)) {
                throw IllegalStateException("Received an HTML page instead of the GOAT auth service.")
            }
            if (tokenResp.status !in 200..299) {
                val safe = extractSafeError(tokenResp.body, "Sign-in token exchange failed (${tokenResp.status}).")
                throw IllegalStateException(safe)
            }
            val tokenJson = JSONObject(tokenResp.body)
            val accountId = tokenJson.optString("accountId", "").trim()
            val assertionJson = tokenJson.optString("assertionJson", "").trim()
            if (accountId.isEmpty() || assertionJson.isEmpty()) {
                throw IllegalStateException("Sign-in response did not contain a valid verified assertion.")
            }
            val email = tokenJson.optString("email", "").trim().ifEmpty { null }
            val meshId = tokenJson.optString("meshId", "").trim().ifEmpty { null }
            val entitlement = tokenJson.optString("entitlement", "").trim().ifEmpty { null }
            val machines = mergeOnlineWorkspaceMachines(
                parseAccountMachines(tokenJson.optJSONArray("members") ?: tokenJson.optJSONArray("machines")),
            )
            synchronized(lock) {
                pendingFlow = null
                cachedMeshId = meshId
                cachedEntitlement = entitlement
            }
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
            synchronized(lock) { pendingFlow = null }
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
        synchronized(lock) { pendingFlow = null }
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
        val accountId = current.accountId
            ?: return CoreActionResult.Unavailable("Sign in to GOAT Cloud before connecting an account machine.")
        val machine = current.machines.firstOrNull { it.nodeId == trimmed }
        val machineName = machine?.name ?: trimmed
        _accountSession.update { it.copy(busyMachineId = trimmed, error = null) }
        return try {
            val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
            val entitlement = synchronized(lock) { cachedEntitlement }
            val resp = httpTransport.postJson(
                "$base/v1/account/admit",
                JSONObject()
                    .put("accountId", accountId)
                    .put("nodeId", trimmed)
                    .put("deviceName", "GOAT Android")
                    .put("platform", "android")
                    .toString(),
                bearerToken = entitlement,
            )
            if (MobileOAuthContract.isHtmlContentType(resp.contentType) || resp.status !in 200..299) {
                val safe = extractSafeError(resp.body, "Could not request approval on $machineName.")
                _accountSession.update { it.copy(busyMachineId = null, error = safe) }
                return CoreActionResult.Unavailable(safe)
            }
            val parsed = JSONObject(resp.body)
            val requestId = parsed.optString("requestId", "admit-$trimmed").trim()
            val code = parsed.optString("code", "").trim()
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
                _accountSession.update {
                    it.copy(
                        status = AccountSessionStatus.AWAITING_APPROVAL,
                        pendingApproval = AccountPendingApproval(
                            requestId = requestId,
                            nodeId = trimmed,
                            machineName = machineName,
                            code = code.ifEmpty { "000000" },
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
            hydrated = true
        }
        runCatching { secretStore?.remove(MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY) }
        runCatching { secretStore?.remove(MobileOAuthContract.CLOUD_META_SECRET_KEY) }
        _accountSession.value = AccountSessionSnapshot()
        return CoreActionResult.Accepted
    }

    // ---- Real QR Approval (1:1 with RN apps/mobile/src/features/qr-approval/qrApprovalClient.ts) ----

    suspend fun inspectMeshJoinQr(payload: ApproveQrPayload.MeshJoin): CoreValueResult<MeshInspect> {
        ensureHydrated()
        val host = resolveHostForNode(payload.approverNodeId)
            ?: return CoreValueResult.Failure("Approver computer '${payload.approverNodeId}' is not paired.", isUnavailable = true)
        val accountId = _accountSession.value.accountId.orEmpty()
        val body = JSONObject().apply {
            put("requestId", payload.requestId)
            put("challenge", payload.joinChallenge)
            put("devicePubKeyHash", payload.pubKeyHash)
            put("targetMeshId", payload.meshId)
            if (accountId.isNotEmpty()) put("accountId", accountId)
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
        val statusPair = runCatching { penHttp.get(host.environmentId, "/api/account/status") }.getOrNull()
        val rec = statusPair?.takeIf { it.first in 200..299 }?.second?.let { runCatching { JSONObject(it) }.getOrNull() }
        val accountId = rec?.optString("accountId", "")?.trim()?.ifEmpty { null }
            ?: _accountSession.value.accountId?.trim()?.ifEmpty { null }
            ?: ""
        val meshId = rec?.optString("meshId", "")?.trim()?.ifEmpty { null }
            ?: synchronized(lock) { cachedMeshId }
            ?: ""
        val phoneId = rec?.optString("phoneId", "")?.trim()?.ifEmpty { null }
            ?: host.deviceId.trim()
        val noisePub = identity.noisePubB64.trim()
        if (accountId.isEmpty() || meshId.isEmpty() || phoneId.isEmpty() || noisePub.isEmpty()) {
            return CoreValueResult.Failure(
                "Phone approval context is incomplete for '${host.label}'.",
                isUnavailable = true,
            )
        }
        return CoreValueResult.Success(
            PhoneApprovalContext(
                accountId = accountId,
                meshId = meshId,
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

    private fun persistMetaLocked() {
        val snap = _accountSession.value
        val accountId = snap.accountId ?: return
        val meshId = synchronized(lock) { cachedMeshId }
        val machinesArr = JSONArray().apply {
            for (m in snap.machines) {
                put(
                    JSONObject()
                        .put("nodeId", m.nodeId)
                        .put("name", m.name)
                        .put("online", m.online)
                        .put("revoked", m.revoked),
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
