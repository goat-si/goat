package si.goat.mobile.features.library.projects

import java.security.MessageDigest

data class QrHostOption(
    val environmentId: String,
    val label: String,
    val nodeId: String,
)

data class MeshInspect(
    val deviceName: String,
    val os: String?,
    val observedIp: String?,
    val region: String?,
    val email: String?,
    val hostFingerprint: String,
    val qrExpiresAtMs: Long,
    val requestId: String,
    val meshId: String,
    val accountId: String,
    val approverNodeId: String,
    val devicePubKeyHash: String,
    val newDeviceSignPub: String,
    val newDeviceNoisePub: String,
) {
    val expiresAtMs get() = qrExpiresAtMs
    val account get() = email
    val network get() = listOfNotNull(observedIp, region).joinToString(" · ").ifBlank { null }

    fun matches(payload: ApproveQrPayload.MeshJoin): Boolean =
        requestId == payload.requestId && meshId == payload.meshId && approverNodeId == payload.approverNodeId &&
            accountId.isNotBlank() && hostFingerprint.isNotBlank() && devicePubKeyHash == payload.pubKeyHash &&
            QrVerification.pubKeyHashMatches(newDeviceSignPub, newDeviceNoisePub, payload.pubKeyHash)
}

data class WebInspect(
    val origin: String,
    val browserLabel: String?,
    val ipRegion: String?,
    val computers: List<QrHostOption>,
    val expiresAtMs: Long,
    val qrSessionId: String,
    val webSignPub: String,
    val webNoisePub: String,
    val webPubKeyHash: String,
) {
    val browser get() = browserLabel
    val network get() = ipRegion

    fun matches(payload: ApproveQrPayload.TempWeb): Boolean =
        qrSessionId == payload.session && webPubKeyHash == payload.pubKeyHash &&
            QrVerification.pubKeyHashMatches(webSignPub, webNoisePub, payload.pubKeyHash)
}

/**
 * Verification codes, pinned key hash, and sheet error copy.
 * biometricGate.ts:86-108, QrApprovalSheet.tsx:112-143.
 * SHA-256 is java.security.MessageDigest. base64url is hand-rolled for minSdk 24.
 */
object QrVerification {
    fun normalizeMeshCode(raw: String): String? {
        val digits = raw.filter { it in '0'..'9' }
        if (digits.length != 6) return null
        return digits.substring(0, 3) + " " + digits.substring(3)
    }

    fun isValidWebMatch(raw: String): Boolean = raw.count { it in '0'..'9' } == 2

    fun pubKeyHashMatches(signPubB64Url: String, noisePubB64Url: String, expectedHash: String): Boolean {
        val sign = try {
            ApprovalCodec.decode(signPubB64Url)
        } catch (error: IllegalArgumentException) {
            return false
        }
        val noise = try {
            ApprovalCodec.decode(noisePubB64Url)
        } catch (error: IllegalArgumentException) {
            return false
        }
        if (sign.size != 32 || noise.size != 32) return false
        val input = ByteArray(65)
        sign.copyInto(input, destinationOffset = 0)
        input[32] = 0
        noise.copyInto(input, destinationOffset = 33)
        val digest = MessageDigest.getInstance("SHA-256").digest(input)
        return ApprovalCodec.encode(digest) == expectedHash
    }

    fun userMessage(code: String?, message: String?): String {
        when (code) {
            "qr_challenge_expired", "challenge_expired" ->
                return "This QR code expired. Show a fresh QR code and scan again."
            "qr_challenge_burned", "challenge_burned" ->
                return "This QR code was canceled after an incorrect code. Show a new QR code and try again."
            "rate_limited" ->
                return "Too many QR approval attempts. Wait a few minutes and try again."
            "invalid_verify_code" ->
                return "The 6-digit code did not match. Show a new QR code and try again."
            "conflict_non_solo" ->
                return "That computer already belongs to another mesh or has paired devices."
            "origin_not_allowed" ->
                return "This website origin is not allowed for temporary web login."
            "pubkey_hash_mismatch" ->
                return "The device keys from the server did not match the scanned QR code."
            "approval_sign_key_required" ->
                return BIND_REQUIRED
            "ERR_BIOMETRIC_CANCELLED" ->
                return "Biometric confirmation was canceled."
            "ERR_BIOMETRIC_UNAVAILABLE" ->
                return "Face ID or device biometrics must be enabled to approve."
            "ERR_BIOMETRIC_INVALIDATED" ->
                return if (message.isNullOrBlank()) {
                    "Biometric enrollment changed; re-bind approval key"
                } else {
                    message
                }
        }
        return if (message.isNullOrBlank()) "Could not complete approval." else message
    }

