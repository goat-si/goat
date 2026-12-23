package si.goat.mobile.features.secrets

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.util.Locale
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.inbox.inboxSecretValid

/** How long an answer may wait for the card to show that it is being sent. */
internal const val ANSWER_START_TIMEOUT_MS = 5_000L

enum class SecretFlowNotice { VAULT_REFUSED, VAULT_FAILED }

/**
 * One open secret card: asks the host how the answer will travel, asks again right before sending, and stops when the answer
 * changed in between. Main thread only.
 */
@Stable
internal class SecretAnswerFlow(
    val draft: SecretRequestDraft,
    private val label: String,
    private val connections: SecretCardConnections,
    private val nowMs: () -> Long = System::currentTimeMillis,
    /** With the way that was checked, or null when nothing could be checked. */
    private val send: (InboxSecretReply, SecretAnswerPath?) -> Unit,
) {
    private val base = connections.context
    private val calls = connections.calls
    private val hostTrust = connections.hostTrust
    private var offer: SecretIntakeOffer? = null
    private var trustedHubId: String? = null
    private var retired = false

    var context by mutableStateOf(if (calls == null) resolve(base) else base.at(SecretRouteTrustTier.CHECKING))
        private set
    var working by mutableStateOf(false)
        private set
    var notice by mutableStateOf<SecretFlowNotice?>(null)
        private set

    /** Asks for saved items of other machines the same way as an answer goes. */
    class RemoteVault(val calls: RemoteVaultCalls, val delivery: String?, val path: () -> SecretAnswerPath)
    val remoteVault = connections.remoteVault?.let { RemoteVault(it, connections.binding?.delivery, connections.path) }

    private val current: SecretAnswerTarget get() = context.answerTarget(draft.key.requestId, draft.kind)

    /** The route differs from the one the person started to answer on. */
    val routeChanged: Boolean get() = !context.inputLocked && draft.target.let { it != null && it != current }
    val busy: Boolean get() = working || draft.busy

    /** Only a single value can be saved, and only when the host says that it takes saves from a phone. */
    val canSaveToVault: Boolean
        get() = calls != null && context.phoneVaultCreate && draft.kind == InboxSecretKind.SECRET && draft.providerId.isEmpty() &&
            connections.envelopeSender == null && !context.oneTimeCode && context.skip != SecretVaultSkipReason.SANDBOX_BYPASS
    val vaultName: String get() = vaultSecretName(label, draft.values()[SecretRequestDraft.FIELD_SECRET].orEmpty())

    suspend fun check() {
        if (calls == null || working) return
        context = base.at(SecretRouteTrustTier.CHECKING)
        askHost(calls)
    }

    private suspend fun askHost(calls: SecretVaultCalls) {
        val path = connections.path()
        // A report about a way that is no longer the current one says nothing.
        val result = calls.openIntake(path, draft.key.requestId).takeIf { connections.path() == path } ?: SecretIntakeResult.Failed
        val hostId = path.target?.nodeId
        val offer = (result as? SecretIntakeResult.Reported)?.offer
        this.offer = offer
        val asked = base.withIntake(result).let {
            // The offer is what an answer is sealed for, so it has to name the address on screen.
            if (offer == null || offer.namesAddress(it.canonicalOrigin)) it else it.copy(originRejected = true)
        }
        val refused = when (result) {
            is SecretIntakeResult.Reported -> {
                // Only the computer itself can offer this. A hub could do it for another one and lock that one for good.
                if (hostId != null && path.hub == null && offerForThisRequest(path) != null) hostTrust?.rememberSealing(hostId)
                val anotherHost = hostId != null && offer != null && offer.hostId != hostId
                // A hub in front of a computer this phone never paired with is shown as a hub that can read the answer.
                val sealingImpossible = connections.envelopeSender != null && offerForThisRequest(path) == null && (path.hub == null || hostId != null)
                result.offerUnreadable || anotherHost || sealingImpossible
            }
            SecretIntakeResult.Unsupported -> hostId != null && hostTrust?.hasOfferedSealing(hostId) == true
            SecretIntakeResult.Failed -> false
        }
        context = resolve(if (refused) asked.at(SecretRouteTrustTier.UNVERIFIED) else asked, path)
    }

    /** Null unless this phone's own pairing knows the computer the offer is from. */
    private fun offerForThisRequest(path: SecretAnswerPath): SecretIntakeOffer? {
        val binding = connections.binding ?: return null
        val hostId = path.target?.nodeId ?: return null
        return offer?.takeIf { it.isFor(hostId, binding, nowMs()) }
    }

    /** Call when the draft or the route changes: the first value typed on a usable route fixes what the person agreed to. */
    fun rememberTarget() {
        if (!draft.hasValue) draft.target = null else if (draft.target == null && !context.inputLocked) draft.target = current
    }

    fun acceptRouteChange() {
        if (!context.inputLocked) draft.target = current
    }

    /** The host wants the numbers compared, but this phone has none to show. */
    val cannotCompareNumber: Boolean
        get() = context.route.tier == SecretRouteTrustTier.DIRECT_UNPINNED_SAS && connections.sas?.digits == null

    /** Call when another flow takes over the card, so an answer that is still being checked does not go out on old facts. */
    fun retire() { retired = true }

    /** Lasts for this card and this hub only. */
    fun trustHub() {
        if (context.route.tier != SecretRouteTrustTier.HUB_NOT_SEALED) return
        trustedHubId = context.route.hubId ?: return
        context = resolve(context)
    }

    fun confirmSafetyNumber(): SasPinResult {
        val sas = connections.sas
        val result = if (sas == null || hostTrust == null) SasPinResult.UNAVAILABLE else hostTrust.pin(sas)
        if (result == SasPinResult.PINNED) context = resolve(context)
        return result
    }

    fun reply(): InboxSecretReply {
        val values = draft.values()
        return when (draft.kind) {
            InboxSecretKind.SECRET -> values[SecretRequestDraft.FIELD_SECRET].orEmpty().let {
                if (draft.providerId.isEmpty()) InboxSecretReply.Save(it) else InboxSecretReply.Reference(draft.providerId, it)
            }
            InboxSecretKind.LOGIN -> InboxSecretReply.Login(
                username = values[SecretRequestDraft.FIELD_USERNAME].orEmpty(),
                password = values[SecretRequestDraft.FIELD_PASSWORD].orEmpty(),
                key = values[SecretRequestDraft.FIELD_AUTHENTICATOR].orEmpty(),
            )
            InboxSecretKind.CARD -> InboxSecretReply.Card(values)
        }
    }

    val replyValid: Boolean get() = inboxSecretValid(draft.kind, reply())

    suspend fun submitDraft() {
        if (replyValid) submit(reply(), saveFirst = draft.saveToVault && canSaveToVault)
    }

    suspend fun submitChoice(choice: VaultChoiceItem) = submit(InboxSecretReply.Reference(choice.provider, choice.id), saveFirst = false)

    private suspend fun submit(reply: InboxSecretReply, saveFirst: Boolean) {
        if (busy || context.inputLocked || routeChanged) return
        working = true
        notice = null
        try {
            val agreed = draft.target ?: current
            if (!stillAgreed(agreed)) return
            if (saveFirst) {
                if (!saveToVault(reply.fields[SecretRequestDraft.FIELD_SECRET].orEmpty())) return
                // The save can take long enough for the phone to change its connection.
                if (!stillAgreed(agreed)) return
            }
            sendAnswer(reply)
        } finally {
            if (draft.submission == SecretSubmission.SAVING_TO_VAULT) draft.notSent()
            working = false
        }
    }

    private suspend fun stillAgreed(agreed: SecretAnswerTarget): Boolean {
        if (calls != null) askHost(calls)
        if (retired) return false
        val same = !context.inputLocked && current == agreed && (calls == null || connections.path() == agreed.path)
        if (!same) draft.target = agreed
        return same
    }

    /** With a device key a host that takes envelopes gets an envelope or nothing. The exception is a hub the person chose to trust. */
    private suspend fun sendAnswer(reply: InboxSecretReply) {
        val sender = connections.envelopeSender
        if (sender == null || context.route.tier in unsealedTiers) {
            draft.answerSent()
            send(reply, context.route.path.takeIf { calls != null })
            return
        }
        val offer = offerForThisRequest(connections.path())
        val sent = offer != null && sender.send(offer, reply, SecretVaultStrings.of().biometricReason(displayLabel(label).orEmpty()))
        if (sent) draft.answerSent() else draft.notSent()
    }

    /**
     * A finished save is remembered, so a retry of the answer does not save twice. The host runs a repeated `create_secret` again,
     * so after an unclear result the save is switched off and the next tap only sends.
     */
    private suspend fun saveToVault(value: String): Boolean {
        val calls = calls ?: return false
        val path = context.route.path ?: return false
        val save = draft.vaultSaveFor(vaultName, value, context.canonicalOrigin)
        if (save.done) return true
        draft.beginVaultSave()
        notice = when (calls.saveSecret(path, save.name, value, save.domain, save.clientRequestId)) {
            is SecretSaveResult.Saved -> {
                save.done = true
                return true
            }
            SecretSaveResult.Refused -> SecretFlowNotice.VAULT_REFUSED
            SecretSaveResult.Failed -> SecretFlowNotice.VAULT_FAILED
        }
        draft.saveToVault = false
        return false
    }

    /**
     * Adds what this phone knows better than the host. It sees whether a hub carries the answer, and without an envelope for a paired
     * computer that hub can read it, whatever route the reply claims. A computer connected directly goes by its name from the pairing,
     * so it cannot pass for another one. The person decides about a confirmed host key and about the hub.
     */
    private fun resolve(asked: SecretVaultContext, path: SecretAnswerPath = asked.route.path ?: connections.path()): SecretVaultContext {
        val sas = connections.sas
        val hub = path.hub
        val target = path.target
        val reported = asked.route
        val sealed = connections.envelopeSender != null && offerForThisRequest(path) != null
        val route = reported.copy(
            targetMachine = if (hub == null) target?.name else target?.name ?: reported.targetMachine,
            hubName = if (hub == null) target?.name else hub.name,
            hubId = hub?.id,
            path = path,
            tier = when {
                reported.tier.inputLocked -> reported.tier
                hub != null -> if (sealed) SecretRouteTrustTier.HUB_FORWARDED_SEALED else SecretRouteTrustTier.HUB_NOT_SEALED
                // There is no hub on this connection. A hub that says so is passing another computer's request off as its own.
                reported.tier == SecretRouteTrustTier.HUB_FORWARDED_SEALED -> SecretRouteTrustTier.UNVERIFIED
                else -> reported.tier
            },
        )
        val context = asked.copy(route = route)
        return when (context.route.tier) {
            SecretRouteTrustTier.DIRECT_UNPINNED_SAS ->
                if (hub == null && sas != null && hostTrust?.pinStatus(sas) == DirectPinStatus.CONFIRMED) context.at(SecretRouteTrustTier.DIRECT_ENCRYPTED) else context
            SecretRouteTrustTier.HUB_NOT_SEALED -> if (trustedHubId != null && trustedHubId == hub?.id) context.at(SecretRouteTrustTier.HUB_TRUSTED) else context
            else -> context
        }
    }

    private fun SecretVaultContext.at(tier: SecretRouteTrustTier): SecretVaultContext = copy(route = route.copy(tier = tier))

    private companion object {
        /** Hosts that never offered an envelope. */
        val unsealedTiers = setOf(SecretRouteTrustTier.NOT_CONNECTED, SecretRouteTrustTier.NOT_REPORTED, SecretRouteTrustTier.HUB_TRUSTED)
    }
}

/** An environment-style name for a saved secret, from the request label. */
internal fun vaultSecretName(label: String, value: String): String {
    val name = label.uppercase(Locale.ROOT).map { if (it in 'A'..'Z' || it in '0'..'9') it else '_' }.joinToString("")
        .replace(Regex("_{2,}"), "_").trim('_').take(64)
    val safe = if (name.firstOrNull()?.isDigit() == true) "_$name".take(64) else name
    return if (ComposerSecretScanner.isValidSecretName(safe, value.ifEmpty { null })) safe else "SECRET"
}
