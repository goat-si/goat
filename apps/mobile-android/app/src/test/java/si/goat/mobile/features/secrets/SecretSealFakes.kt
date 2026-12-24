package si.goat.mobile.features.secrets

import java.nio.ByteBuffer
import si.goat.mobile.core.ffi.CheckOpening
import si.goat.mobile.core.ffi.CheckedOffer
import si.goat.mobile.core.ffi.MachineKeys
import si.goat.mobile.core.ffi.OfferCheck
import si.goat.mobile.core.ffi.PhoneCheckRun
import si.goat.mobile.core.ffi.PinProvenance
import si.goat.mobile.core.ffi.PreparedSeal
import si.goat.mobile.core.ffi.SecretSealBridge
import si.goat.mobile.core.ffi.SecretSealException
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.library.projects.ApprovalSigner
import si.goat.mobile.features.library.projects.ApprovalSignerStatus
import si.goat.mobile.features.library.projects.ApprovalSigningException
import si.goat.mobile.features.library.projects.SigningProtection

internal class FakeKeystore(var writable: Boolean = true) : SecureSecretStore {
    val values = HashMap<String, String>()
    override fun getString(key: String) = values[key]
    override fun putString(key: String, value: String) = writable.also { if (it) values[key] = value }
    override fun remove(key: String) = writable && values.remove(key) != null
    override fun contains(key: String) = key in values
}

/** Follows the rules of machine_pin_is_valid and the checks of an offer, without any cryptography. */
internal class FakeSeal : SecretSealBridge {
    val events = mutableListOf<String>()
    var offerError: String? = null
    var checkError: String? = null
    var prepareError: String? = null
    var lastPlain: ByteBuffer? = null
    var plainText: String? = null
    var lastCheck: OfferCheck? = null
    var lastSaved: MachineKeys? = null
    var sessionKeys: Pair<String, String>? = null

    override fun pinIsValid(pin: MachineKeys, provenance: PinProvenance, target: MachineKeys, hub: MachineKeys?) =
        pin == target && target.isComplete && (hub == null || hub.environmentId != target.environmentId && hub.nodeId != target.nodeId)

    override fun verifyOffer(check: OfferCheck): CheckedOffer {
        lastCheck = check
        offerError?.let { throw SecretSealException(it) }
        return object : CheckedOffer {
            override fun prepare(deviceId: String, deviceSignPub: ByteArray, plain: ByteBuffer): PreparedSeal {
                check(plain.isDirect)
                events += "prepare $deviceId"
                lastPlain = plain
                plainText = ByteArray(plain.remaining()).also { plain.duplicate().get(it) }.toString(Charsets.UTF_8)
                prepareError?.let { throw SecretSealException(it) }
                return Prepared()
            }
            override fun close() = Unit
        }
    }

    private inner class Prepared : PreparedSeal {
        override fun bytesToSign() = byteArrayOf(1, 2, 3)
        override fun finish(signature: ByteArray, nowMs: Long): String { events += "finish"; return """{"ciphertext":"sealed"}""" }
        override fun discard() { events += "discard" }
        override fun close() = Unit
    }

    override fun startCheck(opening: CheckOpening, saved: MachineKeys, sessionNoisePubB64: String, phoneNoisePubB64: String, nowMs: Long): PhoneCheckRun {
        lastSaved = saved
        sessionKeys = sessionNoisePubB64 to phoneNoisePubB64
        checkError?.let { throw SecretSealException(it) }
        return object : PhoneCheckRun {
            override fun phoneNonceB64() = "phone-nonce"
            override fun code(hostNonceB64: String, nowMs: Long) = "482910"
            override fun confirmed(hostNonceB64: String, nowMs: Long) = saved
            override fun close() { events += "closed" }
        }
    }

    /** Every byte of the last value that was handed over. */
    fun plainIsWiped(): Boolean = lastPlain!!.let { plain -> (0 until plain.capacity()).all { plain.get(it) == 0.toByte() } }
}

internal class FakeSigner(var provisioned: Boolean = true, var biometrics: Boolean = true) : ApprovalSigner {
    val signed = mutableListOf<String>()
    var made = 0
    var error: String? = null
    var onSign: suspend () -> Unit = {}
    private val key get() = ApprovalCodec.encode(ByteArray(32) { made.toByte() })
    override fun status() = ApprovalSignerStatus(provisioned, biometrics, SigningProtection.SIMULATOR_MEMORY, if (provisioned) key else null)
    override suspend fun provision(reason: String): Result<ApprovalSignerStatus> {
        error?.let { return Result.failure(ApprovalSigningException(it, "")) }
        made++
        provisioned = true
        return Result.success(status())
    }
    override suspend fun sign(transcriptBase64Url: String, reason: String): Result<String> {
        signed += transcriptBase64Url
        onSign()
        error?.let { return Result.failure(ApprovalSigningException(it, "")) }
        return Result.success(ApprovalCodec.encode(ByteArray(64) { 7 }))
    }
}

internal val studioKeys = MachineKeys("env-studio", "node-studio", "noise-studio")
internal val miniKeys = MachineKeys("env-mini", "node-mini", "noise-mini")
