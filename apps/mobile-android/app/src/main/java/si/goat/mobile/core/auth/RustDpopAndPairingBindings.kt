package si.goat.mobile.core.auth

import org.json.JSONObject
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.PenPairingDialRequest
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.core.ffi.PenPairingOpenedRecord
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.storage.SecureSecretStore
import java.math.BigInteger
import java.security.KeyFactory
import java.security.KeyPair
import java.security.KeyPairGenerator
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.Signature
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.security.spec.PKCS8EncodedKeySpec
import java.security.spec.X509EncodedKeySpec

/**
 * Zero-reflection, R8-safe platform bridges matching Rust UniFFI exports:
 * - `DpopSignerBridge` (`crates/goat2-client-ffi/src/dpop_signer_ffi.rs`)
 * - `SecretStoreBridge` (`crates/goat2-client-ffi/src/secret_store_ffi.rs`)
 * - `PenPairingService` (`crates/goat2-client-ffi/src/pen_pairing_ffi.rs`)
 */

data class FfiDpopPublicJwk(val kty: String, val crv: String, val x: String, val y: String)

sealed class FfiDpopSignerError(message: String) : Exception(message) {
    class Locked(reason: String = "platform DPoP signer is locked") : FfiDpopSignerError(reason)
    class Unavailable(reason: String = "platform DPoP signer is unavailable") : FfiDpopSignerError(reason)
    class InvalidPublicKey(reason: String = "platform DPoP public key is invalid") : FfiDpopSignerError(reason)
    class SigningFailed(reason: String = "platform DPoP ES256 signing failed") : FfiDpopSignerError(reason)
    class Unexpected(reason: String = "unexpected DPoP signer callback failure") : FfiDpopSignerError(reason)
}

interface RustDpopSignerBridge {
    fun publicKeyJwk(): FfiDpopPublicJwk
    fun signEs256(signingInput: ByteArray): ByteArray
}

sealed class FfiSecretStoreError(message: String) : Exception(message) {
    class Locked(reason: String = "platform secret store is locked") : FfiSecretStoreError(reason)
    class Unavailable(reason: String = "platform secret store is unavailable") : FfiSecretStoreError(reason)
    class InvalidKey(reason: String = "platform secret store rejected key") : FfiSecretStoreError(reason)
    class Storage(reason: String = "platform secret store operation failed") : FfiSecretStoreError(reason)
}

interface RustSecretStoreBridge {
    fun getSecret(key: String): String?
    fun setSecret(key: String, value: String)
    fun deleteSecret(key: String)
}

/** Platform `SecretStoreBridge` backed by [SecureSecretStore]. */
class AndroidSecretStoreBridge(private val secretStore: SecureSecretStore?) : RustSecretStoreBridge {
    override fun getSecret(key: String): String? {
        if (key.isEmpty()) throw FfiSecretStoreError.InvalidKey()
        return runCatching { secretStore?.getString(key) }.getOrElse { throw mapError(it) }
    }

    override fun setSecret(key: String, value: String) {
        if (key.isEmpty()) throw FfiSecretStoreError.InvalidKey()
        val store = secretStore ?: return
        val ok = runCatching { store.putString(key, value) }.getOrElse { throw mapError(it) }
        if (!ok) throw FfiSecretStoreError.Storage()
    }

    override fun deleteSecret(key: String) {
        if (key.isEmpty()) throw FfiSecretStoreError.InvalidKey()
        val store = secretStore ?: return
        runCatching {
            store.remove(key)
            if (store.contains(key)) throw FfiSecretStoreError.Storage()
        }.getOrElse { err ->
            if (err is FfiSecretStoreError) throw err else throw mapError(err)
        }
    }

    private fun mapError(err: Throwable): FfiSecretStoreError =
        if (err is SecurityException) FfiSecretStoreError.Locked() else FfiSecretStoreError.Storage()
}

/**
 * Platform P-256 ES256 [RustDpopSignerBridge] using `java.security` EC `secp256r1` and normalizing
 * ASN.1 DER signatures to exact 64-byte compact IEEE P1363 `r || s` (parity with iOS `MobileCloudVault`).
 */
