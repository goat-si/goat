package si.goat.mobile.features.secrets

import java.nio.ByteBuffer
import kotlinx.coroutines.CancellationException
import org.json.JSONObject
import si.goat.mobile.core.ffi.CheckedOffer
import si.goat.mobile.core.ffi.MachineKeys
import si.goat.mobile.core.ffi.OfferCheck
import si.goat.mobile.core.ffi.SecretSealBridge
import si.goat.mobile.core.ffi.SecretSealException
import si.goat.mobile.core.transport.MachinePinStore
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.library.projects.ApprovalCodec
import si.goat.mobile.features.library.projects.ApprovalSigner
import si.goat.mobile.features.library.projects.ApprovalSigningException
import si.goat.mobile.features.threads.detail.encodeSecretAnswerJson

/** Both ends of a way through a hub, from this phone's own records. Nothing in here comes from a hub or an offer. */
data class SealingRoute(
    /** The paired computer with exactly the environment id that the calls name, or null when there is none. */
    val target: MachineKeys?,
    val hub: MachineKeys,
    /** This phone's id at the hub. The envelope carries it. */
    val phoneIdAtHub: String,
)

/** Whether an answer can be sealed on one way, and what is missing when it cannot. */
enum class SealingState {
    /** A direct connection, or a build that cannot seal. */
    NOT_NEEDED,

    /** No person confirmed the keys of the target on this phone. */
    NOT_CONFIRMED,
    HUB_IS_TARGET,

    /** The target is confirmed and sent no offer. The hub does not know this phone's key, or the target is older. */
    NO_OFFER,

    /** This phone lost its key, for example because a fingerprint was added. */
    NO_KEY,
    OFFER_REFUSED,
    READY,
}

sealed interface SealedSendResult {
    data object Sent : SealedSendResult

    /** The envelope did not leave this phone, or the computer said that it did not take it. */
    data class NotSent(val reason: Reason) : SealedSendResult

    /** The envelope left and nobody said what became of it. It must not be sent again. */
    data object Unclear : SealedSendResult

    enum class Reason { REFERENCE, CANCELLED, KEY_REPLACED, EXPIRED, NOT_CONNECTED, REFUSED }
}

/** Seals an answer for the computer that asked. The hub in between only passes the envelope on. */
interface SecretEnvelopeSender {
    fun state(path: SecretAnswerPath, request: SecretOfferBinding?, offer: SecretIntakeOffer?): SealingState

    /** [mayLeave] is asked once, right before the envelope goes out. */
    suspend fun send(
        path: SecretAnswerPath, request: SecretOfferBinding, offer: SecretIntakeOffer, reply: InboxSecretReply, reason: String, mayLeave: () -> Boolean,
    ): SealedSendResult
}

