package si.goat.mobile.core.transport

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.library.projects.ApprovalSigner
import si.goat.mobile.features.library.projects.ApprovalSigningException
import si.goat.mobile.features.library.projects.QrApprovalTranscripts
import si.goat.mobile.features.secrets.ApprovalKey
import si.goat.mobile.features.secrets.approvalKey

/** How the pairing code reached this phone. Only the camera proves that the person stood in front of the computer. */
internal enum class PairingSource { CAMERA, LINK }

/** The approval key that a pairing registers at the computer, with the proof that this phone holds it. */
internal class PairingKeyProof(val signPub: String, val proof: String) {
    fun addTo(body: JSONObject) {
        body.put("signPub", signPub).put("signPubProof", proof)
    }

    companion object {
        /** The computer waits for the pairing request meanwhile, and its code expires. */
        private const val PROMPT_TIMEOUT_MS = 45_000L

        /**
         * Null when this phone has no strong biometrics or the person closed the prompt. Pairing then goes on without the key.
         * The host checks the proof over the bytes of [sasB64].
         */
        suspend fun create(signer: ApprovalSigner, noisePubB64: String, sasB64: String, reason: String): PairingKeyProof? = try {
            withTimeoutOrNull(PROMPT_TIMEOUT_MS) {
                attempt(signer, noisePubB64, sasB64, reason, mayMakeAnotherKey = true)
            }
        } catch (error: CancellationException) {
            throw error
        } catch (_: Exception) {
            null
        }

        private suspend fun attempt(
            signer: ApprovalSigner, noisePubB64: String, sasB64: String, reason: String, mayMakeAnotherKey: Boolean,
        ): PairingKeyProof? {
            val noisePub = ApprovalCodec.decode(noisePubB64)
            val sas = ApprovalCodec.decode(sasB64)
            require(noisePub.size == KEY_BYTES && sas.size == KEY_BYTES)
            val signPub = (approvalKey(signer, reason) as? ApprovalKey.Ready)?.signPub ?: return null
            val transcript = QrApprovalTranscripts.buildPhoneBindPairV1Transcript(noisePub, sas, ApprovalCodec.decode(signPub))
            val signed = signer.sign(ApprovalCodec.encode(transcript), reason)
            signed.getOrNull()?.let { return PairingKeyProof(signPub, it) }
            val error = signed.exceptionOrNull()
            if (error is CancellationException) throw error
            // After a change of fingerprints the signer drops the old key. Pairing is the place to replace it.
            val isGone = (error as? ApprovalSigningException)?.code in setOf("ERR_BIOMETRIC_INVALIDATED", "ERR_KEY_NOT_PROVISIONED")
            return if (isGone && mayMakeAnotherKey) attempt(signer, noisePubB64, sasB64, reason, mayMakeAnotherKey = false) else null
        }

        private const val KEY_BYTES = 32
    }
}
