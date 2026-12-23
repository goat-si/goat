package ai.trygoat.bridge.notify

import ai.trygoat.bridge.pairing.toHex
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * Hashes with a key that never leaves the phone. A host can compare two values and cannot find out what is behind one by trying
 * all short texts.
 */
class KeyedHash(key: ByteArray) {
    private val keySpec = SecretKeySpec(key, "HmacSHA256")

    /** Each part goes in with its length, so parts cannot run into each other. */
    fun of(vararg parts: String): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(keySpec)
        for (part in parts) {
            val bytes = part.toByteArray()
            mac.update((bytes.size.toString() + ":").toByteArray())
            mac.update(bytes)
        }
        return mac.doFinal()
    }

    /** The first eight bytes as 16 hexadecimal digits. */
    fun short(vararg parts: String): String = of(*parts).copyOf(8).toHex()

    fun full(vararg parts: String): String = of(*parts).toHex()
}
