package si.goat.mobile.features.threads.detail

import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.flow.combine
import si.goat.mobile.R
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserHandoff
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserHandoffs
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserStep
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.attach.QuestionAttachments
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.adaptive.goatChatColumn
import si.goat.mobile.features.secrets.rememberHeldSecretRequest
import si.goat.mobile.features.secrets.rememberSecretCardConnections
import si.goat.mobile.designsystem.components.endCaptureOnRemoval
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Caps the pending request container height so both the feed above and the composer below remain
 * visible even when an approval card and a question card coexist on phone viewports.
 */
internal fun pendingRequestSlotMaxHeightDp(screenHeightDp: Int, bothPresent: Boolean): Int {
    val fraction = if (bothPresent) 0.30f else 0.40f
    val maxDp = if (bothPresent) 268 else 340
    return (screenHeightDp * fraction).toInt().coerceIn(220, maxDp)
}

/**
 * Takes the step over and opens the agent's browser tab for it, with a button there that tells the agent to go on. Null when
 * the step is not in a browser or no live view is registered.
 */
@Composable
private fun solveInBrowser(handoff: ThreadPendingHandoffRequest, controller: ThreadFeedController, environmentId: String): (() -> Unit)? {
    val navigator = LocalGoatNavigator.current
    val liveViewThread = LocalLiveViewThread.current
    if (handoff.targetKind != ThreadHandoffTargetKind.BROWSER || !navigator.canOpen(GoatRouteName.ThreadBrowserPreview)) return null
    return {
        val id = handoff.requestId
        val thread = liveViewThread?.invoke() ?: GoatThreadRef(environmentId, handoff.threadId)
        val step = combine(controller.openHandoffs, controller.uiState) { open, feed ->
            val now = open.firstOrNull { it.requestId == id }
            RemoteBrowserStep(
                isOpen = now != null,
                canFinish = now?.opened == true && feed.canOperateThread && !feed.isOffline && feed.respondingRequestId == null,
            )
        }
        // The browser view shows what goes wrong with its step, so the thread under it does not.
        suspend fun RemoteBrowserHandoff.isAccepted(sent: Deferred<CoreActionResult>?): Boolean {
            val result = sent?.await() ?: return false
            ((result as? CoreActionResult.QueuedOffline)?.message ?: errorText(result))?.let { message ->
                error = Wave11FText.Raw(message)
                controller.dismissError(message)
            }
            return result == CoreActionResult.Accepted
        }
        RemoteBrowserHandoffs.offer(
            RemoteBrowserHandoff(
                thread, handoff.tabId, step,
                takeOver = { if (!handoff.opened) it.isAccepted(controller.reviewHandoff(id)) },
                complete = { it.isAccepted(controller.respondHandoff(id, InboxHandoffAction.COMPLETED)) },
            ),
        )
        navigator.navigate(GoatRoute.ThreadBrowserPreview(thread, tabId = handoff.tabId))
    }
}

/**
 * The pending request cards between the feed and the composer (RN `ThreadDetailScreen.tsx:1785-1860`): the active
 * approval with its "Pending approvals" pager, then the active question with its "Pending questions" pager. The
 * container is height-capped and vertically scrollable so both cards stay reachable while the feed above and the
 * composer below remain visible.
 */
