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
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.PenPairingDialRequest
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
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
    private val applicationContext: Context? = null,
    private val loginBaseUrl: String = MobileOAuthContract.DEFAULT_LOGIN_URL,
    private val allowLoopbackHttp: Boolean = false,
    private val redirectUri: String = MobileOAuthContract.defaultRedirectUri(),
    private val httpTransport: CloudAuthHttpTransport = UrlConnectionCloudAuthHttpTransport(allowLoopbackHttp),
    private val browserLauncher: (String) -> Boolean = { url -> launchSystemBrowser(applicationContext, url) },
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
    private val dpopSigner: RustDpopSignerBridge = AndroidDpopSigner(secretStore),
    private val cloudAuthManager: RustCloudAuthManagerBinding = RustCloudAuthManagerAdapter.open(
        secretStore = AndroidSecretStoreBridge(secretStore),
        dpopSigner = dpopSigner,
        config = FfiCloudAuthConfig(allowLoopbackHttp = allowLoopbackHttp),
    ),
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
        val revoked: Boolean = false,
    )

    private val lock = Any()
    private val penPairing = RustPenPairingServiceAdapter(bridge)
    private var hydrated = false
    private var pendingFlow: PendingSignInFlow? = null
    private var cachedMeshId: String? = null
    private var cachedEntitlement: String? = null
    private var cachedAssertionJson: String? = null
    private val memberMetaByNodeId = LinkedHashMap<String, CloudMemberMeta>()

    private val _accountSession = MutableStateFlow(AccountSessionSnapshot())
    val accountSession: StateFlow<AccountSessionSnapshot> = _accountSession.asStateFlow()

    private val qrCalls = LiveQrApprovalCalls(
        pairingControllerProvider, penHttp, httpTransport, loginBaseUrl, allowLoopbackHttp,
        ::ensureHydrated, { _accountSession.value.accountId },
        { synchronized(lock) { cachedMeshId } }, { meshId -> synchronized(lock) { cachedMeshId = meshId } },
    )

    val pendingAuthUrl: String?
        get() { ensureHydrated(); return synchronized(lock) { activePendingFlowLocked()?.authUrl } }

    fun currentEntitlement(): String { ensureHydrated(); return synchronized(lock) { cachedEntitlement.orEmpty() } }

    fun cloudAuthSessionState(): FfiCloudSessionState { ensureHydrated(); return cloudAuthManager.sessionState(clockMs()) }

    fun dpopPublicKeyThumbprint(): String = cloudAuthManager.publicKeyThumbprint()

    fun mintDpopProof(httpMethod: String, targetUrl: String, nonce: String? = null, bindAccessToken: Boolean = true): FfiDpopProofResult {
        ensureHydrated()
        return cloudAuthManager.mintDpopProof(httpMethod, targetUrl, nonce, (clockMs() / 1000L).coerceAtLeast(1L), bindAccessToken)
    }

    fun toCloudAccountSnapshot(snap: AccountSessionSnapshot = _accountSession.value): CloudAccountSnapshot = CloudAccountSnapshot(
        status = when (snap.status) {
            AccountSessionStatus.SIGNED_OUT -> CloudAccountStatus.SIGNED_OUT
            AccountSessionStatus.SIGNING_IN -> CloudAccountStatus.SIGNING_IN
            AccountSessionStatus.AWAITING_APPROVAL -> CloudAccountStatus.AWAITING_APPROVAL
            AccountSessionStatus.SIGNED_IN -> CloudAccountStatus.SIGNED_IN
        },
        account = snap.accountId?.let { id ->
            CloudAccount(id, snap.email, snap.machines.map { CloudMachine(it.nodeId, it.name, it.online, it.revoked) })
        },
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
        synchronized(lock) { if (hydrated) return; hydrated = true }
        val vaultConflict = try {
            cloudAuthManager.restoreSession(clockMs())
            false
        } catch (_: FfiCloudAuthException.Conflict) {
            true
        } catch (_: Throwable) {
            false
        }
        if (vaultConflict) return
        val rawMeta = runCatching { secretStore?.getString(MobileOAuthContract.CLOUD_META_SECRET_KEY) }.getOrNull()
        val rawTokens = runCatching { secretStore?.getString(MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY) }.getOrNull()
        val rawPending = runCatching { secretStore?.getString(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }.getOrNull()
        rawTokens?.let { runCatching { JSONObject(it) }.getOrNull() }?.let { tokenObj ->
            synchronized(lock) {
                cachedEntitlement = tokenObj.optString("entitlement", "").trim().ifEmpty { null }
                cachedAssertionJson = tokenObj.optString("assertionJson", "").trim().ifEmpty { null }
            }
        }
        val restoredPending = parsePersistedPendingFlow(rawPending)
        if (restoredPending != null) synchronized(lock) { if (pendingFlow == null) pendingFlow = restoredPending }
        else if (!rawPending.isNullOrBlank()) runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
        val meta = rawMeta?.takeIf { it.isNotBlank() }?.let { runCatching { JSONObject(it) }.getOrNull() }
        val accountId = meta?.optString("accountId", "")?.trim().orEmpty()
        if (accountId.isEmpty()) {
            if (restoredPending != null) {
                _accountSession.update { if (it.status == AccountSessionStatus.SIGNED_OUT) it.copy(status = AccountSessionStatus.SIGNING_IN, browserFlow = AccountBrowserFlow.OPEN) else it }
            }
            return
        }
        val (machines, memberMetas) = parseAccountMembers(meta!!.optJSONArray("machines"))
        synchronized(lock) {
            cachedMeshId = meta.optString("meshId", "").trim().ifEmpty { null }
            memberMetaByNodeId.clear()
            memberMetas.forEach { memberMetaByNodeId[it.nodeId] = it }
        }
        _accountSession.value = AccountSessionSnapshot(
            status = if (restoredPending != null) AccountSessionStatus.SIGNING_IN else AccountSessionStatus.SIGNED_IN,
            accountId = accountId,
            email = meta.optString("email", "").trim().ifEmpty { null },
            machines = mergeOnlineWorkspaceMachines(machines),
            roomState = if (machines.any { it.online }) AccountRoomState.CONNECTED else AccountRoomState.DISCONNECTED,
            browserFlow = if (restoredPending != null) AccountBrowserFlow.OPEN else AccountBrowserFlow.NONE,
        )
    }

    private fun parsePersistedPendingFlow(raw: String?): PendingSignInFlow? {
        val obj = raw?.takeIf { it.isNotBlank() }?.let { runCatching { JSONObject(it) }.getOrNull() } ?: return null
        val createdAtMs = obj.optLong("createdAtMs", 0L)
        val now = clockMs()
        if (createdAtMs <= 0L || now - createdAtMs > MobileOAuthContract.PENDING_OAUTH_FLOW_TTL_MS || createdAtMs - now > 60_000L) return null
        val verifier = obj.optString("codeVerifier", "").trim()
        val challenge = obj.optString("codeChallenge", "").trim()
        val method = obj.optString("codeChallengeMethod", "S256").trim().ifEmpty { "S256" }
        val state = obj.optString("state", "").trim()
        val deviceCode = obj.optString("deviceCode", "").trim()
        val authUrl = obj.optString("authUrl", "").trim()
        if (verifier.isEmpty() || challenge.isEmpty() || state.length < 16 || deviceCode.isEmpty() || authUrl.isEmpty()) return null
        // Recover phone Noise key lazily on callback instead of duplicating key material (P2 #5).
        return PendingSignInFlow(PkceSession(verifier, challenge, method, state), deviceCode, authUrl, "", createdAtMs)
    }

    private fun activePendingFlowLocked(): PendingSignInFlow? {
        val cur = pendingFlow ?: return null
        val now = clockMs()
        if (cur.createdAtMs > 0L && (now - cur.createdAtMs > MobileOAuthContract.PENDING_OAUTH_FLOW_TTL_MS || cur.createdAtMs - now > 60_000L)) {
            pendingFlow = null
            runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
            return null
        }
        return cur
    }

    private fun persistPendingFlow(flow: PendingSignInFlow) {
        val payload = JSONObject().put("codeVerifier", flow.pkce.codeVerifier).put("codeChallenge", flow.pkce.codeChallenge)
            .put("codeChallengeMethod", flow.pkce.codeChallengeMethod).put("state", flow.pkce.state)
            .put("deviceCode", flow.deviceCode).put("authUrl", flow.authUrl).put("createdAtMs", flow.createdAtMs).toString()
        runCatching { secretStore?.putString(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY, payload) }
    }

    private fun clearPendingFlow() {
        synchronized(lock) { pendingFlow = null }
        runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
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
            val authUrl = MobileOAuthContract.buildDirectPkceOAuthUrl(base, cleanProvider, redirectUri, pkce, userCode, allowLoopbackHttp)
            val flow = PendingSignInFlow(pkce, deviceCode, authUrl, identity.noiseKeyB64, clockMs())
            synchronized(lock) { pendingFlow = flow }
            persistPendingFlow(flow)
            if (!browserLauncher(authUrl)) {
                clearPendingFlow()
                val msg = sanitizeAccountError(IllegalStateException("ERR_NO_MATCHING_ACTIVITY"))
                _accountSession.update { it.copy(status = AccountSessionStatus.SIGNED_OUT, browserFlow = AccountBrowserFlow.NONE, error = msg) }
                return CoreActionResult.Unavailable(msg)
            }
            _accountSession.update { it.copy(status = AccountSessionStatus.SIGNING_IN, browserFlow = AccountBrowserFlow.OPEN, error = null) }
            CoreActionResult.Accepted
        } catch (t: Throwable) {
            val safe = sanitizeAccountError(t)
            _accountSession.update {
                it.copy(status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT, browserFlow = AccountBrowserFlow.NONE, error = safe)
            }
            CoreActionResult.Unavailable(safe)
        }
    }

    suspend fun continueAccountSignIn(): CoreActionResult {
        ensureHydrated()
        val existing = synchronized(lock) { activePendingFlowLocked() } ?: return beginAccountSignIn()
        if (!browserLauncher(existing.authUrl)) {
            val msg = sanitizeAccountError(IllegalStateException("ERR_NO_MATCHING_ACTIVITY"))
            _accountSession.update { it.copy(browserFlow = AccountBrowserFlow.PAUSED, error = msg) }
            return CoreActionResult.Unavailable(msg)
        }
        _accountSession.update { it.copy(status = AccountSessionStatus.SIGNING_IN, browserFlow = AccountBrowserFlow.OPEN, error = null) }
        return CoreActionResult.Accepted
    }

    suspend fun completeOAuthCallback(callbackUrl: String): CoreValueResult<CloudAccountSnapshot> {
        ensureHydrated()
        val active = synchronized(lock) { activePendingFlowLocked() }
            ?: return CoreValueResult.Failure("No active sign-in session is waiting for a callback.")
        val handoffCode = try {
            cloudAuthManager.verifyOAuthCallback(callbackUrl, redirectUri, active.pkce.state).code()
        } catch (err: FfiCloudAuthException.InvalidCallback) {
            val msg = err.providerError ?: err.message.orEmpty().ifBlank { "Invalid OAuth callback URL." }
            _accountSession.update { it.copy(browserFlow = AccountBrowserFlow.NONE, error = msg) }
            return CoreValueResult.Failure(msg)
        }
        return try {
            val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
            val redeemBody = JSONObject().put("deviceCode", active.deviceCode).put("handoffCode", handoffCode).put("codeVerifier", active.pkce.codeVerifier).toString()
            val redeemResp = httpTransport.postJson("$base/v1/device/complete-handoff", redeemBody)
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
            val tokenJson = JSONObject(withContext(ioDispatcher) { penPairing.pollDeviceToken(pollNoiseKeyB64, base, active.deviceCode) })
            if (tokenJson.optBoolean("pending", false)) {
                val msg = if (tokenJson.optBoolean("slowDown", false)) "Sign-in is still pending confirmation. Wait a moment and try again."
                else "Sign-in is still waiting for authorization to finish."
                _accountSession.update { it.copy(browserFlow = AccountBrowserFlow.PAUSED, error = msg) }
                return CoreValueResult.Failure(msg)
            }
            val accountId = tokenJson.optString("accountId", "").trim()
            val assertionJson = tokenJson.optString("assertionJson", "").trim()
            if (accountId.isEmpty() || assertionJson.isEmpty()) throw IllegalStateException("Sign-in response did not contain a valid verified assertion.")
            val email = tokenJson.optString("email", "").trim().ifEmpty { null }
            val meshId = tokenJson.optString("meshId", "").trim().ifEmpty { null }
            val entitlement = tokenJson.optString("entitlement", "").trim().ifEmpty { null }
            val (parsedMachines, memberMetas) = parseAccountMembers(tokenJson.optJSONArray("members") ?: tokenJson.optJSONArray("machines"))
            val machines = mergeOnlineWorkspaceMachines(parsedMachines)
            val nowMs = clockMs()
            val vaultAccess = tokenJson.optString("accessToken", "").trim().ifEmpty { entitlement.orEmpty() }
                .takeIf { it.isNotEmpty() && it.all { ch -> ch.code in 0x21..0x7E } } ?: "pen-session-$accountId"
            val vaultRefresh = tokenJson.optString("refreshToken", "").trim().takeIf { it.isNotEmpty() && it.all { ch -> ch.code in 0x21..0x7E } }
            val expiresAtMs = tokenJson.optLong("expiresAtMs", 0L).takeIf { it > 0L } ?: (nowMs + 86_400_000L)
            val dpopJkt = runCatching { cloudAuthManager.publicKeyThumbprint() }.getOrNull()
            cloudAuthManager.signIn(FfiCloudTokensInput(accountId, vaultAccess, vaultRefresh, expiresAtMs, dpopJkt), nowMs)
            synchronized(lock) {
                pendingFlow = null; cachedMeshId = meshId; cachedEntitlement = entitlement; cachedAssertionJson = assertionJson
                memberMetaByNodeId.clear(); memberMetas.forEach { memberMetaByNodeId[it.nodeId] = it }
            }
            runCatching { secretStore?.remove(MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY) }
            secretStore?.putString(
                MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY,
                JSONObject().put("accountId", accountId).put("assertionJson", assertionJson).put("updatedAtMs", nowMs).apply {
                    entitlement?.let { put("entitlement", it) }
                    dpopJkt?.let { put("dpopThumbprint", it) }
                }.toString(),
            )
            _accountSession.value = AccountSessionSnapshot(
                status = AccountSessionStatus.SIGNED_IN, accountId = accountId, email = email, machines = machines,
                roomState = if (machines.any { it.online }) AccountRoomState.CONNECTED else AccountRoomState.DISCONNECTED,
            )
            val pairing = pairingControllerProvider()
            for (member in memberMetas) {
                if (member.revoked) continue
                runCatching {
                    pairing.mergeCloudMachineMetadata(member.nodeId, member.name, member.noisePub, member.relays, member.direct)
                }
            }
            persistMetaLocked()
            CoreValueResult.Success(toCloudAccountSnapshot())
        } catch (t: Throwable) {
            val safe = sanitizeAccountError(t)
            clearPendingFlow()
            _accountSession.update {
                it.copy(status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT, browserFlow = AccountBrowserFlow.NONE, error = safe)
            }
            CoreValueResult.Failure(safe)
        }
    }

    fun cancelAccountSignIn(): CoreActionResult {
        clearPendingFlow()
        _accountSession.update {
            it.copy(status = if (it.accountId != null) AccountSessionStatus.SIGNED_IN else AccountSessionStatus.SIGNED_OUT, browserFlow = AccountBrowserFlow.NONE, busyMachineId = null, error = null)
        }
        return CoreActionResult.Accepted
    }

    suspend fun connectAccountMachine(nodeId: String): CoreActionResult {
        ensureHydrated()
        val trimmed = nodeId.trim()
        if (trimmed.isEmpty()) return CoreActionResult.Rejected("Missing machine node id.")
        val pairing = pairingControllerProvider()
        val memberMeta = synchronized(lock) { memberMetaByNodeId[trimmed] }
        val existingHost = pairing.allHosts().firstOrNull { it.nodeId == trimmed || it.environmentId == trimmed }
        if (existingHost != null) {
            if (memberMeta != null && !memberMeta.revoked) {
                runCatching {
                    pairing.mergeCloudMachineMetadata(memberMeta.nodeId, memberMeta.name, memberMeta.noisePub, memberMeta.relays, memberMeta.direct)
                }
            }
            val isRevoked = workspaceFlow.value.hosts.any { it.id == existingHost.environmentId && it.authExpired }
            if (!isRevoked) return onReconnectHost(existingHost.environmentId)
        }
        val current = _accountSession.value
        if (current.accountId == null) return CoreActionResult.Unavailable("Sign in to GOAT Cloud before connecting an account machine.")
        val assertionJson = synchronized(lock) { cachedAssertionJson }.orEmpty()
        if (assertionJson.isBlank()) return CoreActionResult.Unavailable("Sign in to GOAT Cloud again to refresh your account assertion.")
        if (memberMeta == null) return CoreActionResult.Unavailable("Machine connection details are not available yet. Refresh account machines.")
        if (memberMeta.noisePub.isBlank()) return CoreActionResult.Unavailable("Machine public key is missing; pair by QR code instead.")
        val machineName = current.machines.firstOrNull { it.nodeId == trimmed }?.name ?: memberMeta.name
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
            if (parsed.optBoolean("admitted", false)) {
                val envId = parsed.optString("environmentId", "").trim().ifEmpty { existingHost?.environmentId ?: memberMeta.nodeId }
                val deviceId = parsed.optString("deviceId", "").trim().ifEmpty { existingHost?.deviceId.orEmpty() }
                val label = parsed.optString("label", "").trim().ifEmpty { machineName }
                val upserted = pairing.upsertCloudAdmittedHost(
                    environmentId = envId,
                    nodeId = memberMeta.nodeId,
                    label = label,
                    remoteNoisePubB64 = memberMeta.noisePub,
                    deviceId = deviceId,
                    relays = relays,
                    direct = memberMeta.direct,
                )
                _accountSession.update { it.copy(status = AccountSessionStatus.SIGNED_IN, pendingApproval = null, busyMachineId = null, error = null) }
                return onReconnectHost(upserted.environmentId)
            } else {
                val requestId = parsed.optString("requestId", "").trim()
                val compactCode = parsed.optString("code", "").trim().filter { it in '0'..'9' }
                val resolvedName = parsed.optString("machineName", "").trim().ifEmpty { machineName }
                if (requestId.isEmpty() || compactCode.length != 6) throw IllegalStateException("Machine did not return a valid 6-digit approval code.")
                _accountSession.update {
                    it.copy(status = AccountSessionStatus.AWAITING_APPROVAL, pendingApproval = AccountPendingApproval(requestId, trimmed, resolvedName, compactCode), busyMachineId = null, error = null)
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
        synchronized(lock) { pendingFlow = null; cachedMeshId = null; cachedEntitlement = null; cachedAssertionJson = null; memberMetaByNodeId.clear(); hydrated = true }
        runCatching { cloudAuthManager.signOut() }
        listOf(MobileOAuthContract.CLOUD_TOKENS_SECRET_KEY, MobileOAuthContract.CLOUD_META_SECRET_KEY, MobileOAuthContract.PENDING_OAUTH_FLOW_SECRET_KEY)
            .forEach { key -> runCatching { secretStore?.remove(key) } }
        _accountSession.value = AccountSessionSnapshot()
        return CoreActionResult.Accepted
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

    private fun parseAccountMembers(arr: JSONArray?): Pair<List<AccountMachine>, List<CloudMemberMeta>> {
        val len = arr?.length() ?: 0
        val machines = ArrayList<AccountMachine>(len)
        val metas = ArrayList<CloudMemberMeta>(len)
        for (i in 0 until len) {
            val obj = arr?.optJSONObject(i) ?: continue
            val nodeId = obj.optString("nodeId", "").trim().ifEmpty { continue }
            val name = obj.optString("name", nodeId).trim().ifEmpty { nodeId }
            val revoked = obj.optBoolean("revoked", obj.has("revokedAt") && !obj.isNull("revokedAt"))
            machines += AccountMachine(nodeId, name, obj.optBoolean("online", false), revoked)
            metas += CloudMemberMeta(nodeId, name, obj.optString("noisePub", "").trim(), LiveGoatCoreClientProjections.parseStringList(obj.optJSONArray("relays")), LiveGoatCoreClientProjections.parseStringList(obj.optJSONArray("direct")), revoked)
        }
        return machines to metas
    }

    private fun persistMetaLocked() {
        val snap = _accountSession.value
        val accountId = snap.accountId ?: return
        val (meshId, memberCopy) = synchronized(lock) { cachedMeshId to memberMetaByNodeId.toMap() }
        val machinesArr = JSONArray().apply {
            for (m in snap.machines) {
                val extra = memberCopy[m.nodeId]
                put(
                    JSONObject().put("nodeId", m.nodeId).put("name", m.name).put("online", m.online).put("revoked", m.revoked).apply {
                        extra?.noisePub?.takeIf { it.isNotBlank() }?.let { put("noisePub", it) }
                        if (!extra?.relays.isNullOrEmpty()) put("relays", JSONArray(extra!!.relays))
                        if (!extra?.direct.isNullOrEmpty()) put("direct", JSONArray(extra!!.direct))
                    },
                )
            }
        }
        val meta = JSONObject().put("accountId", accountId).put("machines", machinesArr).apply {
            snap.email?.let { put("email", it) }
            meshId?.let { put("meshId", it) }
        }
        runCatching { secretStore?.putString(MobileOAuthContract.CLOUD_META_SECRET_KEY, meta.toString()) }
    }

    companion object {
        private fun launchSystemBrowser(context: Context?, url: String): Boolean = context != null && runCatching {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            true
        }.getOrDefault(false)
    }
}