internal class SealedSecretSender(
    private val seal: SecretSealBridge,
    private val pins: MachinePinStore,
    private val signer: ApprovalSigner,
    /** Sends one envelope over the way that was checked. */
    private val deliver: suspend (path: SecretAnswerPath, requestId: String, envelope: JSONObject) -> SealedSendResult,
    private val nowMs: () -> Long = System::currentTimeMillis,
) : SecretEnvelopeSender {

    override fun state(path: SecretAnswerPath, request: SecretOfferBinding?, offer: SecretIntakeOffer?): SealingState {
        if (path.hub == null) return SealingState.NOT_NEEDED
        val route = path.sealing ?: return SealingState.NOT_CONFIRMED
        val pinned = when (val target = confirmedTarget(route)) {
            is Target.Confirmed -> target.nodeId
            is Target.Not -> return target.state
        }
        if (offer == null || request == null) return SealingState.NO_OFFER
        try {
            verify(pinned, request, offer).close()
        } catch (_: SecretSealException) {
            return SealingState.OFFER_REFUSED
        }
        return if (signPub() == null || route.phoneIdAtHub.isBlank()) SealingState.NO_KEY else SealingState.READY
    }

    override suspend fun send(
        path: SecretAnswerPath, request: SecretOfferBinding, offer: SecretIntakeOffer, reply: InboxSecretReply, reason: String, mayLeave: () -> Boolean,
    ): SealedSendResult {
        // The target refuses a saved item that came through another computer, and the request would be used up by then.
        if (reply.kind !in sealableKinds) return notSent(SealedSendResult.Reason.REFERENCE)
        val route = path.sealing ?: return notSent(SealedSendResult.Reason.REFUSED)
        val pinned = (confirmedTarget(route) as? Target.Confirmed)?.nodeId ?: return notSent(SealedSendResult.Reason.REFUSED)
        val signPub = signPub() ?: return notSent(SealedSendResult.Reason.KEY_REPLACED)
        return try {
            verify(pinned, request, offer).use { checked -> sealAndSend(checked, path, route, request, reply, signPub, reason, mayLeave) }
        } catch (error: SecretSealException) {
            notSent(if (error.code == SecretSealException.EXPIRED) SealedSendResult.Reason.EXPIRED else SealedSendResult.Reason.REFUSED)
        }
    }

    private suspend fun sealAndSend(
        checked: CheckedOffer, path: SecretAnswerPath, route: SealingRoute, request: SecretOfferBinding, reply: InboxSecretReply, signPub: ByteArray,
        reason: String, mayLeave: () -> Boolean,
    ): SealedSendResult {
        // The value is wiped before the prompt opens. Until the signature is there, only Rust's ciphertext exists.
        val prepared = withPlainAnswer(reply) { checked.prepare(route.phoneIdAtHub, signPub, it) }
        prepared.use {
            val envelope = try {
                val signature = signer.sign(ApprovalCodec.encode(prepared.bytesToSign()), reason)
                    .getOrElse { return notSent(signingProblem(it)) }
                val bytes = runCatching { ApprovalCodec.decode(signature) }.getOrNull() ?: return notSent(SealedSendResult.Reason.REFUSED)
                JSONObject(prepared.finish(bytes, nowMs()))
            } finally {
                prepared.discard()
            }
            if (!mayLeave()) return notSent(SealedSendResult.Reason.CANCELLED)
            return deliver(path, request.requestId, envelope)
        }
    }

    private sealed interface Target {
        class Confirmed(val nodeId: String) : Target
        class Not(val state: SealingState) : Target
    }

    private fun confirmedTarget(route: SealingRoute): Target {
        val target = route.target ?: return Target.Not(SealingState.NOT_CONFIRMED)
        if (target.environmentId == route.hub.environmentId || target.nodeId == route.hub.nodeId) return Target.Not(SealingState.HUB_IS_TARGET)
        val pin = pins.validFor(target, route.hub, seal) ?: return Target.Not(SealingState.NOT_CONFIRMED)
        return Target.Confirmed(pin.keys.nodeId)
    }

    private fun verify(pinnedNodeId: String, request: SecretOfferBinding, offer: SecretIntakeOffer): CheckedOffer = seal.verifyOffer(
        OfferCheck(
            offerJson = offer.raw, pinnedNodeId = pinnedNodeId, threadId = request.threadId, requestId = request.requestId, kind = request.kind,
            delivery = request.delivery, canonicalOrigin = request.origin, nowMs = nowMs(),
        ),
    )

    private fun signPub(): ByteArray? {
        val status = runCatching { signer.status() }.getOrNull()?.takeIf { it.provisioned && it.biometricAvailable } ?: return null
        return runCatching { ApprovalCodec.decode(status.signPub.orEmpty()) }.getOrNull()?.takeIf { it.size == ED25519_KEY_BYTES }
    }

    private fun signingProblem(error: Throwable): SealedSendResult.Reason {
        if (error is CancellationException) throw error
        return when ((error as? ApprovalSigningException)?.code) {
            "ERR_BIOMETRIC_CANCELLED" -> SealedSendResult.Reason.CANCELLED
            "ERR_BIOMETRIC_INVALIDATED", "ERR_KEY_NOT_PROVISIONED" -> SealedSendResult.Reason.KEY_REPLACED
            else -> SealedSendResult.Reason.REFUSED
        }
    }

    private fun notSent(reason: SealedSendResult.Reason) = SealedSendResult.NotSent(reason)

    companion object {
        private const val ED25519_KEY_BYTES = 32
        private val sealableKinds = setOf("save", "save_login", "save_card")
    }
}

/**
 * Lends the answer to [use] as bytes and overwrites them afterwards, also after an error. The text field and the JSON encoder
 * still make strings of their own, which the runtime frees in its own time.
 */
internal inline fun <T> withPlainAnswer(reply: InboxSecretReply, use: (ByteBuffer) -> T): T {
    val bytes = encodeSecretAnswerJson(reply).toString().toByteArray(Charsets.UTF_8)
    val plain = ByteBuffer.allocateDirect(bytes.size)
    try {
        plain.put(bytes).flip()
        return use(plain)
    } finally {
        bytes.fill(0)
        for (index in 0 until plain.capacity()) plain.put(index, 0)
    }
}
