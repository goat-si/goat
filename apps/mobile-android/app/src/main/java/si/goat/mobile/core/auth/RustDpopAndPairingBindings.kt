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
import java.util.Base64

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
            .put("priv", Base64.getEncoder().encodeToString(generated.private.encoded))
            .put("pub", Base64.getEncoder().encodeToString(generated.public.encoded))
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
        val priv = kf.generatePrivate(PKCS8EncodedKeySpec(Base64.getDecoder().decode(obj.getString("priv"))))
        val pub = kf.generatePublic(X509EncodedKeySpec(Base64.getDecoder().decode(obj.getString("pub"))))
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

internal fun b64UrlEncode(bytes: ByteArray): String = Base64.getUrlEncoder().withoutPadding().encodeToString(bytes)
internal fun sha256(bytes: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(bytes)
