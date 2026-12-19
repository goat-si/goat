package si.goat.mobile.ui.features.inbox

import androidx.compose.foundation.layout.*
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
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
            InboxQueueKind.DECISION, InboxQueueKind.HANDOFF, InboxQueueKind.SECRET -> {
                Text(item.title, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                item.detail?.let { Text(it, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) }
                if (item.kind == InboxQueueKind.HANDOFF && item.handoffStateLabel != null) {
                    val meta = if (item.desktopHandoff) stringResource(R.string.inbox_queue_desktop_state, item.handoffStateLabel)
                        else "${item.handoffKindLabel ?: stringResource(R.string.inbox_queue_handoff)} · ${item.handoffStateLabel}"
                    Text(meta, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
            }
        }
        state.errors[item.id]?.let { GoatInboxError(it) }
        if (!focus && onOpenThread != null) GoatInboxLink(stringResource(R.string.inbox_queue_open_thread), onClick = onOpenThread)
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