class AndroidDpopSigner(
    private val secretStore: SecureSecretStore?,
    private val keyStorageKey: String = DEFAULT_DPOP_KEY_STORAGE_KEY,
) : RustDpopSignerBridge {
    private val lock = Any()
    private var cachedKeyPair: KeyPair? = null

    override fun publicKeyJwk(): FfiDpopPublicJwk {
        val kp = loadOrCreateChecked()
        val pub = kp.public as? ECPublicKey ?: throw FfiDpopSignerError.InvalidPublicKey()
        val xBytes = toFixed32Unsigned(pub.w.affineX)
        val yBytes = toFixed32Unsigned(pub.w.affineY)
        if (xBytes.all { it == 0.toByte() } || yBytes.all { it == 0.toByte() }) {
            throw FfiDpopSignerError.InvalidPublicKey()
        }
        return FfiDpopPublicJwk("EC", "P-256", b64UrlEncode(xBytes), b64UrlEncode(yBytes))
    }

    override fun signEs256(signingInput: ByteArray): ByteArray {
        if (signingInput.isEmpty()) throw FfiDpopSignerError.SigningFailed()
        val kp = loadOrCreateChecked()
        val der = runCatching {
            Signature.getInstance("SHA256withECDSA").run {
                initSign(kp.private)
                update(signingInput)
                sign()
            }
        }.getOrElse { throw FfiDpopSignerError.SigningFailed() }
        return derEcdsaToCompactP1363(der) ?: throw FfiDpopSignerError.SigningFailed()
    }

    private fun loadOrCreateChecked(): KeyPair = try {
        loadOrCreateKeyPair()
    } catch (err: FfiDpopSignerError) {
        throw err
    } catch (_: Throwable) {
        throw FfiDpopSignerError.Unavailable()
    }

    private fun loadOrCreateKeyPair(): KeyPair = synchronized(lock) {
        cachedKeyPair?.let { return it }
        val stored = secretStore?.let { store ->
            runCatching { store.getString(keyStorageKey) }.getOrElse {
                throw if (it is SecurityException) FfiDpopSignerError.Locked() else FfiDpopSignerError.Unavailable()
            }
        }
        if (!stored.isNullOrBlank()) {
            val decoded = decodeStoredKeyPair(stored) ?: throw FfiDpopSignerError.InvalidPublicKey()
            cachedKeyPair = decoded
            return decoded
        }
        val generated = KeyPairGenerator.getInstance("EC").run {
            initialize(ECGenParameterSpec("secp256r1"), SecureRandom())
            generateKeyPair()
        }
        val encoded = JSONObject()
            .put("priv", b64StandardEncode(generated.private.encoded))
            .put("pub", b64StandardEncode(generated.public.encoded))
            .toString()
        secretStore?.let { store ->
            val persisted = runCatching { store.putString(keyStorageKey, encoded) }.getOrElse {
                throw if (it is SecurityException) FfiDpopSignerError.Locked() else FfiDpopSignerError.Unavailable()
            }
            if (!persisted) throw FfiDpopSignerError.Unavailable()
        }
        cachedKeyPair = generated
        generated
    }

    private fun decodeStoredKeyPair(raw: String): KeyPair? = runCatching {
        val obj = JSONObject(raw)
        val kf = KeyFactory.getInstance("EC")
        val privBytes = b64StandardDecode(obj.getString("priv")) ?: return null
        val pubBytes = b64StandardDecode(obj.getString("pub")) ?: return null
        val priv = kf.generatePrivate(PKCS8EncodedKeySpec(privBytes))
        val pub = kf.generatePublic(X509EncodedKeySpec(pubBytes))
        KeyPair(pub, priv)
    }.getOrNull()

    companion object {
        const val DEFAULT_DPOP_KEY_STORAGE_KEY: String = "goat.cloud.dpop-signing.v1"

        internal fun toFixed32Unsigned(value: BigInteger): ByteArray {
            val raw = value.toByteArray()
            val out = ByteArray(32)
            val srcStart = (raw.size - 32).coerceAtLeast(0)
            val copyLen = minOf(raw.size, 32)
            System.arraycopy(raw, srcStart, out, 32 - copyLen, copyLen)
            return out
        }

        internal fun derEcdsaToCompactP1363(der: ByteArray): ByteArray? {
            if (der.size < 8 || der[0] != 0x30.toByte()) return null
            var pos = 1
            var seqLen = der[pos++].toInt() and 0xFF
            if ((seqLen and 0x80) != 0) {
                if ((seqLen and 0x7F) != 1 || pos >= der.size) return null
                seqLen = der[pos++].toInt() and 0xFF
            }
            if (pos + seqLen != der.size) return null
            val r = readDerInt32(der, pos) ?: return null
            val s = readDerInt32(der, r.second) ?: return null
            if (s.second != der.size || r.first.all { it == 0.toByte() } || s.first.all { it == 0.toByte() }) return null
            return ByteArray(64).apply {
                System.arraycopy(r.first, 0, this, 0, 32)
                System.arraycopy(s.first, 0, this, 32, 32)
            }
        }

        private fun readDerInt32(der: ByteArray, start: Int): Pair<ByteArray, Int>? {
            if (start + 2 > der.size || der[start] != 0x02.toByte()) return null
            val len = der[start + 1].toInt() and 0xFF
            val end = start + 2 + len
            if (len == 0 || end > der.size || (der[start + 2].toInt() and 0x80) != 0) return null
            var off = start + 2
            var rem = len
            while (rem > 1 && der[off] == 0.toByte()) { off++; rem-- }
            if (rem > 32) return null
            val out = ByteArray(32)
            System.arraycopy(der, off, out, 32 - rem, rem)
            return out to end
        }
    }
}

/**
 * Direct compile-time facade over Rust `PenPairingService` (`crates/goat2-client-ffi/src/pen_pairing_ffi.rs`).
 * // BETA7_DIRECT_UNIFFI_BIND: bind directly to `expo.modules.goatpenrs.core.PenPairingService`.
 */
