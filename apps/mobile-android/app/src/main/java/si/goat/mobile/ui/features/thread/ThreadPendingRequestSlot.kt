package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.ComposerAttachHostCalls
import si.goat.mobile.features.composerattach.QuestionAttachments
import si.goat.mobile.ui.adaptive.goatChatColumn
import si.goat.mobile.ui.theme.GoatTheme

/**
 * The pending request cards between the feed and the composer (RN `ThreadDetailScreen.tsx:1785-1860`): the active
 * approval with its "Pending approvals" pager, then the active question with its "Pending questions" pager. While a
 * question is up the composer slot is hidden (`:944-947`), so the question card owns that space.
 */
@Composable
internal fun ThreadPendingRequestSlot(feed: ThreadFeedUiState, controller: ThreadFeedController, environmentId: String, hostCalls: ComposerAttachHostCalls, onStop: () -> Unit) {
    val approval = feed.approval
    val question = feed.question
    if (approval == null && question == null) return
    val colors = GoatTheme.colors
    val maxQuestionHeight = (LocalConfiguration.current.screenHeightDp * 0.6f).dp
    Column(
        modifier = Modifier.goatChatColumn().padding(horizontal = 16.dp).padding(bottom = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (approval != null && feed.approvalPresentation != null) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ThreadPendingRequestPager(
                    index = feed.approvalIndex,
                    count = feed.approvalCount,
                    label = "Pending approvals",
                    onPrev = { controller.selectApproval(-1) },
                    onNext = { controller.selectApproval(1) },
                )
                ThreadPendingApprovalCard(
                    approval = approval,
                    presentation = feed.approvalPresentation,
                    canOperateThread = feed.canOperateThread,
                    responding = feed.respondingRequestId == approval.requestId,
                    closed = feed.approvalClosed,
                    onRespond = { decision -> controller.respondToApproval(approval.requestId, decision) },
                )
            }
        }
        if (question != null) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                ThreadPendingRequestPager(
                    index = feed.questionIndex,
                    count = feed.questionCount,
                    label = "Pending questions",
                    onPrev = { controller.selectQuestion(-1) },
                    onNext = { controller.selectQuestion(1) },
                )
                ThreadPendingQuestionCard(
                    request = question,
                    drafts = ThreadQuestionDraftView(
                        selectedValues = { questionId -> controller.selectedValues(question.requestId, questionId) },
                        customAnswer = { questionId -> controller.customAnswer(question.requestId, questionId, question.questions.firstOrNull { it.id == questionId }?.initialAnswer) },
                    ),
                    canSubmit = feed.questionAnswers != null,
                    canOperateThread = feed.canOperateThread,
                    responding = feed.respondingRequestId == question.requestId,
                    collapsed = feed.questionCollapsed,
                    maxHeight = maxQuestionHeight,
                    onToggleCollapsed = controller::toggleQuestionCollapsed,
                    onSelectOption = { q, value -> controller.selectUserInputOption(question.requestId, q, value) },
                    onChangeCustomAnswer = { questionId, text ->
                        controller.changeUserInputCustomAnswer(question.requestId, questionId, text)
                    },
                    onSubmit = controller::submitUserInput,
                    onDismiss = controller::dismissUserInput,
                    onStop = onStop,
                    attachmentControl = { questionId, enabled, content ->
                        QuestionAttachments(
                            askId = question.requestId,
                            questionId = questionId,
                            allowCustomAnswer = true,
                            environmentId = environmentId,
                            attachments = controller.questionAttachments(question.requestId, questionId),
                            otherQuestionsAttachmentCount = controller.otherQuestionAttachmentCount(question.requestId, questionId),
                            disabled = !enabled || !feed.canOperateThread,
                            hostCalls = hostCalls,
                            onAttachmentsAdded = { controller.addQuestionAttachments(question.requestId, questionId, it) },
                            onRemoveAttachment = { controller.removeQuestionAttachment(question.requestId, questionId, it) },
                            customAnswerContent = { content() },
                        )
                    },
                )
            }
        }
        feed.errorMessage?.let { Text(it, style = PendingNoteStyle, color = colors.danger) }
    }
}
