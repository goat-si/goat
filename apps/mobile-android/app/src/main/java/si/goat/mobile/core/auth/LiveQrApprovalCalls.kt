package si.goat.mobile.core.auth

import org.json.JSONObject
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.ApprovalKeyBindResult
import si.goat.mobile.features.library.projects.ApproveQrPayload
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.MeshApprovalRequest
import si.goat.mobile.features.library.projects.MeshInspect
import si.goat.mobile.features.library.projects.PhoneApprovalContext
import si.goat.mobile.features.library.projects.QrHostOption
import si.goat.mobile.features.library.projects.QrVerification
import si.goat.mobile.features.library.projects.TempWebApprovalRequest
import si.goat.mobile.features.library.projects.WebInspect
import si.goat.mobile.features.library.projects.sanitizeAccountError

/**
 * Live QR Approval RPC client extracted from [LiveCloudAuthAndQrController] (1:1 with RN
 * `apps/mobile/src/features/qr-approval/qrApprovalClient.ts`).
 */
internal class LiveQrApprovalCalls(
    private val pairingControllerProvider: () -> LiveGoatCoreClientPairing,
    private val penHttp: LivePenHttp,
    private val httpTransport: CloudAuthHttpTransport,
    private val loginBaseUrl: String,
    private val allowLoopbackHttp: Boolean,
    private val ensureHydrated: () -> Unit,
    private val currentAccountId: () -> String?,
    private val cachedMeshId: () -> String?,
    private val updateCachedMeshId: (String) -> Unit,
) {
    suspend fun inspectMeshJoinQr(payload: ApproveQrPayload.MeshJoin): CoreValueResult<MeshInspect> {
        ensureHydrated()
        val host = resolveHostForNode(payload.approverNodeId)
            ?: return CoreValueResult.Failure("Approver computer '${payload.approverNodeId}' is not paired.", isUnavailable = true)
        val accountId = currentAccountId()?.trim()?.ifEmpty { null }
            ?: (resolvePhoneApprovalContext(payload.approverNodeId) as? CoreValueResult.Success)
                ?.value?.accountId?.trim()?.ifEmpty { null }
            ?: return CoreValueResult.Failure(
                "Account identity is unavailable for '${host.label}'. Sign in or check host account status.",
                isUnavailable = true,
            )
        val body = JSONObject()
            .put("requestId", payload.requestId)
            .put("challenge", payload.joinChallenge)
            .put("devicePubKeyHash", payload.pubKeyHash)
            .put("targetMeshId", payload.meshId)
            .put("accountId", accountId)
            .toString()
            .toByteArray(Charsets.UTF_8)
        return try {
            val (status, raw) = penHttp.post(host.environmentId, "/api/account/qr/mesh-join/inspect", "application/json", body)
            if (status !in 200..299) return CoreValueResult.Failure(extractSafeError(raw, "Mesh join inspect failed ($status)."))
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
            if (status in 200..299) CoreActionResult.Accepted
            else CoreActionResult.Rejected(extractQrError(raw, "Mesh join approval failed ($status)."))
        } catch (t: Throwable) {
            CoreActionResult.Unavailable(sanitizeAccountError(t))
        }
    }

    suspend fun requestApprovalKeyBinding(nodeId: String, body: BindApprovalKeyRequest): CoreValueResult<ApprovalKeyBindResult> {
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
                return CoreValueResult.Failure(extractQrError(raw, "Approval key binding failed ($status)."), errorCode = bindErrorCode(raw))
            }
            val state = JSONObject(raw).optString("state", "").trim()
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
        val roomKeyObj = runCatching { penHttp.get(host.environmentId, "/api/account/room-key") }.getOrNull()
            ?.takeIf { it.first in 200..299 }?.second?.let { runCatching { JSONObject(it) }.getOrNull() }
        var accountId = roomKeyObj?.optString("accountId", "")?.trim()?.ifEmpty { null }
        var meshId = roomKeyObj?.optString("meshId", "")?.trim()?.ifEmpty { null }

        var statusObj: JSONObject? = null
        if (accountId == null || meshId == null) {
            statusObj = runCatching { penHttp.get(host.environmentId, "/api/account/status") }.getOrNull()
                ?.takeIf { it.first in 200..299 }?.second?.let { runCatching { JSONObject(it) }.getOrNull() }
            if (accountId == null) {
                accountId = statusObj?.optJSONObject("account")?.optString("accountId", "")?.trim()?.ifEmpty { null }
                    ?: statusObj?.optString("accountId", "")?.trim()?.ifEmpty { null }
            }
            if (meshId == null) {
                meshId = statusObj?.optJSONObject("meshJoin")?.optString("meshId", "")?.trim()?.ifEmpty { null }
                    ?: statusObj?.optString("meshId", "")?.trim()?.ifEmpty { null }
            }
        }

        val resolvedAccountId = accountId ?: currentAccountId()?.trim()?.ifEmpty { null } ?: ""
        val resolvedMeshId = meshId ?: cachedMeshId() ?: ""
        if (resolvedMeshId.isNotEmpty()) updateCachedMeshId(resolvedMeshId)
        val phoneId = statusObj?.optString("phoneId", "")?.trim()?.ifEmpty { null } ?: host.deviceId.trim()
        val noisePub = identity.noisePubB64.trim()
        if (resolvedAccountId.isEmpty() || resolvedMeshId.isEmpty() || phoneId.isEmpty() || noisePub.isEmpty()) {
            return CoreValueResult.Failure("Phone approval context is incomplete for '${host.label}'.", isUnavailable = true)
        }
        return CoreValueResult.Success(
            PhoneApprovalContext(accountId = resolvedAccountId, meshId = resolvedMeshId, phoneId = phoneId, noisePub = noisePub),
        )
    }

    suspend fun inspectTempWebQr(payload: ApproveQrPayload.TempWeb): CoreValueResult<WebInspect> = try {
        val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
        val req = JSONObject()
            .put("qrSessionId", payload.session)
            .put("nonce", payload.nonce)
            .put("webPubKeyHash", payload.pubKeyHash)
            .toString()
        val resp = httpTransport.postJson("$base/v1/web/qr/inspect", req)
        when {
            MobileOAuthContract.isHtmlContentType(resp.contentType) ->
                CoreValueResult.Failure("Received an HTML page instead of the temporary web QR broker.")
            resp.status !in 200..299 ->
                CoreValueResult.Failure(extractQrError(resp.body, "Temporary web QR inspect failed (${resp.status})."))
            else -> parseTempWebInspect(JSONObject(resp.body), payload)
        }
    } catch (t: Throwable) {
        CoreValueResult.Failure(sanitizeAccountError(t), isUnavailable = true)
    }

    suspend fun approveTempWebQr(body: TempWebApprovalRequest): CoreActionResult = try {
        val base = MobileOAuthContract.sanitizeLoginBaseUrl(loginBaseUrl, allowLoopbackHttp)
        val g = body.grant
        val grantJson = JSONObject()
            .put("v", g.v).put("scope", g.scope).put("grantId", g.grantId)
            .put("accountId", g.accountId).put("meshId", g.meshId).put("targetNodeId", g.targetNodeId)
            .put("sessionId", g.sessionId).put("nonce", g.nonce).put("origin", g.origin)
            .put("webSignPub", g.webSignPub).put("webNoisePub", g.webNoisePub)
            .put("issuedAtMs", g.issuedAtMs).put("expiresAtMs", g.expiresAtMs)
            .put("idleTimeoutMs", g.idleTimeoutMs).put("approverPhoneId", g.approverPhoneId)
            .put("approverSignPub", g.approverSignPub)
            .apply {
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
        when {
            MobileOAuthContract.isHtmlContentType(resp.contentType) ->
                CoreActionResult.Unavailable("Received an HTML page instead of the temporary web QR broker.")
            resp.status in 200..299 -> CoreActionResult.Accepted
            else -> CoreActionResult.Rejected(extractQrError(resp.body, "Temporary web login approval failed (${resp.status})."))
        }
    } catch (t: Throwable) {
        CoreActionResult.Unavailable(sanitizeAccountError(t))
    }

    private fun parseTempWebInspect(rec: JSONObject, payload: ApproveQrPayload.TempWeb): CoreValueResult<WebInspect> {
        val origin = rec.optString("origin", payload.origin).trim()
        if (origin != payload.origin) return CoreValueResult.Failure(QrVerification.userMessage("origin_not_allowed", null))
        val webSignPub = rec.optString("webSignPub", "").trim()
        val webNoisePub = rec.optString("webNoisePub", "").trim()
        val webPubKeyHash = rec.optString("webPubKeyHash", payload.pubKeyHash).trim()
        if (webSignPub.isEmpty() || webNoisePub.isEmpty() || webPubKeyHash != payload.pubKeyHash ||
            !QrVerification.pubKeyHashMatches(webSignPub, webNoisePub, payload.pubKeyHash)
        ) {
            return CoreValueResult.Failure(QrVerification.userMessage("pubkey_hash_mismatch", null))
        }
        val computers = pairingControllerProvider().allHosts().map {
            QrHostOption(environmentId = it.environmentId, label = it.label, nodeId = it.nodeId)
        }
        val expiresAtMs = rec.optLong("expiresAtMs", 0L).takeIf { it > 0L } ?: (payload.expSec * 1000L)
        return CoreValueResult.Success(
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
    }

    private fun resolveHostForNode(nodeOrEnvId: String): PersistedPairedHost? {
        val trimmed = nodeOrEnvId.trim()
        if (trimmed.isEmpty()) return null
        return pairingControllerProvider().allHosts().firstOrNull { it.environmentId == trimmed || it.nodeId == trimmed }
    }

    companion object {
        /** The host's error name. A wrong pairing generation carries the right one after a colon. */
        internal fun bindErrorCode(rawBody: String): String? {
            val body = runCatching { JSONObject(rawBody) }.getOrNull() ?: return null
            val code = (body.opt("error") as? String)?.trim()?.takeIf { it.isNotEmpty() } ?: return null
            val generation = (body.opt("pairingGen") as? Number)?.toLong()
            return if (code == PAIRING_GEN_MISMATCH && generation != null) "$code:$generation" else code
        }

        internal const val PAIRING_GEN_MISMATCH = "pairing_gen_mismatch"

        internal fun extractSafeError(rawBody: String, fallback: String): String {
            val rec = runCatching { JSONObject(rawBody) }.getOrNull()
            val raw = rec?.optString("message", "")?.trim()?.ifEmpty { rec.optString("error", "").trim() }.orEmpty()
            return sanitizeAccountError(IllegalStateException(raw.ifEmpty { fallback }))
        }

        internal fun extractQrError(rawBody: String, fallback: String): String {
            val rec = runCatching { JSONObject(rawBody) }.getOrNull()
            val code = rec?.optString("error", "")?.trim()?.ifEmpty { null }
            val msg = rec?.optString("message", "")?.trim()?.ifEmpty { null }
            return QrVerification.userMessage(code, msg ?: fallback)
        }
    }
}
