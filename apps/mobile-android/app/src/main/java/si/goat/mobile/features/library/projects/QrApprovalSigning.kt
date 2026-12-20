package si.goat.mobile.features.library.projects

import java.security.SecureRandom
import kotlinx.coroutines.CancellationException

internal fun generateWebGrantId(): String = ApprovalCodec.encode(ByteArray(16).also(SecureRandom()::nextBytes))

/** QrApprovalSheet.tsx submission and binding. Only the paired host supplies the phone context. */
internal class QrApprovalSigning(
    private val repository: CloudProjectsRepository,
    private val signer: ApprovalSigner,
    private val nowMs: () -> Long,
    private val grantId: () -> String,
    private val isCurrent: (QrApprovalUiState) -> Boolean,
) {
    private fun checkActive(qr: QrApprovalUiState) {
        if (!isCurrent(qr)) throw CancellationException("QR approval closed")
        val now = nowMs()
        val expiry = qr.mesh?.qrExpiresAtMs ?: requireNotNull(qr.web).expiresAtMs
        if (now / 1000 >= requireNotNull(qr.payload).expSec || now >= expiry) {
            throw ApprovalSigningException("qr_challenge_expired", "QR code expired.")
        }
    }

    private suspend fun context(qr: QrApprovalUiState, nodeId: String): PhoneApprovalContext {
        checkActive(qr)
        require(nodeId.isNotBlank())
        val ctx = repository.resolvePhoneApprovalContext(nodeId).getOrThrow()
        require(ctx.accountId.isNotBlank() && ctx.meshId.isNotBlank() && ctx.phoneId.isNotBlank())
        qr.mesh?.let {
            if (it.accountId != ctx.accountId || it.meshId != ctx.meshId) {
                throw ApprovalSigningException("ERR_APPROVAL_CONTEXT_MISMATCH", "")
            }
        }
        return ctx
    }

    /** apps/mobile/src/features/qr-approval/biometricGate.ts:122-138. */
    private suspend fun ensureProvisioned(qr: QrApprovalUiState, reason: String): String {
        val status = signer.status()
        checkActive(qr)
        if (!status.biometricAvailable || status.protection != SigningProtection.ANDROID_KEYSTORE_BIOMETRIC_AES) {
            throw ApprovalSigningException("ERR_BIOMETRIC_UNAVAILABLE", "Approval key unavailable.")
        }
        val effective = if (status.provisioned && !status.signPub.isNullOrBlank()) {
            status
        } else {
            signer.provision(reason).getOrThrow().also { checkActive(qr) }
        }
        val pub = effective.signPub
        val keySize = try {
            pub?.let { ApprovalCodec.decode(it).size }
        } catch (_: IllegalArgumentException) {
            null
        }
        if (!effective.provisioned || !effective.biometricAvailable ||
            effective.protection != SigningProtection.ANDROID_KEYSTORE_BIOMETRIC_AES ||
            pub == null || keySize != 32
        ) {
            throw ApprovalSigningException("ERR_BIOMETRIC_UNAVAILABLE", "Approval key unavailable.")
        }
        return pub
    }

    private suspend fun sign(qr: QrApprovalUiState, transcript: ByteArray, reason: String): String {
        checkActive(qr)
        val signature = signer.sign(ApprovalCodec.encode(transcript), reason).getOrThrow()
        checkActive(qr)
        if (signature.isBlank()) {
            throw ApprovalSigningException("ERR_SIGN_FAILED", "")
        }
        return signature
    }

    suspend fun approveMesh(qr: QrApprovalUiState, payload: ApproveQrPayload.MeshJoin, code: String) {
        val mesh = requireNotNull(qr.mesh)
        val ctx = context(qr, mesh.approverNodeId)
        val reason = QrVerification.approvalReason(payload)
        val pub = ensureProvisioned(qr, reason)
        val approvedAtMs = nowMs()
        val transcript = QrApprovalTranscripts.buildMeshJoinApproveV1Transcript(
            mesh, payload.joinChallenge, code, ctx.phoneId, ApprovalCodec.decode(pub), approvedAtMs,
        )
        val signature = sign(qr, transcript, reason)
        repository.approveMeshJoin(
            mesh.approverNodeId,
            MeshApprovalRequest(mesh.requestId, payload.joinChallenge, code, mesh.devicePubKeyHash, signature, approvedAtMs),
        ).getOrThrow()
    }

    suspend fun approveWeb(qr: QrApprovalUiState, payload: ApproveQrPayload.TempWeb, host: QrHostOption) {
        val web = requireNotNull(qr.web)
        val ctx = context(qr, host.nodeId)
        val reason = QrVerification.approvalReason(payload)
        val pub = ensureProvisioned(qr, reason)
        val issuedAtMs = nowMs()
        val grant = TempWebGrant(
            grantId = grantId(),
            accountId = ctx.accountId,
            meshId = ctx.meshId,
            targetNodeId = host.nodeId,
            sessionId = web.qrSessionId,
            nonce = payload.nonce,
            origin = web.origin,
            webSignPub = web.webSignPub,
            webNoisePub = web.webNoisePub,
            issuedAtMs = issuedAtMs,
            expiresAtMs = issuedAtMs + 2 * 60 * 60 * 1000L,
            idleTimeoutMs = 30 * 60 * 1000L,
            approverPhoneId = ctx.phoneId,
            approverSignPub = pub,
            browserLabel = web.browserLabel?.takeIf { it.isNotBlank() },
            ipRegion = web.ipRegion?.takeIf { it.isNotBlank() },
        )
        val transcript = QrApprovalTranscripts.buildTempWebGrantV1Transcript(grant)
        val signature = sign(qr, transcript, reason)
        repository.approveTempWeb(
            TempWebApprovalRequest(
                web.qrSessionId, payload.nonce, qr.code.filter { it in '0'..'9' }, grant.copy(sig = signature),
            ),
        ).getOrThrow()
    }

    suspend fun bind(qr: QrApprovalUiState, host: QrHostOption): ApprovalKeyBindResult {
        val ctx = context(qr, host.nodeId)
        suspend fun send(pairingGen: Long): Result<ApprovalKeyBindResult> {
            val pub = ensureProvisioned(qr, QrVerification.BIND_REASON)
            val transcript = QrApprovalTranscripts.buildPhoneBindSessionV1Transcript(
                ctx.meshId, ctx.phoneId, pairingGen, ApprovalCodec.decode(ctx.noisePub), ApprovalCodec.decode(pub),
            )
            val proof = sign(qr, transcript, QrVerification.BIND_REASON)
            return repository.requestApprovalKeyBinding(
                host.nodeId, BindApprovalKeyRequest(ctx.meshId, pairingGen, pub, proof),
            )
        }

        val first = send(0)
        val error = first.exceptionOrNull() as? ApprovalSigningException
        if (error?.code == "pairing_gen_mismatch" && error.pairingGen != null) {
            return send(error.pairingGen).getOrThrow()
        }
        return first.getOrThrow()
    }
}
