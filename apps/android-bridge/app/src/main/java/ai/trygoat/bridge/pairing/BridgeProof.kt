package ai.trygoat.bridge.pairing

import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Base64
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/** Both sides prove that they know the pairing token without sending it. */
object BridgeProof {
    const val DEVICE_HEADER = "X-Goat-Bridge-Device"
    const val NONCE_HEADER = "X-Goat-Bridge-Nonce"
    const val PROOF_HEADER = "X-Goat-Bridge-Proof"

    private val random = SecureRandom()

    /** A host refuses a nonce it has seen, so every dial needs a new one. */
    fun newNonce(): String =
        Base64.getUrlEncoder().withoutPadding().encodeToString(ByteArray(32).also(random::nextBytes))

    fun device(token: String, deviceId: String, nonce: String): String = proof(token, "device|$deviceId|$nonce")

    fun host(token: String, deviceId: String, nonce: String): String = proof(token, "host|$deviceId|$nonce")

    fun matches(expected: String, actual: String?): Boolean =
        actual != null && MessageDigest.isEqual(expected.toByteArray(), actual.toByteArray())

    private fun proof(token: String, message: String): String {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(token.toByteArray(), "HmacSHA256"))
        return mac.doFinal(message.toByteArray()).toHex()
    }
}

fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it) }