    /** QrApprovalSheet.tsx:665-690: max 6 digits for mesh (optional space), max 2 digits for web. */
    fun limitCodeInput(raw: String, isMesh: Boolean): String {
        val maxDigits = if (isMesh) 6 else 2
        val out = StringBuilder(raw.length)
        var digits = 0
        var hasSpace = false
        for (ch in raw) {
            when {
                ch in '0'..'9' -> if (digits < maxDigits) {
                    out.append(ch)
                    digits++
                }
                ch == ' ' && !hasSpace && digits > 0 && digits < maxDigits -> {
                    out.append(ch)
                    hasSpace = true
                }
            }
        }
        return out.toString()
    }

    fun approvalReason(payload: ApproveQrPayload): String = when (payload) {
        is ApproveQrPayload.MeshJoin -> "Approve new computer joining your GOAT 2 mesh"
        is ApproveQrPayload.TempWeb -> "Approve read-only temporary web session on GOAT 2"
    }

    /** QrApprovalSheet.tsx:397, the biometric reason for the one-time key pin. */
    const val BIND_REASON = "Confirm your biometric approval key for GOAT 2"

    /** QrApprovalSheet.tsx:701. */
    const val BIND_TITLE = "Bind phone approval key"

    /** QrApprovalSheet.tsx:129. */
    const val BIND_REQUIRED = "Confirm this phone's biometric approval key on your computer first."

    /** QrApprovalSheet.tsx:704-710. Machine is the selected computer's label. */
    fun bindBody(machine: String, pendingOnDesktop: Boolean): String = if (pendingOnDesktop) {
        "Confirm the key binding request on " + machine + ", then tap Retry approval below."
    } else {
        "Before this phone can sign approvals, register its biometric approval key on " + machine + " and confirm once on Desktop."
    }

    fun bindButtonLabel(binding: Boolean): String =
        if (binding) "Requesting…" else "Request approval key binding"
}

enum class SigningProtection { ANDROID_KEYSTORE_BIOMETRIC_AES, SIMULATOR_MEMORY, UNAVAILABLE }

data class ApprovalSignerStatus(
    val provisioned: Boolean,
    val biometricAvailable: Boolean,
    val protection: SigningProtection,
    val signPub: String? = null,
)

class ApprovalSigningException(
    val code: String,
    message: String,
    val pairingGen: Long? = null,
) : Exception(message)

interface ApprovalSigner {
    fun status(): ApprovalSignerStatus
    suspend fun provision(reason: String): Result<ApprovalSignerStatus> = Result.failure(
        ApprovalSigningException(
            code = "ERR_APPROVAL_SIGNING_UNAVAILABLE",
            message = "ERR_APPROVAL_SIGNING_UNAVAILABLE: this build has no approval signing module",
        ),
    )
    suspend fun reset(): Result<Unit> = Result.success(Unit)
    suspend fun sign(transcriptBase64Url: String, reason: String): Result<String>
}

/** A build without the native module signs nothing and never mints a replacement key. approvalSigning.ts:65-78. */
object UnavailableApprovalSigner : ApprovalSigner {
    override fun status(): ApprovalSignerStatus = ApprovalSignerStatus(
        provisioned = false,
        biometricAvailable = false,
        protection = SigningProtection.UNAVAILABLE,
    )

    override suspend fun provision(reason: String): Result<ApprovalSignerStatus> = Result.failure(
        ApprovalSigningException(
            code = "ERR_APPROVAL_SIGNING_UNAVAILABLE",
            message = "ERR_APPROVAL_SIGNING_UNAVAILABLE: this build has no approval signing module",
        ),
    )

