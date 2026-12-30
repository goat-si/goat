package si.goat.mobile.core.auth

import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectCloudAuthUniFfi
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.PenPairingDialRequest
import si.goat.mobile.core.ffi.PenPairingHttpResponse
import si.goat.mobile.core.ffi.PenPairingOpenedRecord
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.ffi.RustPenPairingServiceHandle
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.PenChannel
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
 * `DpopSignerBridge`, `SecretStoreBridge`, and `PenPairingService`.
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
        return runCatching { secretStore?.getString(key) }.getOrElse { throw mapErr(it) }
    }

    override fun setSecret(key: String, value: String) {
        if (key.isEmpty()) throw FfiSecretStoreError.InvalidKey()
        val store = secretStore ?: return
        if (!runCatching { store.putString(key, value) }.getOrElse { throw mapErr(it) }) throw FfiSecretStoreError.Storage()
    }

    override fun deleteSecret(key: String) {
        if (key.isEmpty()) throw FfiSecretStoreError.InvalidKey()
        val store = secretStore ?: return
        runCatching {
            store.remove(key)
            if (store.contains(key)) throw FfiSecretStoreError.Storage()
        }.getOrElse { throw (it as? FfiSecretStoreError ?: mapErr(it)) }
    }

    private fun mapErr(err: Throwable): FfiSecretStoreError =
        if (err is SecurityException) FfiSecretStoreError.Locked() else FfiSecretStoreError.Storage()
}

/**
 * Platform P-256 ES256 [RustDpopSignerBridge] using JCA `secp256r1` and normalizing ASN.1 DER
 * signatures to exact 64-byte compact IEEE P1363 `r || s` (parity with iOS `MobileCloudVault`).
 */
class AndroidDpopSigner(
    private val secretStore: SecureSecretStore?,
    private val keyStorageKey: String = DEFAULT_DPOP_KEY_STORAGE_KEY,
) : RustDpopSignerBridge {
    private val lock = Any()
    private var cachedKeyPair: KeyPair? = null

    override fun publicKeyJwk(): FfiDpopPublicJwk {
        val pub = loadOrCreateChecked().public as? ECPublicKey ?: throw FfiDpopSignerError.InvalidPublicKey()
        val x = toFixed32Unsigned(pub.w.affineX)
        val y = toFixed32Unsigned(pub.w.affineY)
        if (x.all { it == 0.toByte() } || y.all { it == 0.toByte() }) throw FfiDpopSignerError.InvalidPublicKey()
        return FfiDpopPublicJwk("EC", "P-256", b64UrlEncode(x), b64UrlEncode(y))
    }

    override fun signEs256(signingInput: ByteArray): ByteArray {
        if (signingInput.isEmpty()) throw FfiDpopSignerError.SigningFailed()
        val der = runCatching {
            Signature.getInstance("SHA256withECDSA").run { initSign(loadOrCreateChecked().private); update(signingInput); sign() }
        }.getOrElse { throw FfiDpopSignerError.SigningFailed() }
        return derEcdsaToCompactP1363(der) ?: throw FfiDpopSignerError.SigningFailed()
    }

    private fun loadOrCreateChecked(): KeyPair = try {
        synchronized(lock) {
            cachedKeyPair?.let { return it }
            val stored = secretStore?.let { s ->
                runCatching { s.getString(keyStorageKey) }.getOrElse {
                    throw if (it is SecurityException) FfiDpopSignerError.Locked() else FfiDpopSignerError.Unavailable()
                }
            }
            if (!stored.isNullOrBlank()) {
                val decoded = runCatching {
                    val o = JSONObject(stored); val kf = KeyFactory.getInstance("EC")
                    val priv = b64StandardDecode(o.getString("priv")) ?: return@runCatching null
                    val pub = b64StandardDecode(o.getString("pub")) ?: return@runCatching null
                    KeyPair(kf.generatePublic(X509EncodedKeySpec(pub)), kf.generatePrivate(PKCS8EncodedKeySpec(priv)))
                }.getOrNull() ?: throw FfiDpopSignerError.InvalidPublicKey()
                return decoded.also { cachedKeyPair = it }
            }
            val kp = KeyPairGenerator.getInstance("EC").run { initialize(ECGenParameterSpec("secp256r1"), SecureRandom()); generateKeyPair() }
            val encoded = JSONObject().put("priv", b64StandardEncode(kp.private.encoded)).put("pub", b64StandardEncode(kp.public.encoded)).toString()
            secretStore?.let { s ->
                val ok = runCatching { s.putString(keyStorageKey, encoded) }.getOrElse {
                    throw if (it is SecurityException) FfiDpopSignerError.Locked() else FfiDpopSignerError.Unavailable()
                }
                if (!ok) throw FfiDpopSignerError.Unavailable()
            }
            kp.also { cachedKeyPair = it }
        }
    } catch (err: FfiDpopSignerError) { throw err } catch (_: Throwable) { throw FfiDpopSignerError.Unavailable() }

    companion object {
        const val DEFAULT_DPOP_KEY_STORAGE_KEY: String = "goat.cloud.dpop-signing.v1"

        internal fun toFixed32Unsigned(value: BigInteger): ByteArray {
            val raw = value.toByteArray(); val out = ByteArray(32)
            val copyLen = minOf(raw.size, 32)
            System.arraycopy(raw, (raw.size - 32).coerceAtLeast(0), out, 32 - copyLen, copyLen)
            return out
        }

        internal fun derEcdsaToCompactP1363(der: ByteArray): ByteArray? {
            if (der.size < 8 || der[0] != 0x30.toByte()) return null
            var pos = 1; var seqLen = der[pos++].toInt() and 0xFF
            if ((seqLen and 0x80) != 0) { if ((seqLen and 0x7F) != 1 || pos >= der.size) return null; seqLen = der[pos++].toInt() and 0xFF }
            if (pos + seqLen != der.size) return null
            val r = readInt32(der, pos) ?: return null; val s = readInt32(der, r.second) ?: return null
            if (s.second != der.size || r.first.all { it == 0.toByte() } || s.first.all { it == 0.toByte() }) return null
            return ByteArray(64).apply { System.arraycopy(r.first, 0, this, 0, 32); System.arraycopy(s.first, 0, this, 32, 32) }
        }

        private fun readInt32(der: ByteArray, start: Int): Pair<ByteArray, Int>? {
            if (start + 2 > der.size || der[start] != 0x02.toByte()) return null
            val len = der[start + 1].toInt() and 0xFF; val end = start + 2 + len
            if (len == 0 || end > der.size || (der[start + 2].toInt() and 0x80) != 0) return null
            var off = start + 2; var rem = len
            while (rem > 1 && der[off] == 0.toByte()) { off++; rem-- }
            if (rem > 32) return null
            return ByteArray(32).also { System.arraycopy(der, off, it, 32 - rem, rem) } to end
        }
    }
}

