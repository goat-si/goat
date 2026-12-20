package si.goat.mobile.features.library.projects

import java.nio.ByteBuffer

/** Binary framing from packages/shared/src/qrApproval.ts. ByteBuffer defaults to big endian. */
internal object QrApprovalTranscripts {
    fun lp(value: String): ByteArray {
        val utf8 = value.toByteArray(Charsets.UTF_8)
        return ByteBuffer.allocate(4 + utf8.size).putInt(utf8.size).put(utf8).array()
    }

    fun uint64BE(value: Long): ByteArray {
        require(value in 0..9_007_199_254_740_991L) { "Expected a non-negative safe integer." }
        return ByteBuffer.allocate(8).putLong(value).array()
    }

    private fun key(bytes: ByteArray): ByteArray {
        require(bytes.size == 32) { "Expected a 32-byte public key." }
        return bytes
    }

    private fun concat(prefix: String, vararg parts: ByteArray): ByteArray {
        val tag = prefix.toByteArray(Charsets.UTF_8)
        val out = ByteBuffer.allocate(tag.size + parts.sumOf { it.size })
        out.put(tag)
        parts.forEach { out.put(it) }
        return out.array()
    }

    fun buildPhoneBindPairV1Transcript(
        noisePub: ByteArray,
        handshakeHash: ByteArray,
        signPub: ByteArray,
    ) = concat("goat2-phone-bind-pair/v1\u0000", key(noisePub), key(handshakeHash), key(signPub))

    fun buildPhoneBindSessionV1Transcript(
        meshId: String,
        phoneId: String,
        pairingGen: Long,
        noisePub: ByteArray,
        signPub: ByteArray,
    ) = concat(
        "goat2-phone-bind-session/v1\u0000",
        lp(meshId), lp(phoneId), uint64BE(pairingGen), key(noisePub), key(signPub),
    )

    fun buildMeshJoinApproveV1Transcript(
        mesh: MeshInspect,
        joinChallenge: String,
        verifyCode: String,
        approverPhoneId: String,
        approverSignPub: ByteArray,
        approvedAtMs: Long,
    ) = concat(
        "goat2-qr-mesh-join/v1\u0000",
        lp(mesh.meshId), lp(mesh.accountId), lp(mesh.approverNodeId), lp(mesh.requestId),
        lp(joinChallenge), uint64BE(mesh.qrExpiresAtMs),
        key(ApprovalCodec.decode(mesh.newDeviceSignPub)), key(ApprovalCodec.decode(mesh.newDeviceNoisePub)),
        lp(mesh.hostFingerprint), lp(verifyCode), lp(approverPhoneId), key(approverSignPub),
        uint64BE(approvedAtMs),
    )

    fun buildTempWebGrantV1Transcript(grant: TempWebGrant) = concat(
        "goat2-temp-web-grant/v1\u0000",
        lp(grant.accountId), lp(grant.meshId), lp(grant.targetNodeId), lp(grant.grantId),
        lp(grant.sessionId), lp(grant.nonce), lp(grant.origin),
        key(ApprovalCodec.decode(grant.webSignPub)), key(ApprovalCodec.decode(grant.webNoisePub)),
        lp(grant.scope), uint64BE(grant.issuedAtMs), uint64BE(grant.expiresAtMs),
        uint64BE(grant.idleTimeoutMs), lp(grant.approverPhoneId), key(ApprovalCodec.decode(grant.approverSignPub)),
    )
}
