package si.goat.mobile.features.secrets

import java.security.MessageDigest
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.inbox.InboxSecretReply

enum class DirectPinStatus { NEW, CONFIRMED, CHANGED }

enum class SasPinResult { PINNED, KEY_CHANGED, STORAGE_FAILED, UNAVAILABLE }

/** What this phone remembers about each host between requests, in the encrypted store. It never holds a secret value. */
class SecretHostTrust(private val store: SecureSecretStore) {
    fun pinStatus(state: DirectSasVerificationState): DirectPinStatus {
        val pinned = store.getString(pinKey(state.hostId)) ?: return DirectPinStatus.NEW
        val same = MessageDigest.isEqual(pinned.toByteArray(Charsets.UTF_8), state.hostPublicKey.toByteArray(Charsets.UTF_8))
        return if (same) DirectPinStatus.CONFIRMED else DirectPinStatus.CHANGED
    }

    /** Confirms a host key by number. A different key for a known host is refused and never replaces the old one. */
    fun pin(state: DirectSasVerificationState): SasPinResult {
        if (state.digits == null || state.hostId.isBlank() || state.hostPublicKey.isBlank()) return SasPinResult.UNAVAILABLE
        return when (pinStatus(state)) {
            DirectPinStatus.CONFIRMED -> SasPinResult.PINNED
            DirectPinStatus.CHANGED -> SasPinResult.KEY_CHANGED
            DirectPinStatus.NEW ->
                if (store.putString(pinKey(state.hostId), state.hostPublicKey)) SasPinResult.PINNED else SasPinResult.STORAGE_FAILED
        }
    }

    /** A host that once offered sealing and then stops looks the same as someone in between hiding the offer. */
    fun hasOfferedSealing(hostId: String): Boolean = store.contains(sealingKey(hostId))

    fun rememberSealing(hostId: String) {
        if (!hasOfferedSealing(hostId)) store.putString(sealingKey(hostId), "1")
    }

    private fun pinKey(hostId: String) = "secretVault.directHostKey.v1.$hostId"
    private fun sealingKey(hostId: String) = "secretVault.sealingOffered.v1.$hostId"
}

/** Checks the signature of [SecretIntakeOffer], seals the reply for that host and sends the envelope. */
fun interface SecretEnvelopeSender {
    /** False when nothing was sent, for example because the signature is wrong or the person cancelled the prompt. */
    suspend fun send(offer: SecretIntakeOffer, reply: InboxSecretReply, reason: String): Boolean
}