class RustPenPairingServiceAdapter(private val bridge: NativeClientBridge) {
    fun compiledRelays(): List<String> = bridge.compiledRelays()
    fun newPenIdentity(): PenPhoneIdentityRecord = bridge.newPenIdentity()
    fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord = bridge.identityFromNoiseKey(noiseKeyB64)
    fun pairOpen(dial: PenPairingDialRequest, inviteSecretB64: String): PenPairingOpenedRecord = bridge.pairOpen(dial, inviteSecretB64)
    fun pairRequest(pairingId: String, method: String, path: String, body: String, timeoutMs: Long = 25_000L): PenPairingHttpResponse =
        bridge.pairRequest(pairingId, method, path, body, timeoutMs)
    fun pairClose(pairingId: String) = bridge.pairClose(pairingId)
    fun startDeviceLogin(noiseKeyB64: String, loginUrl: String, provider: String, deviceName: String): String =
        bridge.startDeviceLogin(noiseKeyB64, loginUrl, provider, deviceName)
    fun pollDeviceToken(noiseKeyB64: String, loginUrl: String, deviceCode: String): String =
        bridge.pollDeviceToken(noiseKeyB64, loginUrl, deviceCode)
    fun requestAccountPhoneAdmit(dial: PenPairingDialRequest, assertionJson: String, deviceName: String, platform: String = "android"): String =
        bridge.requestAccountPhoneAdmit(dial, assertionJson, deviceName, platform)
}

private const val B64_STD_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
private const val B64_URL_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"

/** Pure-Kotlin RFC 4648 Base64 encoder (safe on Android API 24-25 and JVM unit tests). */
private fun encodeBase64Internal(bytes: ByteArray, alphabet: String, pad: Boolean): String {
    if (bytes.isEmpty()) return ""
    val outLen = if (pad) ((bytes.size + 2) / 3) * 4 else (bytes.size * 4 + 2) / 3
    val sb = StringBuilder(outLen)
    var i = 0
    while (i < bytes.size) {
        val b0 = bytes[i++].toInt() and 0xFF
        val has1 = i < bytes.size
        val b1 = if (has1) bytes[i++].toInt() and 0xFF else 0
        val has2 = i < bytes.size
        val b2 = if (has2) bytes[i++].toInt() and 0xFF else 0
        sb.append(alphabet[(b0 ushr 2) and 0x3F])
        sb.append(alphabet[((b0 and 0x03) shl 4) or ((b1 ushr 4) and 0x0F)])
        if (has1) sb.append(alphabet[((b1 and 0x0F) shl 2) or ((b2 ushr 6) and 0x03)]) else if (pad) sb.append('=')
        if (has2) sb.append(alphabet[b2 and 0x3F]) else if (pad) sb.append('=')
    }
    return sb.toString()
}

/** Pure-Kotlin RFC 4648 Base64/Base64Url decoder (safe on Android API 24-25 and JVM unit tests). */
private fun decodeBase64Internal(input: String, urlSafe: Boolean): ByteArray? {
    val clean = if (urlSafe) input else input.filterNot { it == '\r' || it == '\n' }
    if (clean.isEmpty()) return ByteArray(0)
    var end = clean.length
    if (!urlSafe) {
        var padCount = 0
        while (end > 0 && clean[end - 1] == '=') {
            padCount++
            end--
        }
        if (padCount > 2 || (padCount > 0 && clean.length % 4 != 0)) return null
    }
    if (end % 4 == 1) return null
    val out = ByteArray((end * 3) / 4)
    var outIdx = 0
    var buffer = 0
    var bits = 0
    for (i in 0 until end) {
        val ch = clean[i]
        val v = when {
            ch in 'A'..'Z' -> ch.code - 'A'.code
            ch in 'a'..'z' -> ch.code - 'a'.code + 26
            ch in '0'..'9' -> ch.code - '0'.code + 52
            !urlSafe && ch == '+' -> 62
            !urlSafe && ch == '/' -> 63
            urlSafe && ch == '-' -> 62
            urlSafe && ch == '_' -> 63
            else -> return null
        }
        buffer = (buffer shl 6) or v
        bits += 6
        if (bits >= 8) {
            bits -= 8
            out[outIdx++] = ((buffer ushr bits) and 0xFF).toByte()
        }
    }
    if (bits > 0 && (buffer and ((1 shl bits) - 1)) != 0) return null
    return out
}

internal fun b64StandardEncode(bytes: ByteArray): String = encodeBase64Internal(bytes, B64_STD_ALPHABET, pad = true)
internal fun b64StandardDecode(input: String): ByteArray? = decodeBase64Internal(input, urlSafe = false)
internal fun b64UrlEncode(bytes: ByteArray): String = encodeBase64Internal(bytes, B64_URL_ALPHABET, pad = false)
internal fun b64UrlDecode(input: String): ByteArray? = decodeBase64Internal(input, urlSafe = true)
internal fun sha256(bytes: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(bytes)
