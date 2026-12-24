package si.goat.mobile.core.ffi

import java.nio.ByteBuffer

/** How this phone came to know the keys of a computer. The account may name keys too, but that never makes a pin. */
enum class PinProvenance(val wire: String) {
    /** The camera scanned the code on the computer's screen, and pairing completed. */
    DIRECT_PAIRED("direct_paired"),

    /** A person compared six digits on both screens. */
    SAS_VERIFIED("sas_verified"),
    ;

    companion object {
        fun fromWire(raw: String?): PinProvenance? = entries.firstOrNull { it.wire == raw }
    }
}

/** The three facts that name one paired computer: its environment id, its Pen node id and its Noise key. */
data class MachineKeys(val environmentId: String, val nodeId: String, val noisePubB64: String) {
    val isComplete: Boolean get() = environmentId.isNotBlank() && nodeId.isNotBlank() && noisePubB64.isNotBlank()
}

/** The offer as the host sent it, and the request as this phone shows it. */
data class OfferCheck(
    val offerJson: String,
    /** From this phone's pin. Never from the offer, a list of computers or a hub. */
    val pinnedNodeId: String,
    val threadId: String,
    val requestId: String,
    val kind: String,
    val delivery: String?,
    val canonicalOrigin: String?,
    val nowMs: Long,
)

/** [code] is one of Rust's fixed names. Nothing the person typed can end up in it. */
class SecretSealException(val code: String) : Exception(code) {
    companion object {
        const val UNAVAILABLE = "Unavailable"
        const val EXPIRED = "Expired"
        const val OTHER_MACHINE = "OtherMachine"
    }
}

/** An offer that passed every check in Rust. Only this can seal. */
interface CheckedOffer : AutoCloseable {
    /** [plain] has to be a direct buffer. Rust reads it in place and keeps no copy. */
    fun prepare(deviceId: String, deviceSignPub: ByteArray, plain: ByteBuffer): PreparedSeal
}

/** A sealed value that still needs the signature of this phone. */
interface PreparedSeal : AutoCloseable {
    fun bytesToSign(): ByteArray

    /** Returns the envelope object as JSON. It works once. */
    fun finish(signature: ByteArray, nowMs: Long): String
    fun discard()
}

data class CheckOpening(val runId: String, val hostSignPubB64: String, val hostNoisePubB64: String, val commitB64: String)

/** The phone's side of one check with six digits. */
interface PhoneCheckRun : AutoCloseable {
    fun phoneNonceB64(): String
    fun code(hostNonceB64: String, nowMs: Long): String

    /** The keys to pin after the person said that the digits match. */
    fun confirmed(hostNonceB64: String, nowMs: Long): MachineKeys
}

/** The sealing and machine check calls of the Rust client core. Every call that fails throws [SecretSealException]. */
interface SecretSealBridge {
    /** False when the Rust library is missing, so nothing is sealed then. */
    fun pinIsValid(pin: MachineKeys, provenance: PinProvenance, target: MachineKeys, hub: MachineKeys?): Boolean
    fun verifyOffer(check: OfferCheck): CheckedOffer
    fun startCheck(opening: CheckOpening, saved: MachineKeys, sessionNoisePubB64: String, phoneNoisePubB64: String, nowMs: Long): PhoneCheckRun
}