/** Direct compile-time facade over Rust `PenPairingService` (`DirectCloudAuthUniFfi` + [NativeClientBridge]). */
class RustPenPairingServiceAdapter(private val bridge: NativeClientBridge) {
    fun compiledRelays(): List<String> = bridge.compiledRelays()
    fun newPenIdentity(): PenPhoneIdentityRecord =
        if (DirectCloudAuthUniFfi.defaultCloudAuthConfig() != null) {
            DirectCloudAuthUniFfi.newPenIdentity() ?: throw IllegalStateException("Rust Pen identity generation failed")
        } else {
            bridge.newPenIdentity()
        }
    fun identityFromNoiseKey(noiseKeyB64: String): PenPhoneIdentityRecord =
        if (DirectCloudAuthUniFfi.defaultCloudAuthConfig() != null) {
            DirectCloudAuthUniFfi.identityFromNoiseKey(noiseKeyB64) ?: throw IllegalArgumentException("Invalid Pen noise key")
        } else {
            bridge.identityFromNoiseKey(noiseKeyB64)
        }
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
    fun fetchAccountRoomKey(dial: PenPairingDialRequest): String =
        bridge.fetchAccountRoomKey(dial)
    fun pairReadFirstFrame(dial: PenPairingDialRequest, wsPath: String = "/ws", timeoutMs: Long = 10_000L): String =
        bridge.pairReadFirstFrame(dial, wsPath, timeoutMs)

    companion object {
        fun openStandaloneService(penChannel: PenChannel): RustPenPairingServiceHandle? =
            DirectCloudAuthUniFfi.createPenPairingService(penChannel)
    }
}

private const val B64_STD = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
private const val B64_URL = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_"

private fun encodeB64(bytes: ByteArray, alpha: String, pad: Boolean): String {
    if (bytes.isEmpty()) return ""
    val sb = StringBuilder(if (pad) ((bytes.size + 2) / 3) * 4 else (bytes.size * 4 + 2) / 3)
    var i = 0
    while (i < bytes.size) {
        val b0 = bytes[i++].toInt() and 0xFF
        val h1 = i < bytes.size; val b1 = if (h1) bytes[i++].toInt() and 0xFF else 0
        val h2 = i < bytes.size; val b2 = if (h2) bytes[i++].toInt() and 0xFF else 0
        sb.append(alpha[(b0 ushr 2) and 0x3F]).append(alpha[((b0 and 3) shl 4) or (b1 ushr 4)])
        if (h1) sb.append(alpha[((b1 and 0x0F) shl 2) or (b2 ushr 6)]) else if (pad) sb.append('=')
        if (h2) sb.append(alpha[b2 and 0x3F]) else if (pad) sb.append('=')
    }
    return sb.toString()
}

private fun decodeB64(input: String, url: Boolean): ByteArray? {
    val clean = if (url) input else input.filterNot { it == '\r' || it == '\n' }
    if (clean.isEmpty()) return ByteArray(0)
    var end = clean.length
    if (!url) {
        var pad = 0; while (end > 0 && clean[end - 1] == '=') { pad++; end-- }
        if (pad > 2 || (pad > 0 && clean.length % 4 != 0)) return null
    }
    if (end % 4 == 1) return null
    val out = ByteArray((end * 3) / 4); var idx = 0; var buf = 0; var bits = 0
    for (i in 0 until end) {
        val c = clean[i]
        val v = when {
            c in 'A'..'Z' -> c.code - 65; c in 'a'..'z' -> c.code - 71; c in '0'..'9' -> c.code + 4
            !url && c == '+' -> 62; !url && c == '/' -> 63; url && c == '-' -> 62; url && c == '_' -> 63
            else -> return null
        }
        buf = (buf shl 6) or v; bits += 6
        if (bits >= 8) { bits -= 8; out[idx++] = ((buf ushr bits) and 0xFF).toByte() }
    }
    return if (bits > 0 && (buf and ((1 shl bits) - 1)) != 0) null else out
}

internal fun b64StandardEncode(bytes: ByteArray): String = encodeB64(bytes, B64_STD, pad = true)
internal fun b64StandardDecode(input: String): ByteArray? = decodeB64(input, url = false)
internal fun b64UrlEncode(bytes: ByteArray): String = encodeB64(bytes, B64_URL, pad = false)
internal fun b64UrlDecode(input: String): ByteArray? = decodeB64(input, url = true)
internal fun sha256(bytes: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(bytes)
