package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.VerifiedUser
import androidx.compose.material3.Icon
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import si.goat.mobile.designsystem.components.GoatCard
import si.goat.mobile.designsystem.components.GoatPillButton
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.inbox.InboxSecretProvider
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.threads.RequestResponseCapability

private val CARD_INPUT_FIELDS = listOf(
    "number" to "Card number",
    "expiryMonth" to "Expiry month",
    "expiryYear" to "Expiry year",
    "cvc" to "CVC",
    "name" to "Name on card",
)

private val SENSITIVE_SECRET_KEYS = setOf("secret", "password", "authenticatorSetupKey", "number", "cvc")

/** Fail-closed validation matching RN `secretRequestAnswerInput` (`SecretRequestCard.tsx:288-304`). */
fun isSecretReplyValid(kind: InboxSecretKind, reply: InboxSecretReply): Boolean = when (reply.kind) {
    "decline" -> true
    "save" -> kind == InboxSecretKind.SECRET && !reply.fields["secret"].isNullOrBlank()
    "reference" -> kind == InboxSecretKind.SECRET &&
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

/**
 * In-thread `SecretRequestCard` (`B18-DTL-01` / `S2-13`, matching RN `SecretRequestCard.tsx` and
 * iOS Build 17). Secret field values live exclusively in non-saved composition memory, use masked
 * password input with autofill/autocorrect disabled, and are cleared immediately upon submission or
 * decline.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ThreadSecretRequestCard(
    request: ThreadPendingSecretRequest,
    canOperateThread: Boolean,
    responding: Boolean,
    onSubmit: (InboxSecretReply) -> Unit,
    onDecline: () -> Unit,
    onMarkOpened: (() -> Unit)? = null,
    errorMessage: String? = null,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    // Strictly `remember` (never `rememberSaveable`) so secrets are never written to saved-instance state.
    var fields by remember(request.requestId, request.kind, request.providers) {
        mutableStateOf<Map<String, String>>(emptyMap())
    }
    var selectedProviderId by remember(request.requestId, request.providers) { mutableStateOf("") }
    var openedMarked by remember(request.requestId) { mutableStateOf(false) }

    val canRespond = request.responseCapability == RequestResponseCapability.LIVE
    val enabled = canOperateThread && canRespond && !responding

    val currentReply = when (request.kind) {
        InboxSecretKind.SECRET -> if (selectedProviderId.isEmpty()) {
            InboxSecretReply.Save(fields["secret"].orEmpty())
        } else {
            InboxSecretReply.Reference(selectedProviderId, fields["secret"].orEmpty())
        }
        InboxSecretKind.LOGIN -> InboxSecretReply.Login(
            username = fields["username"].orEmpty(),
            password = fields["password"].orEmpty(),
            key = fields["authenticatorSetupKey"].orEmpty(),
        )
        InboxSecretKind.CARD -> InboxSecretReply.Card(fields)
    }
    val canSubmit = enabled && isSecretReplyValid(request.kind, currentReply)

    GoatCard(radius = PendingCardRadius, modifier = modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(Icons.Outlined.Lock, null, tint = colors.foregroundMuted, modifier = Modifier.size(13.dp))
                    Text(
                        text = "Secret requested",
                        style = PendingBadgeStyle,
                        color = colors.foregroundMuted,
                        modifier = Modifier.semantics { heading() },
                    )
                }
                Text(text = request.label, style = PendingTitleStyle, color = colors.foreground)
                if (request.reason.isNotBlank()) {
                    Text(text = request.reason, style = PendingBodyStyle, color = colors.foregroundMuted)
                }
            }

            if (request.kind == InboxSecretKind.SECRET && request.providers.isNotEmpty()) {
                val options = listOf(InboxSecretProvider("", "Enter value")) + request.providers
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.semantics { contentDescription = "Secret source" },
                ) {
                    options.forEach { provider ->
                        val isSelected = selectedProviderId == provider.id
                        if (isSelected) {
                            GoatPrimaryButton(
                                text = provider.label,
                                enabled = enabled,
                                onClick = {
                                    selectedProviderId = provider.id
                                    fields = emptyMap()
                                },
                                modifier = Modifier.semantics {
                                    role = Role.RadioButton
                                    selected = true
                                },
                            )
                        } else {
                            GoatPillButton(
                                text = provider.label,
                                enabled = enabled,
                                onClick = {
                                    selectedProviderId = provider.id
                                    fields = emptyMap()
                                },
                                modifier = Modifier.semantics {
                                    role = Role.RadioButton
                                    selected = false
                                },
                            )
                        }
                    }
                }
            }

            val inputSpecs = when (request.kind) {
                InboxSecretKind.SECRET -> listOf("secret" to request.label)
                InboxSecretKind.LOGIN -> listOf(
                    "username" to "Username",
                    "password" to "Password",
                    "authenticatorSetupKey" to "Authenticator setup key (optional)",
                )
                InboxSecretKind.CARD -> CARD_INPUT_FIELDS
            }

            inputSpecs.forEach { (key, fieldLabel) ->
                val isSensitive = key in SENSITIVE_SECRET_KEYS && selectedProviderId.isEmpty()
                val placeholderText = when {
                    key == "secret" && selectedProviderId.isNotEmpty() -> "op://vault/item/field"
                    key == "secret" -> request.placeholder ?: "Enter secret"
                    else -> fieldLabel
                }
                OutlinedTextField(
                    value = fields[key].orEmpty(),
                    onValueChange = { next -> fields = fields + (key to next) },
                    label = { Text(fieldLabel) },
                    placeholder = { Text(placeholderText) },
                    enabled = enabled,
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(
                        keyboardType = if (isSensitive) KeyboardType.Password else KeyboardType.Text,
                        autoCorrectEnabled = false,
                    ),
                    visualTransformation = if (isSensitive) {
                        PasswordVisualTransformation()
                    } else {
                        VisualTransformation.None
                    },
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics {
                            contentDescription = fieldLabel
                            if (isSensitive) stateDescription = "Hidden"
                        }
                        .onFocusChanged { focusState ->
                            if (focusState.isFocused && enabled && !openedMarked && request.pendingHandoff) {
                                openedMarked = true
                                onMarkOpened?.invoke()
                            }
                        },
                )
            }

            if (!canRespond) {
                Text(
                    text = "The provider process for this request is no longer available. Interrupt or restart the run to continue.",
                    style = PendingBodyStyle,
                    color = colors.foregroundMuted,
                )
            }

            if (!errorMessage.isNullOrBlank()) {
                Text(
                    text = errorMessage,
                    style = PendingNoteStyle,
                    color = colors.danger,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }

            GoatPrimaryButton(
                text = if (responding) "Saving…" else "Save securely",
                enabled = canSubmit,
                fullWidth = true,
                onClick = {
                    val replyToSend = currentReply
                    fields = emptyMap()
                    onSubmit(replyToSend)
                },
            )

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(
                    modifier = Modifier.weight(1f),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.VerifiedUser,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(14.dp),
                    )
                    Text(
                        text = request.privacyNote,
                        style = PendingNoteStyle,
                        color = colors.foregroundMuted,
                    )
                }
                TextButton(
                    enabled = enabled,
                    onClick = {
                        fields = emptyMap()
                        onDecline()
                    },
                ) {
                    Text("Decline", color = if (enabled) colors.foreground else colors.foregroundTertiary)
                }
            }

            if (!canOperateThread) {
                Text(
                    text = "This connection cannot answer secret requests.",
                    style = PendingNoteStyle,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}
