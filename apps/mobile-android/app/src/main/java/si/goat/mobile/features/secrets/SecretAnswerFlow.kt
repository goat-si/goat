package si.goat.mobile.features.secrets

import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.util.Locale
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import si.goat.mobile.core.storage.BiometricAuthorizationResult
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.inbox.inboxSecretValid

/** How long an answer may wait for the card to show that it is being sent. */
internal const val ANSWER_START_TIMEOUT_MS = 5_000L

private const val APPROVAL_CHECK_MS = 5_000L
private const val APPROVAL_WAIT_MS = 180_000L

enum class SecretFlowNotice { VAULT_REFUSED, VAULT_FAILED, SEAL_CANCELLED, SEAL_EXPIRED, SEAL_NOT_SENT, SEAL_KEY_REPLACED, CARD_NOT_CONFIRMED, CARD_GONE }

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
    private var envelopeLeft = false

    var context by mutableStateOf(if (calls == null) resolve(base) else base.at(SecretRouteTrustTier.CHECKING))
        private set
    var working by mutableStateOf(false)
        private set
    var notice by mutableStateOf<SecretFlowNotice?>(null)
        private set

    /** Asks for saved items of other machines the same way as an answer goes. */
    class RemoteVault(val calls: RemoteVaultCalls, val delivery: String?, val path: () -> SecretAnswerPath)
    val remoteVault = connections.remoteVault?.let { RemoteVault(it, connections.binding?.delivery, connections.path) }
    /** What is missing for a sealed answer on the way that was checked last. */
    var sealing by mutableStateOf(SealingState.NOT_NEEDED)
        private set

    private val current: SecretAnswerTarget get() = context.answerTarget(draft.key.requestId, draft.kind)

    /** The route differs from the one the person started to answer on. */
    val routeChanged: Boolean get() = !context.inputLocked && draft.target.let { it != null && it != current }
    val busy: Boolean get() = working || draft.busy

    /** A sealed answer left and its outcome is unknown, so this request takes no other one. */
    val isOver: Boolean get() = draft.submission == SecretSubmission.UNCLEAR

    /** A target refuses a saved item that came through another computer, and the request would be used up by then. */
    val hidesReferences: Boolean get() = context.route.tier == SecretRouteTrustTier.HUB_FORWARDED_SEALED

    /**
     * The cards that the computer that asks offered itself, for the address on screen. Never one from a hub: it would get the
     * security code before that computer refuses the answer.
     */
    var savedCards by mutableStateOf(emptyList<VaultChoiceItem>())
        private set

    /** Some offered cards look the same by name, so they are not in [savedCards] and have to be typed. */
    var cardsLookAlike by mutableStateOf(false)
        private set

    /** The picked card as it was offered last. */
    private val offeredCard: VaultChoiceItem? get() = savedCards.firstOrNull { it.id == draft.savedCard?.id }

    /** Only a single value can be saved, and only when the host says that it takes saves from a phone. */
    val canSaveToVault: Boolean
        get() = calls != null && context.phoneVaultCreate && draft.kind == InboxSecretKind.SECRET && draft.providerId.isEmpty() &&
            !hidesReferences && !context.oneTimeCode && context.skip != SecretVaultSkipReason.SANDBOX_BYPASS
    val vaultName: String get() = vaultSecretName(label, draft.values()[SecretRequestDraft.FIELD_SECRET].orEmpty())

    suspend fun check() {
        if (calls == null) return dropCard()
        if (working) return
        context = base.at(SecretRouteTrustTier.CHECKING)
        askHost(calls)
    }

    /** The same check without a locked moment on screen, while the hub's owner may be approving this phone's key. */
    suspend fun checkQuietly() {
        if (calls != null && !busy) askHost(calls)
    }

    /** Looks for the offer that comes once somebody approved this phone's key on the hub. */
    suspend fun watchForApproval() {
        repeat((APPROVAL_WAIT_MS / APPROVAL_CHECK_MS).toInt()) {
            delay(APPROVAL_CHECK_MS)
            checkQuietly()
            if (sealing != SealingState.NO_OFFER) return
        }
    }

    private suspend fun askHost(calls: SecretVaultCalls) {
        val path = connections.path()
        val answer = calls.openIntake(path, draft.key.requestId)
        // The next card uses the same draft.
        if (retired) return
        val answerOffer = (answer as? SecretIntakeResult.Reported)?.offer
        val sealingNow = connections.envelopeSender?.let { sender ->
            withContext(connections.sealingContext) { sender.state(path, connections.binding, answerOffer) }
        } ?: SealingState.NOT_NEEDED
        if (retired) return
        // A report about a way that is no longer the current one says nothing.
        val result = answer.takeIf { connections.path() == path } ?: SecretIntakeResult.Failed
        val hostId = path.target?.nodeId
        val offer = (result as? SecretIntakeResult.Reported)?.offer
        this.offer = offer
        // A hub that does not know the command cannot pass an envelope on, whatever is set up.
        sealing = if (result is SecretIntakeResult.Reported) sealingNow else SealingState.NOT_NEEDED
        val asked = base.withIntake(result).let {
            // The offer is what an answer is sealed for, so it has to name the address on screen.
            if (offer == null || offer.namesAddress(it.canonicalOrigin)) it else it.copy(originRejected = true)
        }
        val refused = when (result) {
            is SecretIntakeResult.Reported -> {
                // Only the computer itself can offer this. A hub could do it for another one and lock that one for good.
                if (hostId != null && path.hub == null && offerForThisRequest(path) != null) hostTrust?.rememberSealing(hostId)
                val anotherHost = hostId != null && offer != null && offer.hostId != hostId
                result.offerUnreadable || anotherHost || sealing == SealingState.OFFER_REFUSED
            }
            SecretIntakeResult.Unsupported -> hostId != null && hostTrust?.hasOfferedSealing(hostId) == true
            SecretIntakeResult.Failed -> false
        }
        context = resolve(if (refused) asked.at(SecretRouteTrustTier.UNVERIFIED) else asked, path)
        // The source switch is hidden on a sealed way, so a reference could not be taken back there.
        if (hidesReferences) draft.selectProvider("")
        val isDirect = path.hub == null && path.machine == null && (result as? SecretIntakeResult.Reported)?.choices != null
        val offered = if (draft.kind != InboxSecretKind.CARD || !isDirect || context.inputLocked) emptyList() else {
            context.choices.filter { it.provider == LOCAL_VAULT_PROVIDER && it.origin != null && it.origin == context.canonicalOrigin }
        }
        savedCards = offered.distinctOnScreen()
        cardsLookAlike = savedCards.size < offered.size
        // A locked direct connection can come back with the same card. Behind a hub it has to be typed.
        if (offeredCard == null && (path.hub != null || !context.inputLocked)) dropCard()
    }

    private fun dropCard() {
        if (draft.savedCard == null) return
        draft.selectCard(null)
        notice = SecretFlowNotice.CARD_GONE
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

    /** Six digits can be compared with the target over this phone's own connection to it. */
    val canCheckMachine: Boolean
        get() = needsCheck && context.route.path?.let { connections.machineChecks?.isOffered(it) } == true

    /** The other way to confirm the target, which the camera does. */
    val canScanMachine: Boolean
        get() = connections.machineChecks != null && (needsCheck && !canCheckMachine || isRefusedBehindHub)

    private val isRefusedBehindHub: Boolean
        get() = context.route.tier == SecretRouteTrustTier.UNVERIFIED && context.route.hubId != null && !context.originRejected
    private val needsCheck: Boolean
        get() = context.route.tier == SecretRouteTrustTier.DIRECT_UNPINNED_SAS ||
            sealing == SealingState.NOT_CONFIRMED && context.route.tier in setOf(SecretRouteTrustTier.HUB_NOT_SEALED, SecretRouteTrustTier.HUB_TRUSTED)

    /** The target is confirmed, and only this phone's key at the hub may be missing. */
    val canSetUpSealing: Boolean
        get() = connections.sealingSetup != null && context.route.hubId != null &&
            sealing in setOf(SealingState.NO_OFFER, SealingState.NO_KEY)

    /** The host wants the numbers compared, but there is no way to get them. */
    val cannotCompareNumber: Boolean
        get() = context.route.tier == SecretRouteTrustTier.DIRECT_UNPINNED_SAS && !canCheckMachine

    /** Call when another flow takes over the card, so an answer that is still being checked does not go out on old facts. */
    fun retire() { retired = true }

    /** Lasts for this card and this hub only. */
    fun trustHub() {
        if (context.route.tier != SecretRouteTrustTier.HUB_NOT_SEALED) return
        trustedHubId = context.route.hubId ?: return
        context = resolve(context)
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
            InboxSecretKind.CARD -> draft.savedCard?.let { InboxSecretReply.SavedCard(it.id, values["cvc"].orEmpty()) } ?: InboxSecretReply.Card(values)
        }
    }

    val replyValid: Boolean get() = inboxSecretValid(draft.kind, reply()) && (draft.savedCard == null || offeredCard != null)

    suspend fun submitDraft() {
        if (replyValid) submit(reply(), saveFirst = draft.saveToVault && canSaveToVault)
    }

    suspend fun submitChoice(choice: VaultChoiceItem) = submit(InboxSecretReply.Reference(choice.provider, choice.id), saveFirst = false)

    private suspend fun submit(reply: InboxSecretReply, saveFirst: Boolean) {
        if (busy || isOver || context.inputLocked || routeChanged) return
        working = true
        notice = null
        try {
            val agreed = draft.target ?: current
            val picked = draft.savedCard
            if (!stillAgreed(agreed)) return
            if (picked != null) {
                val card = offeredCard?.takeIf { it.id == picked.id } ?: return
                // The question can stay open for long, so everything is checked again after it.
                if (!confirmCard(card) || !stillAgreed(agreed)) return
                // The person agreed to what the question named.
                if (offeredCard != card) return dropCard()
            }
            if (saveFirst) {
                if (!saveToVault(reply.fields[SecretRequestDraft.FIELD_SECRET].orEmpty())) return
                // The save can take long enough for the phone to change its connection.
                if (!stillAgreed(agreed)) return
            }
            sendAnswer(reply)
        } finally {
            if (draft.submission == SecretSubmission.SAVING_TO_VAULT) draft.notSent()
            // Reached when the card went away meanwhile.
            if (draft.submission == SecretSubmission.SEALING) if (envelopeLeft) draft.sealedUnclear() else draft.sealingStopped()
            working = false
        }
    }

    private suspend fun confirmCard(card: VaultChoiceItem): Boolean {
        val site = listOfNotNull(context.canonicalOrigin, context.route.targetMachine).joinToString(" · ")
        notice = when (connections.confirmPerson?.invoke(SecretVaultStrings.of().useSavedCard, site, card.name)) {
            BiometricAuthorizationResult.Authorized -> return true
            is BiometricAuthorizationResult.Cancelled -> SecretFlowNotice.SEAL_CANCELLED
            is BiometricAuthorizationResult.Unavailable, null -> SecretFlowNotice.CARD_NOT_CONFIRMED
        }
        return false
    }

    private suspend fun stillAgreed(agreed: SecretAnswerTarget): Boolean {
        if (calls != null) askHost(calls)
        if (retired) return false
        val same = !context.inputLocked && current == agreed && (calls == null || connections.path() == agreed.path)
        if (!same) draft.target = agreed
        return same
    }

    /**
     * A direct answer is plain inside the Pen session. Behind a hub it is plain only after the person trusted that hub. A sealed way
     * never falls back to a plain answer.
     */
    private suspend fun sendAnswer(reply: InboxSecretReply) {
        if (context.route.tier != SecretRouteTrustTier.HUB_FORWARDED_SEALED) {
            draft.answerSent()
            send(reply, context.route.path.takeIf { calls != null })
            return
        }
        val sender = connections.envelopeSender
        val path = context.route.path
        val request = connections.binding
        val offer = offer
        if (sender == null || path == null || request == null || offer == null) return
        draft.beginSealing()
        envelopeLeft = false
        val reason = SecretVaultStrings.of().biometricReason(displayLabel(label).orEmpty())
        when (val result = sender.send(path, request, offer, reply, reason) { (!retired).also { envelopeLeft = it } }) {
            SealedSendResult.Sent -> draft.sealedDelivered()
            SealedSendResult.Unclear -> draft.sealedUnclear()
            is SealedSendResult.NotSent -> if (envelopeLeft && result.reason != SealedSendResult.Reason.NOT_CONNECTED) {
                // The hub can write a refusal itself. The value must not go out a second time, least of all plain.
                draft.sealedUnclear()
            } else {
                draft.sealingStopped()
                notice = when (result.reason) {
                    SealedSendResult.Reason.CANCELLED -> SecretFlowNotice.SEAL_CANCELLED
                    SealedSendResult.Reason.EXPIRED -> SecretFlowNotice.SEAL_EXPIRED
                    SealedSendResult.Reason.KEY_REPLACED -> SecretFlowNotice.SEAL_KEY_REPLACED
                    SealedSendResult.Reason.REFERENCE, SealedSendResult.Reason.NOT_CONNECTED, SealedSendResult.Reason.REFUSED -> SecretFlowNotice.SEAL_NOT_SENT
                }
                if (result.reason == SealedSendResult.Reason.KEY_REPLACED) {
                    sealing = SealingState.NO_KEY
                    context = resolve(context)
                }
            }
        }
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
        val hub = path.hub
        val target = path.target
        val reported = asked.route
        val route = reported.copy(
            targetMachine = if (hub == null) target?.name else target?.name ?: reported.targetMachine,
            hubName = if (hub == null) target?.name else hub.name,
            hubId = hub?.id,
            path = path,
            tier = when {
                reported.tier.inputLocked -> reported.tier
                hub != null -> if (sealing == SealingState.READY) SecretRouteTrustTier.HUB_FORWARDED_SEALED else SecretRouteTrustTier.HUB_NOT_SEALED
                // There is no hub on this connection. A hub that says so is passing another computer's request off as its own.
                reported.tier == SecretRouteTrustTier.HUB_FORWARDED_SEALED -> SecretRouteTrustTier.UNVERIFIED
                else -> reported.tier
            },
        )
        val context = asked.copy(route = route)
        return when (context.route.tier) {
            SecretRouteTrustTier.DIRECT_UNPINNED_SAS ->
                if (hub == null && connections.machineChecks?.isConfirmed(path) == true) context.at(SecretRouteTrustTier.DIRECT_ENCRYPTED) else context
            SecretRouteTrustTier.HUB_NOT_SEALED -> if (trustedHubId != null && trustedHubId == hub?.id) context.at(SecretRouteTrustTier.HUB_TRUSTED) else context
            else -> context
        }
    }

    private fun SecretVaultContext.at(tier: SecretRouteTrustTier): SecretVaultContext = copy(route = route.copy(tier = tier))
}

/** An environment-style name for a saved secret, from the request label. */
internal fun vaultSecretName(label: String, value: String): String {
    val name = label.uppercase(Locale.ROOT).map { if (it in 'A'..'Z' || it in '0'..'9') it else '_' }.joinToString("")
        .replace(Regex("_{2,}"), "_").trim('_').take(64)
    val safe = if (name.firstOrNull()?.isDigit() == true) "_$name".take(64) else name
    return if (ComposerSecretScanner.isValidSecretName(safe, value.ifEmpty { null })) safe else "SECRET"
}
