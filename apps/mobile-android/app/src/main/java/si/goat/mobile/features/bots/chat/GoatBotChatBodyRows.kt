package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.HISTORY_GAP_STUCK
import si.goat.mobile.core.rpc.isHistoryGapId
import si.goat.mobile.core.rpc.isTooLargeLineId
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderRetainedCard
import si.goat.mobile.features.bots.work.LocalBotChatRequests
import si.goat.mobile.features.threads.detail.ThreadHistoryGapRow
import si.goat.mobile.features.threads.detail.ThreadTooLargeLineRow

@Composable
internal fun GoatBotEntryBody(
    entry: GoatBotEntry,
    position: GoatBotGroupPosition,
    showReceipt: Boolean,
    botName: String,
    canAnswer: Boolean,
    state: GoatBotFullUiState,
    loadAvatarImage: (suspend (String) -> ByteArray?)? = null,
    onOpenArtifact: ((String, Int?) -> Unit)?,
    onAnswer: (String, Int) -> Unit,
    onAnswerFreeform: ((String, String) -> Unit)? = null,
    onAnswerForm: ((String, Map<String, List<String>>) -> Unit)? = null,
    onRespond: (String, String) -> Unit,
    onResolve: (String, Boolean) -> Unit,
    onRetryMessage: ((String) -> Unit)? = null,
    onEditMessage: ((String) -> Unit)? = null,
    onDiscardMessage: ((String) -> Unit)? = null,
    quotes: GoatBotQuoteActions? = null,
    onCopyFeedback: ((String) -> Unit)? = null,
    onActionError: ((String) -> Unit)? = null,
    replyFold: GoatBotReplyFold? = null,
    /** Find stands on this entry, so what it folds away opens. */
    isFound: Boolean = false,
    /** Reads the messages of a gap again that could not be loaded. */
    onReadGap: (() -> Unit)? = null,
    hasFooter: Boolean = true,
    /** The reply whose time and "..." stand under this artifact card. */
    footerReply: GoatBotEntry.Bot? = null,
) {
    val onQuote: ((String?) -> Unit)? = remember(quotes, entry) { quotes?.let { { selected -> it.onQuote(entry, selected) } } }
    when (entry) {
        is GoatBotEntry.User -> GoatBotUserBubble(
            entry = entry,
            botName = botName,
            showReceipt = showReceipt,
            canRetry = canAnswer,
            onRetry = onRetryMessage?.let { cb -> { cb(entry.id) } },
            onEdit = onEditMessage?.takeIf { entry.canReturnToComposer }?.let { cb -> { cb(entry.id) } },
            onDiscard = onDiscardMessage?.let { cb -> { cb(entry.id) } },
            canQuote = canAnswer && state.editingQueuedId == null,
            onQuote = onQuote,
            onOpenQuote = quotes?.onOpen,
            onCopyFeedback = onCopyFeedback,
            onActionError = onActionError,
        )
        is GoatBotEntry.Bot -> {
            if (entry.text.isNotBlank() || entry.attachments.isNotEmpty()) {
                val snap = state.snapshot
                GoatBotProseRow(
                    text = entry.failure?.sentence() ?: entry.text,
                    failureDetail = entry.failure?.detail,
                    attachments = entry.attachments,
                    botName = botName,
                    tone = entry.tone,
                    proactive = entry.proactive,
                    position = position,
                    createdAtMillis = entry.createdAtMillis,
                    isStreaming = entry.id.startsWith("streaming-"),
                    botId = snap?.botId,
                    isMember = snap?.isMember == true,
                    avatar = snap?.avatar.orEmpty(),
                    avatarColor = snap?.avatarColor,
                    avatarImageUrl = snap?.avatarImageUrl,
                    avatarCrop = snap?.avatarCrop,
                    loadAvatarImage = loadAvatarImage,
                    visualScopeId = "goat-bot:${entry.id}",
                    entryId = entry.id,
                    fold = replyFold,
                    canQuote = canAnswer && state.editingQueuedId == null,
                    onQuote = onQuote,
                    onCopyFeedback = onCopyFeedback,
                    onActionError = onActionError,
                    hasFooter = hasFooter,
                )
            }
            // An open request is answered in the dock, with all its questions. Its card stays once it is answered.
            val docked = entry.isQuestionOpen && LocalBotChatRequests.current.any { it.requestId == entry.askId }
            if (entry.form != null && entry.isQuestionOpen && !docked) {
                GoatBotQuestionForm(
                    entryId = entry.rowKey,
                    form = entry.form,
                    canAnswer = canAnswer && onAnswerForm != null,
                    isSending = entry.id in state.answeringMessageIds,
                    onAnswer = { answers -> onAnswerForm?.invoke(entry.id, answers) },
                )
            } else if (entry.isQuestion && !docked) {
                GoatBotQuestionCard(
                    entry = entry,
                    canAnswer = canAnswer && entry.id !in state.answeringMessageIds,
                    onAnswer = { index -> onAnswer(entry.id, index) },
                    onAnswerFreeform = onAnswerFreeform?.let { cb -> { text -> cb(entry.id, text) } },
                    isSending = entry.id in state.answeringMessageIds,
                )
            }
        }
        is GoatBotEntry.WorkResult -> GoatBotWorkResultRow(entry, isFound)
        is GoatBotEntry.WorkLog -> if (state.snapshot?.showsTaskSteps == true) GoatBotWorkLogRow(entry = entry)
        is GoatBotEntry.Approval -> GoatBotApprovalCard(
            entry = entry,
            respondingApprovalId = state.respondingApprovalId,
            closed = entry.request.requestId in state.closedApprovalIds,
            onRespond = { optionId -> onRespond(entry.request.requestId, optionId) },
            threadId = state.snapshot?.let { chat ->
                chat.activeThreadId?.let { HostScopedThreadId.format(chat.environmentId.orEmpty(), HostScopedThreadId.parse(it).threadId) }
            },
        )
        is GoatBotEntry.Proposal -> GoatBotProposalCard(
            proposal = entry.proposal,
            settled = state.settledProposals[entry.proposal.proposalId],
            saving = entry.proposal.proposalId in state.savingProposalIds,
            nowMillis = state.nowMillis,
            onResolve = { accept -> onResolve(entry.proposal.proposalId, accept) },
        )
        is GoatBotEntry.Artifact -> Column {
            GoatBotArtifactCard(entry, isOnline = state.snapshot?.isOnline != false, onOpen = onOpenArtifact)
            if (footerReply != null) {
                GoatBotCardFooter(
                    reply = footerReply,
                    createdAtMillis = entry.createdAtMillis,
                    position = position,
                    canQuote = canAnswer && state.editingQueuedId == null,
                    onQuote = remember(quotes, footerReply) { quotes?.let { { selected -> it.onQuote(footerReply, selected) } } },
                    onCopyFeedback = onCopyFeedback,
                    onActionError = onActionError,
                )
            }
        }
        is GoatBotEntry.HtmlRender -> ThreadHtmlRenderRetainedCard(
            row = ThreadFeedRow.HtmlRender(
                key = entry.id,
                itemId = entry.itemId,
                runId = entry.runId,
                reference = entry.reference,
                fallbackTitle = entry.fallbackTitle,
                allowProbedNoRender = entry.allowProbedNoRender,
            ),
        )
        is GoatBotEntry.PeerMessage -> GoatBotPeerMessageRow(entry, isFound)
        is GoatBotEntry.Event -> if (isHistoryGapId(entry.id)) {
            ThreadHistoryGapRow(isStuck = entry.text == HISTORY_GAP_STUCK, onRetry = onReadGap)
        } else if (isTooLargeLineId(entry.id)) {
            ThreadTooLargeLineRow()
        } else if (GoatBotSessionCleared.isSessionClearedEntryId(entry.id)) {
            GoatBotSessionClearedDividerRow(entryId = entry.id)
        } else if (entry.isNotice) {
            GoatBotNoticeRow(entry.text, entry.createdAtMillis)
        } else {
            GoatBotEventRow(entry.text)
        }
    }
}
