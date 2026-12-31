package si.goat.mobile.features.inbox

import si.goat.mobile.core.ffi.InboxPhase

/** HumanHandoffCard.tsx:116-156, 313-449. Recheck the current item before dispatch. */
internal fun InboxQueueItem.showsHandoff(action: InboxHandoffAction): Boolean {
    if (kind != InboxQueueKind.HANDOFF || action !in handoffActions) return false
    val apps = handoffKind == InboxHandoffKind.COMPUTER_APPS
    return when (action) {
        InboxHandoffAction.OPENED -> !handoffOpened
        InboxHandoffAction.COMPLETED -> handoffOpened && !apps
        InboxHandoffAction.ALLOW_SESSION, InboxHandoffAction.ALLOW_ALWAYS -> handoffOpened && apps && handoffApps.isNotEmpty()
        InboxHandoffAction.DECLINED -> handoffKind != InboxHandoffKind.UPDATE
        InboxHandoffAction.CANCELLED -> !apps && handoffKind !in setOf(InboxHandoffKind.TRUST_HOST, InboxHandoffKind.SSH_KEY)
    }
}

internal fun InboxQueueItem.allowsHandoff(action: InboxHandoffAction): Boolean {
    if (!showsHandoff(action) || !canOperate || paused || responding || !isRequestLive()) return false
    return when (handoffKind) {
        InboxHandoffKind.SSH_KEY, InboxHandoffKind.TRUST_HOST, InboxHandoffKind.UPDATE,
        InboxHandoffKind.PROVIDER, InboxHandoffKind.COMPUTER_APPS -> handoffCanTarget
        else -> true
    }
}

/** A summary of a request answers nothing, whatever its kind: the computer would not know which request is meant. */
internal fun InboxQueueItem.isRequestLive(): Boolean = responseCapability.let { it == null || it == InboxResponseCapability.LIVE } && !requestId.isNullOrBlank()

/** Focus sends an approval at once, so there the client has to say that it is live. */
internal fun InboxQueueItem.isApprovalLive(grouped: Boolean): Boolean = isRequestLive() && (grouped || responseCapability != null)

/** The card shows the request itself, and no longer only what it waits for. */
internal fun InboxQueueItem.showsRequest(): Boolean = requestState in setOf(InboxPhase.READY, InboxPhase.SUBMITTING, InboxPhase.UNSUPPORTED)

/**
 * A person may dismiss any question this phone can answer, without answering it (web `inbox/feed.ts:360-376`). The
 * thread's own card asks the request for `dismissible`, which the Inbox does not receive.
 */
internal fun InboxQueueItem.isDismissibleQuestion(): Boolean =
    kind == InboxQueueKind.QUESTION && requestRef() != null && isRequestLive()

/** RN secretRequest.ts:80-141 and contracts/src/secretReference.ts. */
private const val PART = "[A-Za-z0-9._-](?:[A-Za-z0-9 ._-]*[A-Za-z0-9._-])?"
private val referencePath = Regex("op://$PART(?:/$PART){2,3}(?:[?][a-z-]+=[A-Za-z0-9_-]+)?")
private val cardCode = Regex("[0-9]{3,4}")
private val providerId = Regex("[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}")

private fun validInboxReference(answer: InboxSecretReply): Boolean {
    val path = answer.fields["reference"] ?: return false
    return path.length <= 1024 && providerId.matches(answer.fields["provider"].orEmpty()) && referencePath.matches(path)
}

internal fun InboxQueueItem.acceptsSecret(answer: InboxSecretReply): Boolean =
    kind == InboxQueueKind.SECRET && canOperate && !paused && !responding && secretCanAnswer && isRequestLive() &&
        inboxSecretValid(secretKind, answer) &&
        (answer.kind != "reference" || secretProviders.any { it.id == answer.fields["provider"] })

internal fun inboxSecretValid(kind: InboxSecretKind, answer: InboxSecretReply): Boolean = when (answer.kind) {
    "decline" -> true
    "reference" -> kind == InboxSecretKind.SECRET && validInboxReference(answer)
    "save" -> kind == InboxSecretKind.SECRET && !answer.fields["secret"].isNullOrBlank()
    "save_login" -> kind == InboxSecretKind.LOGIN && !answer.fields["username"].isNullOrBlank() && !answer.fields["password"].isNullOrBlank()
    "save_card" -> kind == InboxSecretKind.CARD &&
        answer.fields["number"].orEmpty().replace(" ", "").replace("-", "").matches(Regex("[0-9]{12,19}")) &&
        answer.fields["expiryMonth"].orEmpty().matches(Regex("0?[1-9]|1[0-2]")) &&
        answer.fields["expiryYear"].orEmpty().matches(Regex("[0-9]{2}|[0-9]{4}")) &&
        answer.fields["cvc"].orEmpty().matches(cardCode) && !answer.fields["name"].isNullOrBlank()
    "use_saved_card" -> kind == InboxSecretKind.CARD && !answer.fields["vaultItemId"].isNullOrBlank() && answer.fields["cvc"].orEmpty().matches(cardCode)
    else -> false
}
