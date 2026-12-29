package si.goat.mobile.core.auth

import android.content.Context
import android.content.Intent
import android.net.Uri
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.time.Instant
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.PenPairingDialRequest
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.storage.HostStorageFailure
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.CoreValueResult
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
import si.goat.mobile.features.library.projects.TempWebApprovalRequest
import si.goat.mobile.features.library.projects.WebInspect
import si.goat.mobile.features.library.projects.sanitizeAccountError
import si.goat.mobile.features.pairing.pairing.AccountBrowserFlow
import si.goat.mobile.features.pairing.pairing.AccountMachine
import si.goat.mobile.features.pairing.pairing.AccountPendingApproval
import si.goat.mobile.features.pairing.pairing.AccountRoomState
import si.goat.mobile.features.pairing.pairing.AccountSessionSnapshot
import si.goat.mobile.features.pairing.pairing.AccountSessionStatus
import java.io.File

/**
 * Unified live Cloud Auth & QR Approval controller backed by Rust `CloudAuthManagerHandle`,
 * `DpopSignerBridge`, and `PenPairingService` via zero-reflection bindings.
 */
internal class LiveCloudAuthAndQrController(
    private val bridge: NativeClientBridge,
    private val penChannel: PenChannel,
    private val secretStore: SecureSecretStore?,
    private val pairingControllerProvider: () -> LiveGoatCoreClientPairing,
    private val penHttp: LivePenHttp,
    private val workspaceFlow: StateFlow<WorkspaceSnapshot>,
    private val onReconnectHost: suspend (String) -> CoreActionResult,
    private val onRemoveHost: suspend (String) -> CoreActionResult = { CoreActionResult.Unavailable("Removing computers is not attached.") },
    private val applicationContext: Context? = null,
    private val loginBaseUrl: String = MobileOAuthContract.DEFAULT_LOGIN_URL,
    private val allowLoopbackHttp: Boolean = false,
    private val redirectUri: String = MobileOAuthContract.defaultRedirectUri(),
    private val httpTransport: CloudAuthHttpTransport = UrlConnectionCloudAuthHttpTransport(allowLoopbackHttp),
    private val browserLauncher: (String) -> Boolean = { url -> launchSystemBrowser(applicationContext, url) },
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
    private val controllerScope: CoroutineScope = CoroutineScope(SupervisorJob() + ioDispatcher),
    private val delayMs: suspend (Long) -> Unit = { delay(it) },
    private val dpopSigner: RustDpopSignerBridge = AndroidDpopSigner(secretStore),
    private val cloudAuthManager: RustCloudAuthManagerBinding = RustCloudAuthManagerAdapter.open(
        secretStore = AndroidSecretStoreBridge(secretStore),
        dpopSigner = dpopSigner,
        config = FfiCloudAuthConfig(
            allowLoopbackHttp = allowLoopbackHttp,
            stateDirPath = resolveCloudAuthStateDir(applicationContext),
        ),
    ),
) {
    private data class PendingSignInFlow(
        val pkce: PkceSession,
        val deviceCode: String,
        val authUrl: String,
        val noiseKeyB64: String,
        val createdAtMs: Long = 0L,
        val intervalSec: Long = DEFAULT_TOKEN_POLL_INTERVAL_SEC,
        val expiresInSec: Long = DEFAULT_TOKEN_POLL_EXPIRES_IN_SEC,
    )
    private data class PendingApprovalMeta(
        val requestId: String,
        val nodeId: String,
        val machineName: String,
        val relays: List<String>,
        val direct: List<String>,
        val deadlineMs: Long,
    )

    private val lock = Any()
    private val hydrateLock = Any()
    private val penPairing = RustPenPairingServiceAdapter(bridge)
    @Volatile
    private var hydrated = false
    private var flowGeneration: Long = 0L
    private var sessionGeneration: Long = 0L
    private var pendingFlow: PendingSignInFlow? = null
    private var pendingApprovalMeta: PendingApprovalMeta? = null
    private var approvalPollJob: Job? = null
    private var cachedMeshId: String? = null
    private var cachedEntitlement: String? = null
    private var cachedAssertionJson: String? = null
    private var cachedRoomKey: String? = null
    private var cachedRoomRelay: String? = null
    private val memberMetaByNodeId = LinkedHashMap<String, CloudMemberMeta>()
    private val accountComputers = LiveAccountComputers(secretStore)

    /** The computer was paired by QR code or removed, so signing out leaves it alone. */
    fun forgetAccountComputer(environmentId: String) = accountComputers.remove(environmentId)

    private val _accountSession = MutableStateFlow(AccountSessionSnapshot())
    val accountSession: StateFlow<AccountSessionSnapshot> = _accountSession.asStateFlow()

    private val qrCalls = LiveQrApprovalCalls(
        pairingControllerProvider, penHttp, httpTransport, loginBaseUrl, allowLoopbackHttp,
        ::ensureHydrated, { _accountSession.value.accountId },
        { synchronized(lock) { cachedMeshId } }, { meshId -> synchronized(lock) { cachedMeshId = meshId } },
    )

    val pendingAuthUrl: String? get() { ensureHydrated(); return synchronized(lock) { activePendingFlowLocked()?.authUrl } }
    fun currentEntitlement(): String { ensureHydrated(); return synchronized(lock) { cachedEntitlement.orEmpty() } }
    fun cloudAuthSessionState(): FfiCloudSessionState { ensureHydrated(); return cloudAuthManager.sessionState(clockMs()) }
    fun dpopPublicKeyThumbprint(): String = cloudAuthManager.publicKeyThumbprint()
    fun mintDpopProof(httpMethod: String, targetUrl: String, nonce: String? = null, bindAccessToken: Boolean = true): FfiDpopProofResult {
        ensureHydrated()
        return cloudAuthManager.mintDpopProof(httpMethod, targetUrl, nonce, (clockMs() / 1000L).coerceAtLeast(1L), bindAccessToken)
    }

    fun toCloudAccountSnapshot(snap: AccountSessionSnapshot = _accountSession.value): CloudAccountSnapshot = CloudAccountSnapshot(
        status = CloudAccountStatus.valueOf(snap.status.name),
        account = snap.accountId?.let { id -> CloudAccount(id, snap.email, snap.machines.map { CloudMachine(it.nodeId, it.name, it.online, it.revoked) }) },
        roomState = when (snap.roomState) {
            AccountRoomState.CONNECTED -> CloudRoomState.CONNECTED
            AccountRoomState.CONNECTING -> CloudRoomState.CONNECTING
            AccountRoomState.PAUSED -> CloudRoomState.PAUSED
            AccountRoomState.DISCONNECTED, AccountRoomState.ERROR -> CloudRoomState.IDLE
        },
        pendingApproval = snap.pendingApproval?.let { PendingMachineApproval(it.nodeId, it.machineName, it.code) },
        error = snap.error,
        browserFlow = when (snap.browserFlow) {
            AccountBrowserFlow.OPEN -> BrowserFlowState.WAITING
            AccountBrowserFlow.PAUSED -> BrowserFlowState.PAUSED
            AccountBrowserFlow.NONE -> null
        },
        busyMachineId = snap.busyMachineId,
    )

    private fun ensureHydrated() {
        if (hydrated) return
        synchronized(hydrateLock) {
            if (hydrated) return
            var sessionRestored = false
            try {
                cloudAuthManager.restoreSession(clockMs())
                sessionRestored = true
            } catch (_: FfiCloudAuthException.Conflict) {
                // Terminal pending-wipe / commit mismatch: fail closed permanently for stored session until signIn().
                synchronized(lock) { hydrated = true }
                return
            } catch (_: FfiCloudAuthException) {
                // Recoverable keystore/store failure: keep SIGNED_IN fail-closed and unlatched,
                // while still restoring any active pendingFlow from secretStore.
            } catch (_: Throwable) {
            }
            val rawPending = runCatching { secretStore?.getString(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }.getOrNull()
            val restoredPending = parsePersistedPendingFlow(rawPending)
            if (restoredPending != null) synchronized(lock) { if (pendingFlow == null) pendingFlow = restoredPending }
            else if (!rawPending.isNullOrBlank()) runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
            if (!sessionRestored) {
                if (restoredPending != null) {
                    _accountSession.update {
                        if (it.status == AccountSessionStatus.SIGNED_OUT && it.accountId == null) {
                            it.copy(status = AccountSessionStatus.SIGNING_IN, browserFlow = AccountBrowserFlow.OPEN)
                        } else it
                    }
                }
                return
            }
            val rawMeta = runCatching { secretStore?.getString(MobileOAuthContract.CLOUD_META_SECRET_KEY) }.getOrNull()
            val rawTokens = runCatching { secretStore?.getString(MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY) }.getOrNull()
            rawTokens?.let { runCatching { JSONObject(it) }.getOrNull() }?.let { tok ->
                synchronized(lock) {
                    cachedEntitlement = tok.optString("entitlement", "").trim().ifEmpty { null }
                    cachedAssertionJson = tok.optString("assertionJson", "").trim().ifEmpty { null }
                }
            }
            val meta = rawMeta?.takeIf { it.isNotBlank() }?.let { runCatching { JSONObject(it) }.getOrNull() }
            val accountId = meta?.optString("accountId", "")?.trim().orEmpty()
            if (accountId.isEmpty()) {
                if (restoredPending != null) {
                    _accountSession.update { if (it.status == AccountSessionStatus.SIGNED_OUT) it.copy(status = AccountSessionStatus.SIGNING_IN, browserFlow = AccountBrowserFlow.OPEN) else it }
                }
            } else {
                val metaVersion = meta!!.optInt("schemaVersion", 0)
                val (machines, metas) = CloudAuthMemberCodec.parseAccountMembers(
                    meta.optJSONArray("machines"),
                    honorExplicitOffline = metaVersion >= CloudAuthMemberCodec.CLOUD_META_SCHEMA_VERSION,
                )
                synchronized(lock) {
                    cachedMeshId = meta.optString("meshId", "").trim().ifEmpty { null }
                    cachedRoomKey = meta.optString("roomKey", "").trim().ifEmpty { null }
                    cachedRoomRelay = meta.optString("relay", "").trim().ifEmpty { null }
                    memberMetaByNodeId.clear(); metas.forEach { memberMetaByNodeId[it.nodeId] = it }
                }
                _accountSession.value = AccountSessionSnapshot(
                    status = if (restoredPending != null) AccountSessionStatus.SIGNING_IN else AccountSessionStatus.SIGNED_IN,
                    accountId = accountId, email = meta.optString("email", "").trim().ifEmpty { null },
                    machines = mergeOnlineWorkspaceMachines(machines),
                    roomState = if (machines.any { it.online }) AccountRoomState.CONNECTED else AccountRoomState.DISCONNECTED,
                    browserFlow = if (restoredPending != null) AccountBrowserFlow.OPEN else AccountBrowserFlow.NONE,
                )
                if (metaVersion < CloudAuthMemberCodec.CLOUD_META_SCHEMA_VERSION) persistMetaLocked()
            }
            synchronized(lock) { hydrated = true }
        }
    }

    private fun parsePersistedPendingFlow(raw: String?): PendingSignInFlow? {
        val obj = raw?.takeIf { it.isNotBlank() }?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return null
        val createdAtMs = obj.optLong("createdAtMs", 0L); val now = clockMs()
        if (createdAtMs <= 0L || now - createdAtMs > MobileOAuthContract.PENDING_OAUTH_FLOW_TTL_MS || createdAtMs - now > 60_000L) return null
        val verifier = obj.optString("codeVerifier", "").trim(); val challenge = obj.optString("codeChallenge", "").trim()
        val method = obj.optString("codeChallengeMethod", "S256").trim().ifEmpty { "S256" }
        val state = obj.optString("state", "").trim(); val deviceCode = obj.optString("deviceCode", "").trim(); val authUrl = obj.optString("authUrl", "").trim()
        if (verifier.isEmpty() || challenge.isEmpty() || state.length < 16 || deviceCode.isEmpty() || authUrl.isEmpty()) return null
        val intervalSec = obj.optLong("intervalSec", DEFAULT_TOKEN_POLL_INTERVAL_SEC).coerceIn(1L, 30L)
        val expiresInSec = obj.optLong("expiresInSec", DEFAULT_TOKEN_POLL_EXPIRES_IN_SEC).coerceIn(30L, 900L)
        return PendingSignInFlow(PkceSession(verifier, challenge, method, state), deviceCode, authUrl, "", createdAtMs, intervalSec, expiresInSec)
    }

    private fun activePendingFlowLocked(): PendingSignInFlow? {
        val cur = pendingFlow ?: return null; val now = clockMs()
        if (cur.createdAtMs > 0L && (now - cur.createdAtMs > MobileOAuthContract.PENDING_OAUTH_FLOW_TTL_MS || cur.createdAtMs - now > 60_000L)) {
            pendingFlow = null; runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }; return null
        }
        return cur
    }

    private fun persistPendingFlow(flow: PendingSignInFlow) {
        val payload = JSONObject().put("codeVerifier", flow.pkce.codeVerifier).put("codeChallenge", flow.pkce.codeChallenge)
            .put("codeChallengeMethod", flow.pkce.codeChallengeMethod).put("state", flow.pkce.state)
            .put("deviceCode", flow.deviceCode).put("authUrl", flow.authUrl).put("createdAtMs", flow.createdAtMs)
            .put("intervalSec", flow.intervalSec).put("expiresInSec", flow.expiresInSec).toString()
        runCatching { secretStore?.putString(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY, payload) }
    }

    private fun clearPendingFlow() {
        synchronized(lock) {
            flowGeneration += 1L
            pendingFlow = null
        }
        runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
    }

    private fun isFlowCurrent(expected: PendingSignInFlow, expectedGen: Long): Boolean =
        synchronized(lock) { flowGeneration == expectedGen && pendingFlow == expected }

    private fun clearPendingFlowIfCurrent(expected: PendingSignInFlow, expectedGen: Long): Boolean {
        val cleared = synchronized(lock) {
            if (flowGeneration == expectedGen && pendingFlow == expected) {
                flowGeneration += 1L
                pendingFlow = null
                true
            } else {
                false
            }
        }
        if (cleared) runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
        return cleared
    }

    suspend fun refreshCloudAccount(): CoreValueResult<CloudAccountSnapshot> {
        ensureHydrated()
        val cur = _accountSession.value
        if (cur.accountId != null) {
            val merged = mergeOnlineWorkspaceMachines(cur.machines)
            _accountSession.update { it.copy(machines = merged, roomState = if (merged.any { m -> m.online }) AccountRoomState.CONNECTED else AccountRoomState.DISCONNECTED) }
        }
        return CoreValueResult.Success(toCloudAccountSnapshot())
    }

    suspend fun beginAccountSignIn(provider: String = "google"): CoreActionResult {
        ensureHydrated()
        cancelApprovalPolling()
        val startGen = synchronized(lock) {
            flowGeneration += 1L
            flowGeneration
        }
        return try {
            val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
            val pkce = MobileOAuthContract.createPkceSession()
            val identity = pairingControllerProvider().getOrCreatePhoneIdentity()
            if (identity.noiseKeyB64.isBlank()) throw IllegalStateException("Phone Pen identity key is unavailable.")
            val cleanProvider = if (provider == "github") "github" else "google"
            val parsed = JSONObject(withContext(ioDispatcher) { penPairing.startDeviceLogin(identity.noiseKeyB64, base, cleanProvider, "GOAT Android") })
            val deviceCode = parsed.optString("deviceCode", "").trim()
            val userCode = parsed.optString("userCode", "").trim().ifEmpty { null }
            if (deviceCode.isEmpty() || userCode.isNullOrEmpty()) throw IllegalStateException("Auth service did not return a valid device login start.")
            val intervalSec = parsed.optLong("intervalSec", DEFAULT_TOKEN_POLL_INTERVAL_SEC).coerceIn(1L, 30L)
            val expiresInSec = parsed.optLong("expiresInSec", DEFAULT_TOKEN_POLL_EXPIRES_IN_SEC).coerceIn(30L, 900L)
            val authUrl = MobileOAuthContract.buildDirectPkceOAuthUrl(base, cleanProvider, redirectUri, pkce, userCode, allowLoopbackHttp)
            val flow = PendingSignInFlow(pkce, deviceCode, authUrl, identity.noiseKeyB64, clockMs(), intervalSec, expiresInSec)
            val installed = synchronized(lock) {
                if (flowGeneration != startGen) false
                else { pendingFlow = flow; true }
            }
            if (!installed) return CoreActionResult.Unavailable("Sign-in was cancelled.")
            persistPendingFlow(flow)
            if (!browserLauncher(authUrl)) {
                clearPendingFlowIfCurrent(flow, startGen)
                val msg = sanitizeAccountError(IllegalStateException("ERR_NO_MATCHING_ACTIVITY"))
                if (synchronized(lock) { flowGeneration == startGen + 1L || pendingFlow == null }) {
                    _accountSession.update { it.copy(status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT, browserFlow = AccountBrowserFlow.NONE, error = msg) }
                }
                return CoreActionResult.Unavailable(msg)
            }
            if (synchronized(lock) { flowGeneration == startGen && pendingFlow == flow }) {
                _accountSession.update { it.copy(status = AccountSessionStatus.SIGNING_IN, browserFlow = AccountBrowserFlow.OPEN, pendingApproval = null, error = null) }
            }
            CoreActionResult.Accepted
        } catch (t: Throwable) {
            if (t is CancellationException) throw t
            val safe = sanitizeAccountError(t)
            if (synchronized(lock) { flowGeneration == startGen }) {
                _accountSession.update { it.copy(status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT, browserFlow = AccountBrowserFlow.NONE, error = safe) }
            }
            CoreActionResult.Unavailable(safe)
        }
    }

    suspend fun continueAccountSignIn(): CoreActionResult {
        ensureHydrated()
        val existing = synchronized(lock) { activePendingFlowLocked() } ?: return beginAccountSignIn()
        if (!browserLauncher(existing.authUrl)) {
            val msg = sanitizeAccountError(IllegalStateException("ERR_NO_MATCHING_ACTIVITY"))
            _accountSession.update { it.copy(status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT, browserFlow = AccountBrowserFlow.PAUSED, error = msg) }
            return CoreActionResult.Unavailable(msg)
        }
        _accountSession.update { it.copy(status = AccountSessionStatus.SIGNING_IN, browserFlow = AccountBrowserFlow.OPEN, error = null) }
        return CoreActionResult.Accepted
    }

    suspend fun completeOAuthCallback(callbackUrl: String): CoreValueResult<CloudAccountSnapshot> {
        ensureHydrated()
        val (active, expectedGen) = synchronized(lock) { activePendingFlowLocked() to flowGeneration }
        if (active == null) {
            val msg = "No active sign-in session is waiting for a callback."
            _accountSession.update {
                if (it.status == AccountSessionStatus.SIGNING_IN && it.browserFlow == AccountBrowserFlow.NONE) {
                    it.copy(status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT, error = msg)
                } else it
            }
            return CoreValueResult.Failure(msg)
        }
        val canonicalUrl = MobileOAuthContract.canonicalizeCallbackUrl(callbackUrl) ?: callbackUrl
        return try {
            val handoffCode = try {
                cloudAuthManager.verifyOAuthCallback(canonicalUrl, redirectUri, active.pkce.state).code()
            } catch (err: FfiCloudAuthException.InvalidCallback) {
                val msg = err.providerError ?: err.message.orEmpty().ifBlank { "Invalid OAuth callback URL." }
                if (isFlowCurrent(active, expectedGen)) {
                    if (err.providerError != null || CloudAuthMemberCodec.callbackMatchesActiveState(canonicalUrl, active.pkce.state)) {
                        clearPendingFlowIfCurrent(active, expectedGen)
                    }
                    _accountSession.update {
                        it.copy(
                            status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT,
                            browserFlow = AccountBrowserFlow.NONE,
                            busyMachineId = null,
                            error = msg,
                        )
                    }
                }
                return CoreValueResult.Failure(msg)
            }
            if (!isFlowCurrent(active, expectedGen)) return CoreValueResult.Failure("Sign-in was cancelled.")
            val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
            val redeemBody = JSONObject().put("deviceCode", active.deviceCode).put("handoffCode", handoffCode).put("codeVerifier", active.pkce.codeVerifier).toString()
            val redeemResp = httpTransport.postJson("$base/v1/device/complete-handoff", redeemBody)
            if (!isFlowCurrent(active, expectedGen)) return CoreValueResult.Failure("Sign-in was cancelled.")
            if (MobileOAuthContract.isHtmlContentType(redeemResp.contentType)) throw IllegalStateException("Received an HTML page instead of the GOAT auth service.")
            if (redeemResp.status !in 200..299) {
                val safe = LiveQrApprovalCalls.extractSafeError(redeemResp.body, "Sign-in handoff failed (${redeemResp.status}).")
                if (safe.contains(active.deviceCode) || safe.contains(handoffCode) || safe.contains(active.pkce.codeVerifier)) {
                    throw IllegalStateException("Sign-in handoff was rejected by the auth service.")
                }
                throw IllegalStateException(safe)
            }
            val pollNoiseKeyB64 = active.noiseKeyB64.ifBlank { pairingControllerProvider().getOrCreatePhoneIdentity().noiseKeyB64 }
            if (pollNoiseKeyB64.isBlank()) throw IllegalStateException("Phone Pen identity key is unavailable.")
            var intervalMs = active.intervalSec.coerceIn(1L, 30L) * 1_000L
            val maxPollWindowMs = active.expiresInSec.coerceIn(30L, 900L) * 1_000L
            val pollDeadlineMs = if (active.createdAtMs > 0L) active.createdAtMs + maxPollWindowMs else Long.MAX_VALUE
            var simulatedElapsedMs = 0L
            var tokenJson: JSONObject? = null
            var lastSlowDown = false
            for (attempt in 0 until MAX_TOKEN_POLL_ATTEMPTS) {
                if (attempt > 0) {
                    delayMs(intervalMs)
                    simulatedElapsedMs += intervalMs
                }
                if (!isFlowCurrent(active, expectedGen)) return CoreValueResult.Failure("Sign-in was cancelled.")
                val polled = JSONObject(withContext(ioDispatcher) { penPairing.pollDeviceToken(pollNoiseKeyB64, base, active.deviceCode) })
                if (!isFlowCurrent(active, expectedGen)) return CoreValueResult.Failure("Sign-in was cancelled.")
                if (!polled.optBoolean("pending", false)) {
                    tokenJson = polled
                    break
                }
                lastSlowDown = polled.optBoolean("slowDown", false)
                if (lastSlowDown) intervalMs = (intervalMs + 5_000L).coerceAtMost(30_000L)
                if (clockMs() >= pollDeadlineMs || simulatedElapsedMs + intervalMs >= maxPollWindowMs) break
            }
            if (tokenJson == null) {
                val msg = if (lastSlowDown) "Sign-in is still pending confirmation. Wait a moment and try again."
                else "Sign-in is still waiting for authorization to finish."
                if (isFlowCurrent(active, expectedGen)) {
                    _accountSession.update {
                        it.copy(
                            status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT,
                            browserFlow = AccountBrowserFlow.PAUSED,
                            error = msg,
                        )
                    }
                }
                return CoreValueResult.Failure(msg)
            }
            val accountId = tokenJson.optString("accountId", "").trim()
            val assertionJson = tokenJson.optString("assertionJson", "").trim()
            if (accountId.isEmpty() || assertionJson.isEmpty()) throw IllegalStateException("Sign-in response did not contain a valid verified assertion.")
            val email = tokenJson.optString("email", "").trim().ifEmpty { null }
            val meshId = tokenJson.optString("meshId", "").trim().ifEmpty { null }
            val entitlement = tokenJson.optString("entitlement", "").trim().ifEmpty { null }
            val (parsedMachines, memberMetas) = CloudAuthMemberCodec.parseAccountMembers(tokenJson.optJSONArray("members") ?: tokenJson.optJSONArray("machines"))
            val machines = mergeOnlineWorkspaceMachines(parsedMachines)
            val nowMs = clockMs()
            val vaultAccess = tokenJson.optString("accessToken", "").trim().ifEmpty { entitlement.orEmpty() }
                .takeIf { it.isNotEmpty() && it.all { ch -> ch.code in 0x21..0x7E } } ?: "pen-session-$accountId"
            val vaultRefresh = tokenJson.optString("refreshToken", "").trim().takeIf { it.isNotEmpty() && it.all { ch -> ch.code in 0x21..0x7E } }
            val expiresAtMs = tokenJson.optLong("expiresAtMs", 0L).takeIf { it > 0L } ?: (nowMs + 86_400_000L)
            val dpopJkt = runCatching { cloudAuthManager.publicKeyThumbprint() }.getOrNull()
            val stillCurrentBeforeSignIn = synchronized(lock) { flowGeneration == expectedGen && pendingFlow == active }
            if (!stillCurrentBeforeSignIn) return CoreValueResult.Failure("Sign-in was cancelled.")
            cloudAuthManager.signIn(FfiCloudTokensInput(accountId, vaultAccess, vaultRefresh, expiresAtMs, dpopJkt), nowMs)
            val committed = synchronized(lock) {
                if (flowGeneration != expectedGen || pendingFlow != active) {
                    false
                } else {
                    flowGeneration += 1L; pendingFlow = null; cachedMeshId = meshId; cachedEntitlement = entitlement
                    cachedAssertionJson = assertionJson; memberMetaByNodeId.clear(); memberMetas.forEach { memberMetaByNodeId[it.nodeId] = it }
                    true
                }
            }
            if (!committed) return CoreValueResult.Failure("Sign-in was cancelled.")
            runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
            val isStored = secretStore?.putString(
                MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY,
                JSONObject().put("accountId", accountId).put("assertionJson", assertionJson).put("updatedAtMs", nowMs).apply {
                    entitlement?.let { put("entitlement", it) }; dpopJkt?.let { put("dpopThumbprint", it) }
                }.toString(),
            )
            if (isStored == false) throw HostStorageFailure()
            _accountSession.value = AccountSessionSnapshot(
                status = AccountSessionStatus.SIGNED_IN, accountId = accountId, email = email, machines = machines,
                roomState = if (machines.any { it.online }) AccountRoomState.CONNECTED else AccountRoomState.DISCONNECTED,
            )
            val pairing = pairingControllerProvider()
            for (member in memberMetas) {
                if (!member.revoked) runCatching { pairing.mergeCloudMachineMetadata(member.nodeId, member.name, member.noisePub, member.relays, member.direct) }
            }
            persistMetaLocked()
            CoreValueResult.Success(toCloudAccountSnapshot())
        } catch (t: Throwable) {
            if (t is CancellationException) throw t
            val safe = sanitizeAccountError(t)
            if (clearPendingFlowIfCurrent(active, expectedGen)) {
                _accountSession.update { it.copy(status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT, browserFlow = AccountBrowserFlow.NONE, error = safe) }
            }
            CoreValueResult.Failure(safe)
        }
    }

    fun cancelAccountSignIn(): CoreActionResult {
        clearPendingFlow()
        cancelApprovalPolling()
        _accountSession.update {
            it.copy(
                status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT,
                browserFlow = AccountBrowserFlow.NONE,
                pendingApproval = null,
                busyMachineId = null,
                error = null,
            )
        }
        return CoreActionResult.Accepted
    }

    private data class ConnectSnapshot(val accountId: String?, val assertionJson: String?, val memberMeta: CloudMemberMeta?, val sessionGen: Long)

    suspend fun connectAccountMachine(nodeId: String): CoreActionResult {
        ensureHydrated()
        val trimmed = nodeId.trim()
        if (trimmed.isEmpty()) return CoreActionResult.Rejected("Missing machine node id.")
        val pairing = pairingControllerProvider()
        val (currentAccountId, assertionJson, memberMeta, startSessionGen) = synchronized(lock) {
            ConnectSnapshot(_accountSession.value.accountId, cachedAssertionJson, memberMetaByNodeId[trimmed], sessionGeneration)
        }
        val existingHost = pairing.allHosts().firstOrNull { it.nodeId == trimmed || it.environmentId == trimmed }
        if (existingHost != null) {
            if (memberMeta != null && !memberMeta.revoked) {
                runCatching { pairing.mergeCloudMachineMetadata(memberMeta.nodeId, memberMeta.name, memberMeta.noisePub, memberMeta.relays, memberMeta.direct) }
            }
            if (workspaceFlow.value.hosts.none { it.id == existingHost.environmentId && it.authExpired }) return onReconnectHost(existingHost.environmentId)
        }
        val current = _accountSession.value
        if (currentAccountId == null) return CoreActionResult.Unavailable("Sign in to GOAT Cloud before connecting an account machine.")
        if (assertionJson.isNullOrBlank()) return CoreActionResult.Unavailable("Sign in to GOAT Cloud again to refresh your account assertion.")
        if (memberMeta == null) return CoreActionResult.Unavailable("Machine connection details are not available yet. Refresh account machines.")
        if (memberMeta.noisePub.isBlank()) return CoreActionResult.Unavailable("Machine public key is missing; pair by QR code instead.")
        val machineName = current.machines.firstOrNull { it.nodeId == trimmed }?.name ?: memberMeta.name
        cancelApprovalPolling()
        _accountSession.update { it.copy(busyMachineId = trimmed, error = null) }
        return try {
            val identity = pairing.getOrCreatePhoneIdentity()
            val relays = memberMeta.relays.ifEmpty { runCatching { penPairing.compiledRelays() }.getOrDefault(penChannel.compiledDefaultRelays()) }
            val dialDirect = if (existingHost != null) (memberMeta.direct + existingHost.direct).distinct() else memberMeta.direct
            val parsed = JSONObject(
                withContext(ioDispatcher) {
                    penPairing.requestAccountPhoneAdmit(
                        PenPairingDialRequest(memberMeta.nodeId, memberMeta.noisePub, identity.noiseKeyB64, relays, dialDirect, LiveGoatCoreClientPairing.PEN_SERVICE_NAME, 30_000L),
                        assertionJson, "GOAT Android", "android",
                    )
                },
            )
            val stillSignedIn = synchronized(lock) { sessionGeneration == startSessionGen && _accountSession.value.accountId == currentAccountId }
            if (!stillSignedIn) return CoreActionResult.Unavailable("Signed out.")
            if (parsed.optBoolean("admitted", false)) {
                val envId = parsed.optString("environmentId", "").trim().ifEmpty { existingHost?.environmentId ?: memberMeta.nodeId }
                val deviceId = parsed.optString("deviceId", "").trim().ifEmpty { existingHost?.deviceId.orEmpty() }
                val label = parsed.optString("label", "").trim().ifEmpty { machineName }
                val saved = existingHost ?: pairing.getHost(envId)
                val addedByAccount = saved == null || saved.environmentId in accountComputers.ids()
                val upserted = pairing.upsertCloudAdmittedHost(envId, memberMeta.nodeId, label, memberMeta.noisePub, deviceId, relays, memberMeta.direct)
                if (addedByAccount) accountComputers.add(upserted.environmentId)
                _accountSession.update { it.copy(status = AccountSessionStatus.SIGNED_IN, pendingApproval = null, busyMachineId = null, error = null) }
                return onReconnectHost(upserted.environmentId)
            }
            val respNodeId = parsed.optString("nodeId", "").trim()
            if (respNodeId.isNotEmpty() && respNodeId != trimmed) throw IllegalStateException("Approval response did not match the selected computer.")
            val respNoisePub = parsed.optString("noisePub", "").trim()
            if (respNoisePub.isNotEmpty() && respNoisePub != memberMeta.noisePub) throw IllegalStateException("Approval response key did not match the selected computer.")
            val requestId = parsed.optString("requestId", "").trim()
            val compactCode = parsed.optString("code", "").trim().filter { it in '0'..'9' }
            val resolvedName = parsed.optString("machineName", "").trim().ifEmpty { machineName }
            if (requestId.isEmpty() || compactCode.length != 6) throw IllegalStateException("Machine did not return a valid 6-digit approval code.")
            val nowMs = clockMs()
            val rawExpiresAt = parsed.optString("expiresAt", "").trim()
            val parsedExpiresAtMs = if (rawExpiresAt.isEmpty()) null else {
                runCatching { Instant.parse(rawExpiresAt).toEpochMilli() }.getOrNull()
                    ?.takeIf { it > nowMs }
                    ?: throw IllegalStateException("Machine returned an invalid or expired approval code.")
            }
            val deadlineMs = minOf(parsedExpiresAtMs ?: Long.MAX_VALUE, nowMs + APPROVAL_TTL_MS)
            val meta = PendingApprovalMeta(requestId, trimmed, resolvedName, relays, dialDirect, deadlineMs)
            val installed = synchronized(lock) {
                if (sessionGeneration != startSessionGen || _accountSession.value.accountId != currentAccountId) false
                else { pendingApprovalMeta = meta; true }
            }
            if (!installed) return CoreActionResult.Unavailable("Signed out.")
            _accountSession.update {
                it.copy(status = AccountSessionStatus.AWAITING_APPROVAL, pendingApproval = AccountPendingApproval(requestId, trimmed, resolvedName, compactCode), busyMachineId = null, error = null)
            }
            startApprovalPolling(meta)
            CoreActionResult.Accepted
        } catch (t: Throwable) {
            if (t is CancellationException) throw t
            val safe = sanitizeAccountError(t)
            if (synchronized(lock) { sessionGeneration == startSessionGen }) {
                _accountSession.update { it.copy(busyMachineId = null, error = safe) }
            }
            CoreActionResult.Unavailable(safe)
        }
    }

    suspend fun completeApprovedMachineConnection(nodeId: String): CoreValueResult<CloudAccountSnapshot>? {
        ensureHydrated()
        val trimmed = nodeId.trim()
        val (meta, currentAccountId, memberMeta) = synchronized(lock) {
            val active = pendingApprovalMeta?.takeIf { it.nodeId == trimmed }
            Triple(active, _accountSession.value.accountId, memberMetaByNodeId[trimmed])
        }
        if (meta == null || currentAccountId == null || memberMeta == null) return null
        if (clockMs() >= meta.deadlineMs) {
            expirePendingApproval(meta.requestId)
            return CoreValueResult.Failure(APPROVAL_EXPIRED_MSG)
        }
        val pairing = pairingControllerProvider()
        val identity = runCatching { pairing.getOrCreatePhoneIdentity() }.getOrElse { return null }
        val dial = PenPairingDialRequest(memberMeta.nodeId, memberMeta.noisePub, identity.noiseKeyB64, meta.relays, meta.direct, LiveGoatCoreClientPairing.PEN_SERVICE_NAME, 15_000L)
        val rawRoom = try {
            withContext(ioDispatcher) { penPairing.fetchAccountRoomKey(dial) }
        } catch (t: Throwable) {
            if (t is CancellationException) throw t
            return null
        }
        val answer = runCatching { JSONObject(rawRoom) }.getOrNull() ?: return null
        if (answer.optInt("status", 0) != 200) return null
        val roomAccount = answer.optString("accountId", "").trim()
        val roomKey = answer.optString("roomKey", "").trim()
        if (roomAccount != currentAccountId || roomKey.isEmpty()) {
            return failPendingApproval(meta.requestId, "Sign-in could not be completed.")
        }
        return try {
            val helloRaw = withContext(ioDispatcher) { penPairing.pairReadFirstFrame(dial, LiveGoatCoreClientPairing.PEN_WS_PATH, 10_000L) }
            val frame = JSONObject(helloRaw)
            if (frame.optString("type") != "phone_hello" || frame.optString("trustLevel") != "owner") {
                throw IllegalStateException("Computer did not grant owner access.")
            }
            val envId = frame.optString("environmentId", "").trim()
            if (envId.isEmpty() || clockMs() >= meta.deadlineMs) throw IllegalStateException("Computer approval could not be verified.")
            val stillCurrent = synchronized(lock) { pendingApprovalMeta?.requestId == meta.requestId }
            if (!stillCurrent) return null
            val existingHost = pairing.allHosts().firstOrNull { it.nodeId == memberMeta.nodeId || it.environmentId == envId }
            val saved = existingHost ?: pairing.getHost(envId)
            val addedByAccount = saved == null || saved.environmentId in accountComputers.ids()
            val label = frame.optString("label", "").trim().ifEmpty { meta.machineName }
            val deviceId = frame.optString("phoneId", "").trim().ifEmpty { existingHost?.deviceId.orEmpty() }
            val upserted = pairing.upsertCloudAdmittedHost(envId, memberMeta.nodeId, label, memberMeta.noisePub, deviceId, meta.relays, memberMeta.direct)
            if (addedByAccount) accountComputers.add(upserted.environmentId)
            val relayUrl = answer.optString("relayUrl", "").trim().ifEmpty { meta.relays.firstOrNull() }
            synchronized(lock) {
                if (pendingApprovalMeta?.requestId == meta.requestId) pendingApprovalMeta = null
                cachedRoomKey = roomKey
                cachedRoomRelay = relayUrl
            }
            _accountSession.update { it.copy(status = AccountSessionStatus.SIGNED_IN, pendingApproval = null, busyMachineId = null, roomState = AccountRoomState.CONNECTED, error = null) }
            persistMetaLocked()
            onReconnectHost(upserted.environmentId)
            CoreValueResult.Success(toCloudAccountSnapshot())
        } catch (t: Throwable) {
            if (t is CancellationException) throw t
            failPendingApproval(meta.requestId, sanitizeAccountError(t))
        }
    }

    private fun startApprovalPolling(meta: PendingApprovalMeta) {
        val job = controllerScope.launch {
            for (attempt in 0 until MAX_APPROVAL_POLL_ATTEMPTS) {
                if (attempt > 0) delayMs(APPROVAL_POLL_INTERVAL_MS)
                val active = synchronized(lock) { pendingApprovalMeta?.takeIf { it.requestId == meta.requestId } } ?: return@launch
                if (clockMs() >= active.deadlineMs) {
                    expirePendingApproval(meta.requestId)
                    return@launch
                }
                val result = completeApprovedMachineConnection(active.nodeId)
                if (result != null) return@launch
            }
            expirePendingApproval(meta.requestId)
        }
        synchronized(lock) {
            approvalPollJob?.cancel()
            approvalPollJob = job
        }
    }

    private fun cancelApprovalPolling() {
        val prev = synchronized(lock) {
            pendingApprovalMeta = null
            approvalPollJob.also { approvalPollJob = null }
        }
        prev?.cancel()
    }

    private fun expirePendingApproval(requestId: String) = failPendingApproval(requestId, APPROVAL_EXPIRED_MSG)

    private fun failPendingApproval(requestId: String, message: String): CoreValueResult<CloudAccountSnapshot> {
        synchronized(lock) {
            if (pendingApprovalMeta?.requestId == requestId) pendingApprovalMeta = null
        }
        _accountSession.update {
            if (it.pendingApproval?.requestId == requestId) {
                it.copy(
                    status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT,
                    pendingApproval = null,
                    busyMachineId = null,
                    error = message,
                )
            } else it
        }
        return CoreValueResult.Failure(message)
    }

    suspend fun signOutAccount(): CoreActionResult {
        cancelApprovalPolling()
        synchronized(hydrateLock) {
            synchronized(lock) {
                flowGeneration += 1L; sessionGeneration += 1L
                pendingFlow = null; pendingApprovalMeta = null; cachedMeshId = null; cachedEntitlement = null
                cachedAssertionJson = null; cachedRoomKey = null; cachedRoomRelay = null; memberMetaByNodeId.clear(); hydrated = true
            }
            runCatching { cloudAuthManager.signOut() }
            listOf(MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY, MobileOAuthContract.CLOUD_META_SECRET_KEY, MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY)
                .forEach { key -> runCatching { secretStore?.remove(key) } }
            _accountSession.value = AccountSessionSnapshot()
        }
        return removeAccountComputers()
    }

    /** Computers this account added go with it; those paired by QR code stay. One that cannot be removed is tried again at the next sign-out. */
    private suspend fun removeAccountComputers(): CoreActionResult {
        val pairing = pairingControllerProvider()
        var problem: CoreActionResult = CoreActionResult.Accepted
        for (id in accountComputers.ids()) {
            val result = if (pairing.getHost(id) == null) CoreActionResult.Accepted else onRemoveHost(id)
            if (result == CoreActionResult.Accepted) accountComputers.remove(id) else problem = result
        }
        return problem
    }

    suspend fun inspectMeshJoinQr(payload: ApproveQrPayload.MeshJoin): CoreValueResult<MeshInspect> = qrCalls.inspectMeshJoinQr(payload)
    suspend fun approveMeshJoinQr(nodeId: String, body: MeshApprovalRequest): CoreActionResult = qrCalls.approveMeshJoinQr(nodeId, body)
    suspend fun requestApprovalKeyBinding(nodeId: String, body: BindApprovalKeyRequest): CoreValueResult<ApprovalKeyBindResult> = qrCalls.requestApprovalKeyBinding(nodeId, body)
    suspend fun resolvePhoneApprovalContext(nodeId: String): CoreValueResult<PhoneApprovalContext> = qrCalls.resolvePhoneApprovalContext(nodeId)
    suspend fun inspectTempWebQr(payload: ApproveQrPayload.TempWeb): CoreValueResult<WebInspect> = qrCalls.inspectTempWebQr(payload)
    suspend fun approveTempWebQr(body: TempWebApprovalRequest): CoreActionResult = qrCalls.approveTempWebQr(body)

    private fun mergeOnlineWorkspaceMachines(existing: List<AccountMachine>): List<AccountMachine> {
        val onlineIds = workspaceFlow.value.hosts.filter { it.isOnline }.mapTo(HashSet()) { it.id }
        return existing.map { if (it.nodeId in onlineIds) it.copy(online = true) else it }
    }

    private fun persistMetaLocked() {
        val snap = _accountSession.value; val accountId = snap.accountId ?: return
        val (meshId, roomKey, roomRelay, memberCopy) = synchronized(lock) {
            listOf(cachedMeshId, cachedRoomKey, cachedRoomRelay) to memberMetaByNodeId.toMap()
        }.let { (scalars, map) ->
            @Suppress("UNCHECKED_CAST")
            Quad(scalars[0], scalars[1], scalars[2], map)
        }
        val machinesArr = JSONArray().apply {
            for (m in snap.machines) {
                val extra = memberCopy[m.nodeId]
                put(JSONObject().put("nodeId", m.nodeId).put("name", m.name).put("online", m.online).put("revoked", m.revoked).apply {
                    extra?.noisePub?.takeIf { it.isNotBlank() }?.let { put("noisePub", it) }
                    if (!extra?.relays.isNullOrEmpty()) put("relays", JSONArray(extra!!.relays))
                    if (!extra?.direct.isNullOrEmpty()) put("direct", JSONArray(extra!!.direct))
                })
            }
        }
        val meta = JSONObject()
            .put("schemaVersion", CloudAuthMemberCodec.CLOUD_META_SCHEMA_VERSION)
            .put("accountId", accountId)
            .put("machines", machinesArr).apply {
                snap.email?.let { put("email", it) }; meshId?.let { put("meshId", it) }
                roomKey?.let { put("roomKey", it) }; roomRelay?.let { put("relay", it) }
            }
        runCatching { secretStore?.putString(MobileOAuthContract.CLOUD_META_SECRET_KEY, meta.toString()) }
    }

    private data class Quad(val meshId: String?, val roomKey: String?, val roomRelay: String?, val members: Map<String, CloudMemberMeta>)

    companion object {
        private const val DEFAULT_TOKEN_POLL_INTERVAL_SEC: Long = 2L
        private const val DEFAULT_TOKEN_POLL_EXPIRES_IN_SEC: Long = 300L
        private const val MAX_TOKEN_POLL_ATTEMPTS: Int = 200
        private const val APPROVAL_POLL_INTERVAL_MS: Long = 2_500L
        private const val APPROVAL_TTL_MS: Long = 600_000L
        private const val MAX_APPROVAL_POLL_ATTEMPTS: Int = 240
        private const val APPROVAL_EXPIRED_MSG: String = "The approval request expired. Tap Connect to try again."

        internal fun resolveCloudAuthStateDir(context: Context?): String? =
            context?.let { ctx -> (ctx.noBackupFilesDir ?: ctx.filesDir)?.let { File(it, "goat-cloud-auth").absolutePath } }

        private fun launchSystemBrowser(context: Context?, url: String): Boolean = context != null && runCatching {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            true
        }.getOrDefault(false)
    }
}
