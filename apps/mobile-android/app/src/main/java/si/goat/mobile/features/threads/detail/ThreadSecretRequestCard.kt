package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.secrets.SecretAnswerPath
import si.goat.mobile.features.secrets.SecretCardConnections
import si.goat.mobile.features.secrets.SecretRequestDescription
import si.goat.mobile.features.secrets.SecretRequestDockCard
import si.goat.mobile.features.secrets.SecretRequestGone
import si.goat.mobile.features.secrets.SecretRequestKey
import si.goat.mobile.features.threads.RequestResponseCapability

/** Fail-closed validation matching RN `secretRequestAnswerInput` (`SecretRequestCard.tsx:288-304`). */
fun isSecretReplyValid(kind: InboxSecretKind, reply: InboxSecretReply): Boolean = when (reply.kind) {
    "decline" -> true
    "save" -> kind == InboxSecretKind.SECRET && !reply.fields["secret"].isNullOrBlank()
    // A login may be answered with a saved vault item; a card may not.
    "reference" -> kind != InboxSecretKind.CARD &&
        !reply.fields["provider"].isNullOrBlank() &&
        !reply.fields["reference"].isNullOrBlank()
    "save_login" -> kind == InboxSecretKind.LOGIN &&
        !reply.fields["username"].isNullOrBlank() &&
        !reply.fields["password"].isNullOrBlank()
    "save_card" -> kind == InboxSecretKind.CARD &&
        !reply.fields["number"].isNullOrBlank() &&
        !reply.fields["expiryMonth"].isNullOrBlank() &&
        !reply.fields["expiryYear"].isNullOrBlank() &&
        !reply.fields["cvc"].isNullOrBlank() &&
        !reply.fields["name"].isNullOrBlank()
    "use_saved_card" -> kind == InboxSecretKind.CARD &&
        !reply.fields["vaultItemId"].isNullOrBlank() &&
        !reply.fields["cvc"].isNullOrBlank()
    else -> false
}

/** Encodes [reply] into the canonical `answer_secret_request.answer` JSON object. */
fun encodeSecretAnswerJson(reply: InboxSecretReply): JSONObject = when (reply.kind) {
    "save" -> JSONObject()
        .put("type", "save")
        .put("secret", reply.fields["secret"].orEmpty())
    "save_login" -> JSONObject().apply {
        put("type", "save_login")
        put("username", reply.fields["username"].orEmpty())
        put("password", reply.fields["password"].orEmpty())
        reply.fields["authenticatorSetupKey"]?.trim()?.takeIf { it.isNotEmpty() }?.let {
            put("authenticatorSetupKey", it)
        }
    }
    "save_card" -> JSONObject()
        .put("type", "save_card")
        .put("number", reply.fields["number"].orEmpty())
        .put("expiryMonth", reply.fields["expiryMonth"].orEmpty())
        .put("expiryYear", reply.fields["expiryYear"].orEmpty())
        .put("cvc", reply.fields["cvc"].orEmpty())
        .put("name", reply.fields["name"].orEmpty())
    "use_saved_card" -> JSONObject()
        .put("type", "use_saved_card")
        .put("vaultItemId", reply.fields["vaultItemId"].orEmpty())
        .put("cvc", reply.fields["cvc"].orEmpty())
    "reference" -> JSONObject()
        .put("type", "reference")
        .put(
            "reference",
            JSONObject()
                .put("provider", reply.fields["provider"].orEmpty())
                .put("reference", reply.fields["reference"].orEmpty()),
        )
    else -> JSONObject().put("type", "decline")
}

private val NoConnections = SecretCardConnections()

/**
 * In-thread secret request (RN `SecretRequestCard.tsx`). The card, its sheet and the typed values belong to `features/secrets`;
 * this maps the thread's request onto them. Remember [connections] across recompositions, or the route check starts over.
 */
@Composable
fun ThreadSecretRequestCard(
    request: ThreadPendingSecretRequest,
    canOperateThread: Boolean,
    responding: Boolean,
    onSubmit: (InboxSecretReply, SecretAnswerPath?) -> Unit,
    onDecline: () -> Unit,
    onMarkOpened: (() -> Unit)? = null,
    errorMessage: String? = null,
    modifier: Modifier = Modifier,
    connections: SecretCardConnections = NoConnections,
    gone: SecretRequestGone? = null,
) {
    var openedMarked by remember(request.requestId) { mutableStateOf(false) }
    SecretRequestDockCard(
        key = remember(request.environmentId, request.threadId, request.requestId) {
            SecretRequestKey.of(request.environmentId, request.threadId, request.requestId)
        },
        kind = request.kind,
        request = SecretRequestDescription(if (request.label == "Secret requested") stringResource(R.string.b33_secret_requested) else request.label, request.reason, request.placeholder, request.providers),
        canRespond = request.responseCapability == RequestResponseCapability.LIVE,
        canOperateThread = canOperateThread,
        responding = responding,
        errorMessage = errorMessage,
        connections = connections,
        onSubmit = onSubmit,
        onDecline = onDecline,
        onOpened = {
            if (!openedMarked && request.pendingHandoff) {
                openedMarked = true
                onMarkOpened?.invoke()
            }
        },
        modifier = modifier,
        gone = gone,
    )
}
