package si.goat.mobile.features.secrets

import java.security.MessageDigest
import kotlinx.coroutines.CancellationException
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.library.projects.ApprovalSigner
import si.goat.mobile.features.library.projects.ApprovalSigningException

/** Nothing calls this until the host accepts envelopes; the transcript layout is the host lane's draft. */
class BiometricEnvelopeSigner(private val signer: ApprovalSigner) {
    suspend fun sign(payload: SealedSecretEnvelopePayload, reason: String): Result<ByteArray> {
        try {
            val status = signer.status()
            if (!status.provisioned || status.signPub == null) return failure("ERR_APPROVAL_SIGNING_UNAVAILABLE")
            val key = try { ApprovalCodec.decode(status.signPub) } catch (_: Exception) { return failure("ERR_ENVELOPE_KEY_MISMATCH") }
            if (key.size != 32 || !MessageDigest.isEqual(payload.deviceKeyId, SealedSecretEnvelopePayload.deviceKeyId(key))) {
                return failure("ERR_ENVELOPE_KEY_MISMATCH")
            }
            val result = signer.sign(ApprovalCodec.encode(payload.deviceTranscript()), reason)
            val error = result.exceptionOrNull()
            if (error is CancellationException) throw error
            if (error != null) return Result.failure(error as? ApprovalSigningException ?: ApprovalSigningException("ERR_ENVELOPE_SIGNATURE", "Envelope signing failed"))
            val signature = try { ApprovalCodec.decode(result.getOrThrow()) } catch (_: Exception) { return failure("ERR_ENVELOPE_SIGNATURE") }
            return if (signature.size == 64) Result.success(signature) else failure("ERR_ENVELOPE_SIGNATURE")
        } catch (e: CancellationException) {
            throw e
        } catch (e: ApprovalSigningException) {
            return Result.failure(e)
        } catch (_: Exception) {
            return failure("ERR_ENVELOPE_SIGNATURE")
        }
    }

    private fun failure(code: String): Result<ByteArray> = Result.failure(ApprovalSigningException(code, code))
}