    override suspend fun reset(): Result<Unit> = Result.success(Unit)

    override suspend fun sign(transcriptBase64Url: String, reason: String): Result<String> =
        Result.failure(
            ApprovalSigningException(
                code = "ERR_APPROVAL_SIGNING_UNAVAILABLE",
                message = "ERR_APPROVAL_SIGNING_UNAVAILABLE: this build has no approval signing module",
            ),
        )
}

internal object ApprovalCodec {
    private const val ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"

    fun encode(bytes: ByteArray): String {
        val out = StringBuilder()
        var index = 0
        while (index + 2 < bytes.size) {
            val b0 = bytes[index].toInt() and 0xFF
            val b1 = bytes[index + 1].toInt() and 0xFF
            val b2 = bytes[index + 2].toInt() and 0xFF
            val triple = (b0 shl 16) or (b1 shl 8) or b2
            out.append(ALPHABET[(triple ushr 18) and 63])
            out.append(ALPHABET[(triple ushr 12) and 63])
            out.append(ALPHABET[(triple ushr 6) and 63])
            out.append(ALPHABET[triple and 63])
            index += 3
        }
        val remaining = bytes.size - index
        if (remaining == 1) {
            val b0 = bytes[index].toInt() and 0xFF
            out.append(ALPHABET[(b0 ushr 2) and 63])
            out.append(ALPHABET[(b0 shl 4) and 63])
        } else if (remaining == 2) {
            val b0 = bytes[index].toInt() and 0xFF
            val b1 = bytes[index + 1].toInt() and 0xFF
            val pair = (b0 shl 8) or b1
            out.append(ALPHABET[(pair ushr 10) and 63])
            out.append(ALPHABET[(pair ushr 4) and 63])
            out.append(ALPHABET[(pair shl 2) and 63])
        }
        return out.toString()
    }

    fun decode(raw: String): ByteArray {
        val clean = raw.trim().trimEnd('=')
        if (clean.isEmpty() || clean.length % 4 == 1) {
            throw IllegalArgumentException("Invalid base64url encoding")
        }
        val lookup = IntArray(128) { -1 }
        ALPHABET.forEachIndexed { position, ch -> lookup[ch.code] = position }
        val outLen = (clean.length * 3) / 4
        val out = ByteArray(outLen)
        var outIdx = 0
        var index = 0
        while (index < clean.length) {
            if (index + 1 >= clean.length) throw IllegalArgumentException("Invalid base64url encoding")
            val c0 = clean[index].code
            val c1 = clean[index + 1].code
            val v0 = if (c0 < 128) lookup[c0] else -1
            val v1 = if (c1 < 128) lookup[c1] else -1
            if (v0 < 0 || v1 < 0) throw IllegalArgumentException("Invalid base64url character")
            val c2 = if (index + 2 < clean.length) clean[index + 2].code else -1
            val c3 = if (index + 3 < clean.length) clean[index + 3].code else -1
            val v2 = if (c2 >= 0) (if (c2 < 128) lookup[c2] else -1) else -1
            val v3 = if (c3 >= 0) (if (c3 < 128) lookup[c3] else -1) else -1
            if ((c2 >= 0 && v2 < 0) || (c3 >= 0 && v3 < 0)) {
                throw IllegalArgumentException("Invalid base64url character")
            }
            val triple = (v0 shl 18) or (v1 shl 12) or ((if (v2 >= 0) v2 else 0) shl 6) or (if (v3 >= 0) v3 else 0)
            out[outIdx] = ((triple ushr 16) and 0xFF).toByte()
            outIdx += 1
            if (v2 >= 0 && outIdx < outLen) {
                out[outIdx] = ((triple ushr 8) and 0xFF).toByte()
                outIdx += 1
            }
            if (v3 >= 0 && outIdx < outLen) {
                out[outIdx] = (triple and 0xFF).toByte()
                outIdx += 1
            }
            index += 4
        }
        return out
    }
}
