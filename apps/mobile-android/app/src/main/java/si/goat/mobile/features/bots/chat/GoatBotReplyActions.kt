package si.goat.mobile.features.bots.chat

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import si.goat.mobile.features.threads.LocalAiReportOpener

/** What the "..." menu of a reply offers, and what a choice does. */
internal data class GoatBotReplyActions(
    val actions: List<GoatBotMessageActionKind>,
    val perform: (GoatBotMessageActionKind) -> Unit,
)

/** The actions of one reply, with the sheet that Select text opens. */
@Composable
internal fun rememberGoatBotReplyActions(
    text: String,
    entryId: String?,
    failureDetail: String?,
    isStreaming: Boolean,
    canQuote: Boolean,
    onQuote: ((String?) -> Unit)?,
    onCopyFeedback: ((String) -> Unit)?,
    onActionError: ((String) -> Unit)?,
): GoatBotReplyActions {
    val context = LocalContext.current
    val haptic = LocalHapticFeedback.current
    var selectTextOpen by remember(entryId, text) { mutableStateOf(false) }
    val openReport = LocalAiReportOpener.current
    val messageActions = remember(text, isStreaming, canQuote, onQuote) {
        GoatBotMessageActionsResolver.actionsForBotMessage(
            text = text,
            isStreaming = isStreaming,
            canQuote = canQuote && onQuote != null,
        )
    }
    val performAction: (GoatBotMessageActionKind) -> Unit = { action ->
        when (action) {
            GoatBotMessageActionKind.COPY -> {
                if (copyBotMessageToClipboard(context, if (failureDetail == null) text else "$text\n\n$failureDetail")) {
                    haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                    onCopyFeedback?.invoke(GoatBotMessageActionsCopy.COPIED)
                } else {
                    onActionError?.invoke(GoatBotMessageActionsCopy.COPY_FAILED)
                }
            }
            GoatBotMessageActionKind.SELECT_TEXT -> selectTextOpen = true
            GoatBotMessageActionKind.SHARE -> {
                if (!shareBotMessage(context, text)) {
                    onActionError?.invoke(GoatBotMessageActionsCopy.SHARE_FAILED)
                }
            }
            GoatBotMessageActionKind.QUOTE_REPLY -> onQuote?.invoke(null)
            GoatBotMessageActionKind.REPORT -> openReport()
            else -> Unit
        }
    }
    if (selectTextOpen) {
        GoatBotSelectTextSheet(
            text = text,
            onDismiss = { selectTextOpen = false },
        )
    }
    return GoatBotReplyActions(messageActions, performAction)
}

/** The time and the "..." of a [reply], under the last artifact card that belongs to it. */
@Composable
internal fun GoatBotCardFooter(
    reply: GoatBotEntry.Bot,
    createdAtMillis: Long,
    position: GoatBotGroupPosition,
    canQuote: Boolean,
    onQuote: ((String?) -> Unit)?,
    onCopyFeedback: ((String) -> Unit)?,
    onActionError: ((String) -> Unit)?,
) {
    val (actions, perform) = rememberGoatBotReplyActions(
        text = reply.failure?.sentence() ?: reply.text,
        entryId = reply.id,
        failureDetail = reply.failure?.detail,
        isStreaming = false,
        canQuote = canQuote,
        onQuote = onQuote,
        onCopyFeedback = onCopyFeedback,
        onActionError = onActionError,
    )
    val showsTime = createdAtMillis > 0L && (position == GoatBotGroupPosition.LAST || position == GoatBotGroupPosition.SINGLE)
    GoatBotMessageFooter(
        actions = actions,
        onSelect = perform,
        isOwn = false,
        caption = if (showsTime) ({ GoatBotTimeCaption(createdAtMillis = createdAtMillis) }) else null,
    )
}
