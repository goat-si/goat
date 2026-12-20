package si.goat.mobile.features.library.projects

/** Paired phone identity is resolved locally for the selected node, never supplied by the QR broker. */
data class PhoneApprovalContext(
    val accountId: String,
    val meshId: String,
    val phoneId: String,
    val noisePub: String,
)

data class MeshApprovalRequest(
    val requestId: String,
    val challenge: String,
    val verifyCode: String,
    val devicePubKeyHash: String,
    val signature: String,
    val approvedAtMs: Long,
)

data class BindApprovalKeyRequest(
    val meshId: String,
    val pairingGen: Long,
    val signPub: String,
    val proof: String,
)

data class TempWebGrant(
    val grantId: String,
    val accountId: String,
    val meshId: String,
    val targetNodeId: String,
    val sessionId: String,
    val nonce: String,
    val origin: String,
    val webSignPub: String,
    val webNoisePub: String,
    val issuedAtMs: Long,
    val expiresAtMs: Long,
    val idleTimeoutMs: Long,
    val approverPhoneId: String,
    val approverSignPub: String,
    val browserLabel: String?,
    val ipRegion: String?,
    val sig: String? = null,
) {
    val v = 1
    val scope = "temporary_web_session"
}

data class TempWebApprovalRequest(
    val qrSessionId: String,
    val nonce: String,
    val numberMatch: String,
    val grant: TempWebGrant,
) {
    init {
        require(!grant.sig.isNullOrBlank())
        require(qrSessionId == grant.sessionId && nonce == grant.nonce)
    }
}