@Composable
internal fun ThreadPendingRequestSlot(
    feed: ThreadFeedUiState,
    controller: ThreadFeedController,
    environmentId: String,
    hostCalls: ComposerAttachHostCalls,
    onStop: () -> Unit,
    onResendResolved: () -> Unit = {},
) {
    val approval = feed.approval
    val question = feed.question
    val heldSecret = rememberHeldSecretRequest(feed.secretRequest, feed.secretIndex, feed.secretCount, feed.isOffline, controller::selectSecret)
    val secret = heldSecret.request
    val handoff = feed.handoffRequest
    val pendingResend = feed.pendingResend
    val usageLimit = feed.usageLimitRecovery
    val childRequests by controller.childApprovals.requests.collectAsStateWithLifecycle()
    if (approval == null && question == null && secret == null && handoff == null && pendingResend == null &&
        usageLimit == null && childRequests.isEmpty()
    ) return
    val colors = GoatTheme.colors
    val isChecking = !feed.presentation.confirmsRequests && (approval != null || question != null || pendingResend != null)
    val screenHeightDp = LocalConfiguration.current.screenHeightDp
    val presentCount = listOfNotNull(approval, question, secret, handoff, pendingResend, usageLimit).size + childRequests.size
    val bothPresent = presentCount > 1
    val maxSlotHeight = pendingRequestSlotMaxHeightDp(screenHeightDp, bothPresent).dp
    val maxQuestionHeight = maxSlotHeight
    val scroll = rememberScrollState()
    Column(Modifier.goatChatColumn()) {
        Column(
            modifier = Modifier
                .heightIn(max = maxSlotHeight)
                .endCaptureOnRemoval(scroll)
                .verticalScroll(scroll)
                .padding(horizontal = 16.dp)
                .padding(bottom = if (bothPresent) 8.dp else 12.dp),
            verticalArrangement = Arrangement.spacedBy(if (bothPresent) 8.dp else 12.dp),
        ) {
            if (isChecking) Text(stringResource(R.string.b24o_request_checking), style = PendingNoteStyle, color = colors.foregroundMuted)
            if (approval != null && feed.approvalPresentation != null) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    ThreadPendingRequestPager(
                        index = feed.approvalIndex,
                        count = feed.approvalCount,
                        label = stringResource(R.string.b33_pending_approvals),
                        onPrev = { controller.selectApproval(-1) },
                        onNext = { controller.selectApproval(1) },
                    )
                    ThreadPendingApprovalCard(
                        approval = approval,
                        presentation = feed.approvalPresentation,
                        canOperateThread = feed.canOperateThread,
                        responding = feed.respondingRequestId == approval.requestId,
                        isChecking = isChecking,
                        closed = feed.approvalClosed,
                        compact = bothPresent,
                        onRespond = { decision -> controller.respondToApproval(approval.requestId, decision) },
                        onLoadWhole = { controller.loadWholeApproval(approval.requestId) },
                    )
                }
            }
            if (question != null) {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    ThreadPendingRequestPager(
                        index = feed.questionIndex,
                        count = feed.questionCount,
                        label = stringResource(R.string.b33_pending_questions),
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
                        responding = isChecking || feed.respondingRequestId == question.requestId,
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
            if (childRequests.isNotEmpty()) {
                val navigator = LocalGoatNavigator.current
                ThreadChildApprovals(
                    requests = childRequests,
                    onRespond = controller.childApprovals::respond,
                    onOpenWorker = remember(navigator, environmentId) { threadLinkOpener(navigator, environmentId) },
                )
            }
            if (secret != null) {
                val connections = rememberSecretCardConnections(secret, hostCalls as? GoatCoreClient)
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    ThreadPendingRequestPager(
                        index = feed.secretIndex,
                        count = feed.secretCount,
                        label = stringResource(R.string.b33_pending_secrets),
                        onPrev = { controller.selectSecret(-1) },
                        onNext = { controller.selectSecret(1) },
                    )
                    val summary = secret.inboxItem?.takeUnless { secret.isNamed }
                    if (summary != null) ThreadRequestSummaryCard(summary) { controller.listedRequests.retry(summary) } else ThreadSecretRequestCard(
                        request = secret,
                        canOperateThread = feed.canOperateThread,
                        responding = feed.respondingRequestId == secret.requestId,
                        onSubmit = { reply, path ->
                            val calls = connections.calls
                            controller.submitSecret(secret.requestId, reply, if (calls != null && path != null) ({ calls.answer(path, secret.requestId, reply) }) else null)
                        },
                        onDecline = { controller.declineSecret(secret.requestId) },
                        onMarkOpened = { controller.markSecretOpened(secret.requestId) },
                        connections = connections,
                        gone = heldSecret.gone,
                    )
                }
            }
            if (handoff != null) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    ThreadPendingRequestPager(
                        index = feed.handoffIndex,
                        count = feed.handoffCount,
                        label = stringResource(R.string.b33_pending_handoffs),
                        onPrev = { controller.selectHandoff(-1) },
                        onNext = { controller.selectHandoff(1) },
                    )
                    val summary = handoff.inboxItem?.takeUnless { handoff.isNamed }
                    if (summary != null) ThreadRequestSummaryCard(summary) { controller.listedRequests.retry(summary) } else ThreadHumanHandoffCard(
                        request = handoff,
                        // One answer at a time: the controller takes none while another is on its way.
                        canOperateThread = feed.canOperateThread && (feed.respondingRequestId == null || feed.respondingRequestId == handoff.requestId),
                        isOffline = feed.isOffline,
                        responding = feed.respondingRequestId == handoff.requestId,
                        onReview = { controller.reviewHandoff(handoff.requestId) },
                        onComplete = { controller.respondHandoff(handoff.requestId, InboxHandoffAction.COMPLETED) },
                        onDecline = { controller.respondHandoff(handoff.requestId, InboxHandoffAction.DECLINED) },
                        onCancel = { controller.respondHandoff(handoff.requestId, InboxHandoffAction.CANCELLED) },
                        onSolve = solveInBrowser(handoff, controller, environmentId),
                        onAllowAlways = if (handoff.isAppRequest) {
                            { controller.respondHandoff(handoff.requestId, InboxHandoffAction.ALLOW_ALWAYS) }
                        } else null,
                    )
                }
            }
            if (pendingResend != null) {
                val resendInFlight = when (feed.respondingRequestId) {
                    "${pendingResend.requestId}:resend" -> ThreadResendInFlightAction.RESEND
                    "${pendingResend.requestId}:dropped" -> ThreadResendInFlightAction.DROP
                    else -> null
                }
                ThreadUnconfirmedResendBanner(
                    request = pendingResend,
                    canOperateThread = feed.canOperateThread,
                    responding = isChecking || resendInFlight != null || feed.respondingRequestId == pendingResend.requestId,
                    inFlightAction = resendInFlight,
                    onResend = { controller.respondToResend(pendingResend.requestId, resend = true, onResolved = onResendResolved) },
                    onDrop = { controller.respondToResend(pendingResend.requestId, resend = false, onResolved = onResendResolved) },
                )
            }
            if (usageLimit != null) {
                ThreadUsageLimitRecoveryCard(
                    recovery = usageLimit,
                    canOperateThread = feed.canOperateThread,
                    responding = feed.respondingRequestId == usageLimit.requestId ||
                        feed.respondingRequestId == "usage-retry:${usageLimit.runId}" ||
                        feed.respondingRequestId == "usage-snooze:${usageLimit.runId ?: usageLimit.requestId}",
                    onRetry = { usageLimit.runId?.let(controller::retryUsageLimit) },
                    onDismiss = { controller.dismissUsageLimit(usageLimit.requestId, usageLimit.runId) },
                    onToggleSnooze = if (usageLimit.canSchedule) controller::toggleUsageLimitSnooze else null,
                )
            }
        }
        // Outside of what scrolls. The question card fills that area, and below it a refusal was out of sight.
        feed.errorMessage?.let {
            Text(it, Modifier.padding(horizontal = 16.dp).padding(bottom = 12.dp).semantics { liveRegion = LiveRegionMode.Polite }, style = PendingNoteStyle, color = colors.danger)
        }
    }
}
