package si.goat.mobile.ui.features.inbox

import androidx.compose.foundation.layout.*
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.OutlinedTextField
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.*
import si.goat.mobile.ui.components.GoatInboxCustomAnswer
import si.goat.mobile.ui.components.GoatInboxActionPill
import si.goat.mobile.ui.components.GoatInboxLink
import si.goat.mobile.ui.components.GoatInboxError
import si.goat.mobile.ui.components.GoatInboxQuestionOption
import si.goat.mobile.ui.theme.GoatTheme

/** RN InboxTabScreen.tsx:1115-1200, 1375-1584. */
@Composable
@OptIn(ExperimentalLayoutApi::class)
fun InboxRequestBody(
    item: InboxQueueItem,
    focus: Boolean,
    actions: InboxQueueViewModel,
    state: InboxActionState,
    onApprove: (String) -> Unit,
    onOpenThread: (() -> Unit)?,
    decisionsRoute: Boolean = false,
) {
    val colors = GoatTheme.colors
    val busy = item.responding || item.id in state.busy
    val enabled = item.canOperate && !item.paused && !busy && item.requestRef() != null
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        when (item.kind) {
            InboxQueueKind.APPROVAL -> {
                if (focus) {
                    val (badge, title) = inboxFocusApprovalHeading(item)
                    Text(badge, style = MaterialTheme.typography.labelMedium, color = colors.attention)
                    Text(title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                }
                item.detail?.let { Text(it, color = colors.foreground, style = MaterialTheme.typography.bodyMedium) }
                item.approvalReason?.let { Text(it, color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall) }
                if (focus) item.approvalFullAccessOverride?.let { reason ->
                    var expanded by remember(item.id, item.requestId) { mutableStateOf(false) }
                    GoatInboxLink(stringResource(R.string.inbox_queue_full_access_question), expanded = expanded) { expanded = !expanded }
                    if (expanded) Text(inboxFullAccessExplanation(reason), style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted)
                }
                val capability = if (focus) item.responseCapability == InboxResponseCapability.LIVE
                    else item.responseCapability in listOf(null, InboxResponseCapability.LIVE)
                val options = if (focus) inboxFocusApprovalOptions(item) else item.groupedApprovalOptions
                if (focus && !capability) Text(stringResource(R.string.inbox_queue_not_resumable),
                    style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                if (focus) options.firstNotNullOfOrNull { it.warning }?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = colors.attention)
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    options.forEach { option ->
                        val label = if (!focus) groupedApprovalLabel(option) else option.label
                        GoatInboxActionPill(label, option.decision == "accept", enabled = enabled && capability) { onApprove(option.decision) }
                    }
                }
                if (focus && busy) Text(stringResource(R.string.inbox_queue_waiting_update),
                    style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                if (if (focus) !item.canOperate || item.paused else !item.canOperate && !item.paused) Text(stringResource(R.string.inbox_queue_cannot_approve),
                    style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            InboxQueueKind.QUESTION -> {
                if (focus) Text(stringResource(if (decisionsRoute) R.string.decisions_route_fill else R.string.inbox_queue_answer_continue), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                val canAnswer = enabled && item.responseCapability != InboxResponseCapability.NOT_RESUMABLE
                if (item.responseCapability == InboxResponseCapability.NOT_RESUMABLE) Text(
                    stringResource(R.string.inbox_queue_not_resumable), style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted)
                item.questions.forEach { question ->
                    val draft = actions.draft(item, question)
                    Text(question.text, style = MaterialTheme.typography.bodyMedium, color = colors.foreground)
                    question.options.forEach { option ->
                        val value = option.answerValue()
                        GoatInboxQuestionOption(option.label, option.description,
                            value in draft.selected && draft.custom.isNullOrBlank(), question.multiSelect, canAnswer) {
                            actions.select(item, question, value)
                        }
                    }
                    if (question.allowCustomAnswer) GoatInboxCustomAnswer(draft.custom.orEmpty(), question.text,
                        stringResource(R.string.inbox_queue_custom_answer), canAnswer, multiline = question.initialAnswer != null) { actions.custom(item, question, it) }
                }
                GoatInboxActionPill(stringResource(if (busy) R.string.inbox_queue_waiting_update else R.string.inbox_queue_submit_answers),
                    primary = canAnswer && actions.answers(item) != null, enabled = canAnswer && actions.answers(item) != null,
                    modifier = Modifier.fillMaxWidth()) { actions.submit(item) }
                if (!item.canOperate && !item.paused) Text(stringResource(R.string.inbox_queue_cannot_answer),
                    style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            InboxQueueKind.DECISION -> {
                Text(item.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                item.detail?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) }
                val choice = actions.decisionChoice(item)
                item.decisionOptions.forEach { option ->
                    GoatInboxActionPill(option.label + if (option.id == item.decisionRecommended) stringResource(R.string.inbox_decision_recommended) else "",
                        primary = choice == option.id, enabled = enabled, modifier = Modifier.fillMaxWidth()) { actions.chooseDecision(item, option.id) }
                }
                item.decisionOptions.find { it.id == choice }?.consequence?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                GoatInboxActionPill(stringResource(if (busy) R.string.inbox_decision_waiting else R.string.inbox_decision_submit),
                    primary = true, enabled = enabled && item.decisionOptions.any { it.id == choice }, modifier = Modifier.fillMaxWidth()) {
                    choice?.let { actions.answerDecision(item, it) }
                }
            }
            InboxQueueKind.HANDOFF -> {
                Text(item.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                item.detail?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) }
                if (item.handoffStateLabel != null) {
                    val meta = if (item.desktopHandoff) stringResource(R.string.inbox_queue_desktop_state, item.handoffStateLabel)
                        else "${item.handoffKindLabel ?: stringResource(R.string.inbox_queue_handoff)} · ${item.handoffStateLabel}"
                    Text(meta, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                item.handoffLocation?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foreground) }
                val visible = if (item.handoffOpened) listOf(InboxHandoffAction.COMPLETED, InboxHandoffAction.DECLINED, InboxHandoffAction.CANCELLED)
                    else listOf(InboxHandoffAction.OPENED, InboxHandoffAction.DECLINED, InboxHandoffAction.CANCELLED)
                visible.filter { it in item.handoffActions }.forEach { action ->
                    val label = stringResource(when (action) {
                        InboxHandoffAction.OPENED -> R.string.inbox_handoff_review
                        InboxHandoffAction.COMPLETED -> R.string.inbox_handoff_completed
                        InboxHandoffAction.DECLINED -> R.string.inbox_queue_decline
                        InboxHandoffAction.CANCELLED -> R.string.inbox_handoff_cancel
                    })
                    GoatInboxActionPill(label, primary = action == InboxHandoffAction.OPENED || action == InboxHandoffAction.COMPLETED,
                        enabled = enabled, modifier = Modifier.fillMaxWidth()) { actions.handoff(item, action) }
                }
            }
            InboxQueueKind.SECRET -> InboxSecretBody(item, enabled && item.secretCanAnswer, actions)
        }
        state.errors[item.id]?.let { GoatInboxError(it) }
        if (!focus && onOpenThread != null) GoatInboxLink(stringResource(R.string.inbox_queue_open_thread), onClick = onOpenThread)
    }
}

/** Private inputs stay in composition memory and are never saved in view-model state. */
@Composable
private fun InboxSecretBody(item: InboxQueueItem, enabled: Boolean, actions: InboxQueueViewModel) {
    var fields by remember(item.requestRef()) { mutableStateOf(emptyMap<String, String>()) }
    val colors = GoatTheme.colors
    Text(item.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
    item.detail?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) }
    val inputs = when (item.secretKind) {
        InboxSecretKind.SECRET -> listOf("secret" to item.title)
        InboxSecretKind.LOGIN -> listOf("username" to stringResource(R.string.inbox_secret_username), "password" to stringResource(R.string.inbox_secret_password), "authenticatorSetupKey" to stringResource(R.string.inbox_secret_setup_key))
        InboxSecretKind.CARD -> listOf("number" to stringResource(R.string.inbox_secret_card_number), "expiryMonth" to stringResource(R.string.inbox_secret_expiry_month), "expiryYear" to stringResource(R.string.inbox_secret_expiry_year), "cvc" to stringResource(R.string.inbox_secret_cvc), "name" to stringResource(R.string.inbox_secret_card_name))
    }
    inputs.forEach { (key, label) ->
        val sensitive = key in setOf("secret", "password", "authenticatorSetupKey", "number", "cvc")
        OutlinedTextField(value = fields[key].orEmpty(), onValueChange = { fields = fields + (key to it) },
            label = { Text(label) }, enabled = enabled, modifier = Modifier.fillMaxWidth(),
            keyboardOptions = KeyboardOptions(keyboardType = if (sensitive) KeyboardType.Password else KeyboardType.Text, autoCorrectEnabled = false),
            visualTransformation = if (sensitive) PasswordVisualTransformation() else VisualTransformation.None)
    }
    val answer = when (item.secretKind) {
        InboxSecretKind.SECRET -> InboxSecretReply.Save(fields["secret"].orEmpty())
        InboxSecretKind.LOGIN -> InboxSecretReply.Login(fields["username"].orEmpty(), fields["password"].orEmpty(), fields["authenticatorSetupKey"].orEmpty())
        InboxSecretKind.CARD -> InboxSecretReply.Card(fields)
    }
    GoatInboxActionPill(stringResource(R.string.inbox_secret_save), primary = true,
        enabled = enabled && inboxSecretValid(item.secretKind, answer), modifier = Modifier.fillMaxWidth()) {
        actions.secret(item, answer)
    }
    item.secretPrivacyNote?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
    GoatInboxActionPill(stringResource(R.string.inbox_queue_decline), primary = false, enabled = enabled) {
        actions.secret(item, InboxSecretReply.Decline())
    }
}

/** RN InboxTabScreen.tsx:85-100 translates only the three canonical labels. */
@Composable
private fun groupedApprovalLabel(option: InboxApprovalOption): String = when {
    option.decision == "accept" && option.label == "Allow once" -> stringResource(R.string.inbox_queue_allow_once)
    option.decision == "acceptForSession" && option.label == "Allow session" -> stringResource(R.string.inbox_queue_allow_session)
    option.decision == "decline" && option.label == "Decline" -> stringResource(R.string.inbox_queue_decline)
    else -> option.label
}
