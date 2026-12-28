package si.goat.mobile.features.inbox

import androidx.compose.foundation.layout.*
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.features.threads.detail.CutArgumentsNote
import si.goat.mobile.features.threads.detail.ThreadCodeCellApprovalDetails
import si.goat.mobile.features.threads.responseCapability
import si.goat.mobile.features.bots.string
import si.goat.mobile.features.secrets.InboxSecretRequest
import si.goat.mobile.designsystem.components.GoatInboxCustomAnswer
import si.goat.mobile.designsystem.components.GoatInboxActionPill
import si.goat.mobile.designsystem.components.GoatInboxLink
import si.goat.mobile.designsystem.components.GoatInboxError
import si.goat.mobile.designsystem.components.GoatInboxQuestionOption
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.botPlainLine
import si.goat.mobile.features.bots.RoutedMarkdown
import si.goat.mobile.designsystem.l10n.appCopy
import si.goat.mobile.features.settings.agentapprovals.AgentApprovalsCore
import si.goat.mobile.features.settings.agentapprovals.UnverifiedAgentReasonBox
import si.goat.mobile.features.settings.agentapprovals.rememberAgentApprovalsStrings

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
    onOpenSideChat: ((threadId: String) -> Unit)? = null,
) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    InboxRequestEffect(item, actions)
    val busy = item.responding || item.id in state.busy
    val enabled = item.canOperate && !item.paused && !busy && item.requestRef() != null
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        // A secret is given in its thread, which this card opens in any case.
        if (!item.showsRequest() && item.kind != InboxQueueKind.SECRET) InboxRequestPlaceholder(item, actions) else when (item.kind) {
            InboxQueueKind.APPROVAL -> {
                val heading = if (focus) inboxFocusApprovalHeading(item) else null
                heading?.let { (badge, title) ->
                    Text(tr.phrase(badge), style = MaterialTheme.typography.labelMedium, color = colors.attention)
                    Text(tr.phrase(title), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                }
                if (item.humanApproval != null) {
                    HumanApprovalCardSection(item.humanApproval)
                    if (item.humanApproval.actionSummary.isBlank()) {
                        val fallbackDetail = item.detail?.let(AgentApprovalsCore::sanitizeUnverifiedReason)
                        if (fallbackDetail != null) {
                            UnverifiedAgentReasonBox(fallbackDetail, rememberAgentApprovalsStrings().unverified)
                        }
                    }
                } else {
                    item.detail?.let { Text(it, color = colors.foreground, style = MaterialTheme.typography.bodyMedium) }
                    item.approvalReason?.takeIf { it != heading?.second }?.let { Text(it, color = colors.foregroundMuted, style = MaterialTheme.typography.bodySmall) }
                }
                if (focus) item.approvalFullAccessOverride?.let { reason ->
                    var expanded by remember(item.id, item.requestId) { mutableStateOf(false) }
                    GoatInboxLink(stringResource(R.string.inbox_queue_full_access_question), expanded = expanded) { expanded = !expanded }
                    if (expanded) Text(tr.phrase(inboxFullAccessExplanation(reason)), style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted)
                }
                item.codeCell?.let { ThreadCodeCellApprovalDetails(it) }
                if (item.codeCell?.isArgumentsCut == true) CutArgumentsNote()
                if (item.isTextCut) Text(stringResource(R.string.b34_approval_cut), style = MaterialTheme.typography.bodySmall, color = colors.attention)
                val capability = item.isApprovalLive(grouped = !focus)
                val options = if (focus) inboxFocusApprovalOptions(item) else item.groupedApprovalOptions
                InboxNotResumable(item)
                if (focus) options.firstNotNullOfOrNull { it.warning }?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = colors.attention)
                }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    options.forEach { option ->
                        val label = if (!focus) groupedApprovalLabel(option) else tr.phrase(option.label)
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
                val canAnswer = enabled && item.isRequestLive()
                InboxNotResumable(item)
                item.questions.forEach { question ->
                    val draft = actions.draft(item, question)
                    RoutedMarkdown(question.text, item.environmentId, threadId = item.threadId)
                    question.options.forEach { option ->
                        val value = option.answerValue()
                        GoatInboxQuestionOption(option.label, option.description,
                            value in draft.selected && draft.custom.isNullOrBlank(), question.multiSelect, canAnswer) {
                            actions.select(item, question, value)
                        }
                    }
                    if (question.allowCustomAnswer) GoatInboxCustomAnswer(draft.custom.orEmpty(), botPlainLine(question.text),
                        stringResource(R.string.inbox_queue_custom_answer), canAnswer, multiline = question.initialAnswer != null) { actions.custom(item, question, it) }
                }
                val canSubmit = canAnswer && (actions.answers(item) != null || onOpenSideChat != null && actions.opensSideChat(item))
                GoatInboxActionPill(stringResource(if (busy) R.string.inbox_queue_waiting_update else R.string.inbox_queue_submit_answers),
                    primary = canSubmit, enabled = canSubmit, modifier = Modifier.fillMaxWidth()) { actions.submit(item, onOpenSideChat) }
                if (item.isDismissibleQuestion()) TextButton({ actions.dismissQuestion(item) }, Modifier.fillMaxWidth(), enabled) {
                    Text(stringResource(R.string.b23t_input_dismiss), color = colors.foreground.copy(alpha = if (enabled) 1f else .5f))
                }
                if (!item.canOperate && !item.paused) Text(stringResource(R.string.inbox_queue_cannot_answer),
                    style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
            }
            InboxQueueKind.DECISION -> {
                Text(inboxItemTitle(item), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                item.detail?.let { RoutedMarkdown(if (item.isResend) resendDetail(it) else it, item.environmentId, threadId = item.threadId) }
                val resumable = item.isRequestLive()
                val canAnswerDecision = enabled && resumable
                InboxNotResumable(item)
                if (!item.canOperate && !item.paused) Text(stringResource(R.string.inbox_decision_unavailable),
                    style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                val choice = actions.decisionChoice(item)
                item.decisionOptions.forEach { option ->
                    GoatInboxActionPill(decisionLabel(item, option) + if (option.id == item.decisionRecommended) stringResource(R.string.inbox_decision_recommended) else "",
                        primary = choice == option.id, enabled = canAnswerDecision, modifier = Modifier.fillMaxWidth()) { actions.chooseDecision(item, option.id) }
                }
                item.decisionOptions.find { it.id == choice }?.consequence?.let {
                    Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
                GoatInboxActionPill(stringResource(if (busy) R.string.inbox_decision_waiting else R.string.inbox_decision_submit),
                    primary = true, enabled = canAnswerDecision && item.decisionOptions.any { it.id == choice }, modifier = Modifier.fillMaxWidth()) {
                    choice?.let { actions.answerDecision(item, it) }
                }
            }
            InboxQueueKind.HANDOFF -> {
                InboxNotResumable(item)
                InboxHandoffBody(
                    item = item,
                    enabled = enabled && item.isRequestLive(),
                    busy = busy,
                    openedHuman = item.handoffHuman ?: state.openedHandoff(item),
                    actions = actions,
                )
            }
            InboxQueueKind.SECRET -> {
                if (item.showsRequest()) InboxNotResumable(item)
                InboxSecretRequest(
                    item, enabled && item.secretCanAnswer && item.isRequestLive(), stringResource(R.string.inbox_queue_decline),
                ) { actions.secret(item, InboxSecretReply.Decline()) }
            }
        }
        state.errors[item.id]?.let { GoatInboxError(tr.phrase(it)) }
        if ((!focus || item.isTextCut) && onOpenThread != null) GoatInboxLink(stringResource(R.string.inbox_queue_open_thread), onClick = onOpenThread)
    }
}

/** A resend request has two fixed answers, named by this app. The options of any other decision are the words of whoever asks. */
@Composable
private fun decisionLabel(item: InboxQueueItem, option: InboxDecisionOption): String {
    return when {
        item.isResend && option.id == "resend" && option.label == "Resend" -> stringResource(R.string.b30_resend_send)
        item.isResend && option.id == "dropped" && option.label == "Drop" -> stringResource(R.string.b30_resend_drop)
        else -> option.label
    }
}

private val InboxQueueItem.isResend: Boolean
    get() = kind == InboxQueueKind.DECISION && decisionOptions.map { it.id }.toSet() == setOf("resend", "dropped")

/** The title of a card. For a resend request the computer writes a fixed sentence, which is shown in the phone's language. */
@Composable
internal fun inboxItemTitle(item: InboxQueueItem): String = if (item.isResend) appCopy().message(item.title) else item.title

/** That sentence, and below it the messages as they were written. */
@Composable
private fun resendDetail(detail: String): String {
    val sentence = detail.substringBefore("\n\n")
    return appCopy().message(sentence) + detail.removePrefix(sentence)
}

/** RN InboxTabScreen.tsx:85-100 translates only the three canonical labels. */
@Composable
private fun groupedApprovalLabel(option: InboxApprovalOption): String = when {
    option.decision == "accept" && option.label == "Allow once" -> stringResource(R.string.inbox_queue_allow_once)
    option.decision == "acceptForSession" && option.label == "Allow session" -> stringResource(R.string.inbox_queue_allow_session)
    option.decision == "decline" && option.label == "Decline" -> stringResource(R.string.inbox_queue_decline)
    else -> option.label
}
