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
    private val send: (InboxSecretReply) -> Unit,
) {
    private val base = connections.context
    private val calls = connections.calls
    private val hostTrust = connections.hostTrust
    private var offer: SecretIntakeOffer? = null
    private var hubTrusted = false

    var context by mutableStateOf(if (calls == null) resolve(base) else base.at(SecretRouteTrustTier.CHECKING))
        private set
    var working by mutableStateOf(false)
        private set
    var notice by mutableStateOf<SecretFlowNotice?>(null)
        private set

    private val current: SecretAnswerTarget get() = context.answerTarget(draft.key.requestId, draft.kind)

    /** The route differs from the one the person started to answer on. */
    val routeChanged: Boolean get() = !context.inputLocked && draft.target.let { it != null && it != current }
    val busy: Boolean get() = working || draft.busy

    /** Only a single value can be saved, and only when the host says that it takes saves from a phone. */
    val canSaveToVault: Boolean
        get() = calls != null && context.phoneVaultCreate && draft.kind == InboxSecretKind.SECRET && draft.providerId.isEmpty() &&
            !context.oneTimeCode && context.skip != SecretVaultSkipReason.SANDBOX_BYPASS
    val vaultName: String get() = vaultSecretName(label, draft.values()[SecretRequestDraft.FIELD_SECRET].orEmpty())

    suspend fun check() {
        if (calls == null || working) return
        context = base.at(SecretRouteTrustTier.CHECKING)
        askHost(calls)
    }

    private suspend fun askHost(calls: SecretVaultCalls) {
        val result = calls.openIntake(draft.key.requestId)
        val hostId = connections.binding?.hostId
        offer = (result as? SecretIntakeResult.Reported)?.offer
        val asked = base.withIntake(result).let {
            val offered = offer?.origin
            // The offer is what an answer is sealed for, so it has to name the address on screen.
            if (offered == null || canonicalSecretOrigin(offered) == it.canonicalOrigin) it else it.copy(originRejected = true)
        }
        context = when (result) {
            is SecretIntakeResult.Reported -> {
                if (hostId != null) hostTrust?.rememberSealing(hostId)
                val sealingImpossible = connections.envelopeSender != null && offerForThisRequest() == null
                when {
                    sealingImpossible -> asked.at(SecretRouteTrustTier.UNVERIFIED)
                    // Without a sender the answer is not sealed, so the hub could read it, whatever the host is able to do.
                    connections.envelopeSender == null && asked.route.tier == SecretRouteTrustTier.HUB_FORWARDED_SEALED ->
                        resolve(asked.at(SecretRouteTrustTier.HUB_NOT_SEALED))
                    else -> resolve(asked)
                }
            }
            SecretIntakeResult.Unsupported -> when {
                hostId != null && hostTrust?.hasOfferedSealing(hostId) == true -> asked.at(SecretRouteTrustTier.UNVERIFIED)
                connections.throughHub() -> resolve(asked.at(SecretRouteTrustTier.HUB_NOT_SEALED))
                else -> asked
            }
            SecretIntakeResult.Failed -> asked
        }
    }

    private fun offerForThisRequest(): SecretIntakeOffer? {
        val binding = connections.binding ?: return null
        return offer?.takeIf { it.isFor(binding, nowMs()) }
    }

    /** Call when the draft or the route changes: the first value typed on a usable route fixes what the person agreed to. */
    fun rememberTarget() {
        if (!draft.hasValue) draft.target = null else if (draft.target == null && !context.inputLocked) draft.target = current
    }

    fun acceptRouteChange() {
        if (!context.inputLocked) draft.target = current
    }

    /** Lasts for this card only. */
    fun trustHub() {
        if (context.route.tier != SecretRouteTrustTier.HUB_NOT_SEALED) return
        hubTrusted = true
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
            if (calls != null) askHost(calls)
            if (context.inputLocked || current != agreed) {
                draft.target = agreed
                return
            }
            if (saveFirst && !saveToVault(reply.fields[SecretRequestDraft.FIELD_SECRET].orEmpty())) return
            sendAnswer(reply)
        } finally {
            if (draft.submission == SecretSubmission.SAVING_TO_VAULT) draft.notSent()
            working = false
        }
    }

    /** With a device key there is no plain fallback: a host that takes envelopes gets an envelope or nothing. */
    private suspend fun sendAnswer(reply: InboxSecretReply) {
        val sender = connections.envelopeSender
        if (sender == null || context.route.tier in unsealedTiers) {
            draft.answerSent()
            send(reply)
            return
        }
        val offer = offerForThisRequest()
        val sent = offer != null && sender.send(offer, reply, SecretVaultStrings.of().biometricReason(displayLabel(label).orEmpty()))
        if (sent) draft.answerSent() else draft.notSent()
    }

    /**
     * A finished save is remembered, so a retry of the answer does not save twice. The host runs a repeated `create_secret` again,
     * so after an unclear result the save is switched off and the next tap only sends.
     */
    private suspend fun saveToVault(value: String): Boolean {
        val calls = calls ?: return false
        val save = draft.vaultSaveFor(vaultName, value, context.canonicalOrigin)
        if (save.done) return true
        draft.beginVaultSave()
        notice = when (calls.saveSecret(save.name, value, save.domain, save.clientRequestId)) {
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

    /** Applies what the person decided on this phone: a confirmed host key, or trust in the hub for this one card. */
    private fun resolve(context: SecretVaultContext): SecretVaultContext {
        val sas = connections.sas
        return when (context.route.tier) {
            SecretRouteTrustTier.DIRECT_UNPINNED_SAS ->
                if (sas != null && hostTrust?.pinStatus(sas) == DirectPinStatus.CONFIRMED) context.at(SecretRouteTrustTier.DIRECT_ENCRYPTED) else context
            SecretRouteTrustTier.HUB_NOT_SEALED -> if (hubTrusted) context.at(SecretRouteTrustTier.HUB_TRUSTED) else context
            else -> context
        }
    }

    private fun SecretVaultContext.at(tier: SecretRouteTrustTier): SecretVaultContext = copy(
        route = route.copy(tier = tier, hubName = route.hubName ?: connections.hubName),
    )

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
