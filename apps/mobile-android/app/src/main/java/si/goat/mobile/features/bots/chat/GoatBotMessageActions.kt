package si.goat.mobile.features.bots.chat

import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import androidx.annotation.StringRes
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.outlined.Flag
import androidx.compose.material.icons.outlined.FormatQuote
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.SelectAll
import androidx.compose.material.icons.outlined.Share
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatMenu
import si.goat.mobile.designsystem.components.GoatMenuAction
import si.goat.mobile.designsystem.components.MessageMoreButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

/**
 * Actions of a GOAT Bot message, in the "..." menu under it and for TalkBack, matching RN
 * `apps/mobile/src/features/goat-bot/GoatBotMessageActions.tsx` (Copy, Select text, Share)
 * plus Quote reply and delivery recovery actions (Retry / Edit / Cancel queued / Delete).
 */
enum class GoatBotMessageActionKind(
    @StringRes val label: Int,
    val destructive: Boolean = false,
) {
    COPY(R.string.action_copy),
    SELECT_TEXT(R.string.b33_select_text),
    SHARE(R.string.action_share),
    QUOTE_REPLY(R.string.b33_quote_reply),
    RETRY(R.string.action_retry),
    EDIT(R.string.action_edit),
    CANCEL_QUEUED(R.string.b23t_cancel_queued, destructive = true),
    DISCARD_FAILED(R.string.action_delete, destructive = true),
    REPORT(R.string.b28_report_action),
}

object GoatBotMessageActionsCopy {
    const val COPIED = "Message copied"
    const val COPY_FAILED = "Could not copy. Try again."
    const val SHARE_FAILED = "Could not share. Try again."
    const val MAX_QUOTE_CHARS = 400
}

object GoatBotMessageActionsResolver {

    fun actionsForBotMessage(
        text: String,
        isStreaming: Boolean,
        canQuote: Boolean,
    ): List<GoatBotMessageActionKind> {
        if (text.isBlank()) return emptyList()
        return buildList {
            add(GoatBotMessageActionKind.COPY)
            add(GoatBotMessageActionKind.SELECT_TEXT)
            add(GoatBotMessageActionKind.SHARE)
            if (!isStreaming && canQuote) {
                add(GoatBotMessageActionKind.QUOTE_REPLY)
            }
            add(GoatBotMessageActionKind.REPORT)
        }
    }

    fun actionsForUserMessage(
        entry: GoatBotEntry.User,
        canRetry: Boolean,
        canQuote: Boolean,
        hasRetryHandler: Boolean,
        hasEditHandler: Boolean,
        hasDiscardHandler: Boolean,
    ): List<GoatBotMessageActionKind> {
        val hasText = entry.text.isNotBlank()
        val isFailed = entry.delivery == GoatBotDelivery.FAILED
        val isQueued = entry.delivery == GoatBotDelivery.QUEUED
        return buildList {
            if (isFailed && canRetry && hasRetryHandler) {
                add(GoatBotMessageActionKind.RETRY)
            }
            if ((isFailed || isQueued) && hasEditHandler) {
                add(GoatBotMessageActionKind.EDIT)
            }
            if (hasText) {
                add(GoatBotMessageActionKind.COPY)
                add(GoatBotMessageActionKind.SELECT_TEXT)
                add(GoatBotMessageActionKind.SHARE)
                if (canQuote) {
                    add(GoatBotMessageActionKind.QUOTE_REPLY)
                }
            }
            if (isQueued && hasDiscardHandler) {
                add(GoatBotMessageActionKind.CANCEL_QUEUED)
            } else if (isFailed && hasDiscardHandler) {
                add(GoatBotMessageActionKind.DISCARD_FAILED)
            }
        }
    }

    /** The beginning of a whole message, for its quote. Words that somebody selected are quoted as they are. */
    fun quoteExcerpt(text: String): String {
        val normalized = text.trim()
        val limit = GoatBotMessageActionsCopy.MAX_QUOTE_CHARS
        return if (normalized.length > limit) normalized.take(limit).trimEnd() + "…" else normalized
    }

    /** Formats [text] as a clean Markdown blockquote prefix for the composer. */
    fun formatQuotedReply(text: String): String {
        val normalized = text.trim()
        if (normalized.isEmpty()) return ""
        return normalized.lines().joinToString("\n") { line ->
            if (line.isBlank()) ">" else "> $line"
        } + "\n\n"
    }

    /** Prepends a formatted quote into the composer without clobbering existing typed text. */
    fun mergeQuotedReplyIntoDraft(existingDraft: String, quotedText: String): String {
        val quote = formatQuotedReply(quotedText)
        if (quote.isEmpty()) return existingDraft
        if (existingDraft.isBlank()) return quote
        if (existingDraft.startsWith(quote)) return existingDraft
        return quote + existingDraft
    }
}

internal fun copyBotMessageToClipboard(context: Context, text: String): Boolean = runCatching {
    val manager = context.getSystemService(ClipboardManager::class.java) ?: return false
    manager.setPrimaryClip(ClipData.newPlainText("Message", InlineMarkScanner.strip(text)))
    true
}.getOrDefault(false)

internal fun shareBotMessage(context: Context, text: String): Boolean = runCatching {
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_TEXT, InlineMarkScanner.strip(text))
    }
    val chooser = Intent.createChooser(send, null).apply {
        if (context !is Activity) addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    }
    context.startActivity(chooser)
    true
}.getOrDefault(false)

/**
 * The line under a message: when it was sent or how its delivery goes ([caption]), and the "..." menu with its [actions]. The menu stands
 * at the side of the message, so the caption never moves it.
 */
@Composable
internal fun GoatBotMessageFooter(
    actions: List<GoatBotMessageActionKind>,
    onSelect: (GoatBotMessageActionKind) -> Unit,
    isOwn: Boolean,
    caption: (@Composable () -> Unit)? = null,
) {
    if (actions.isEmpty() && caption == null) return
    var isOpen by remember { mutableStateOf(false) }
    val more: @Composable () -> Unit = {
        if (actions.isNotEmpty()) {
            MessageMoreButton(onClick = { isOpen = true }, modifier = Modifier.offset(x = if (isOwn) 8.dp else (-8).dp)) {
                if (isOpen) {
                    GoatMenu(
                        expanded = true,
                        onDismissRequest = { isOpen = false },
                        items = actions.map { action ->
                            GoatMenuAction(
                                id = action.name, title = stringResource(action.label), onClick = { onSelect(action) }, icon = actionIcon(action),
                                destructive = action.destructive,
                            )
                        },
                    )
                }
            }
        }
    }
    Row(verticalAlignment = Alignment.CenterVertically) {
        if (!isOwn) more()
        caption?.invoke()
        if (isOwn) more()
    }
}

/**
 * Full-message selection sheet matching RN `GoatBotSelectTextSheet` (`GoatBotMessageActions.tsx:148-210`)
 * so users can select and copy any substring away from chat scroll gestures.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun GoatBotSelectTextSheet(
    text: String,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.screen,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 24.dp)
                .testTag("goat-bot-select-text-sheet"),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 20.dp, end = 8.dp, bottom = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = stringResource(R.string.b33_select_text),
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                TextButton(
                    onClick = onDismiss,
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Text(
                        text = stringResource(R.string.action_done),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                    )
                }
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            SelectionContainer(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 16.dp)
                    .semantics { contentDescription = "Message text" },
            ) {
                Text(
                    text = InlineMarkScanner.strip(text),
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foreground,
                )
            }
        }
    }
}

private fun actionIcon(action: GoatBotMessageActionKind): ImageVector = when (action) {
    GoatBotMessageActionKind.COPY -> Icons.Outlined.ContentCopy
    GoatBotMessageActionKind.SELECT_TEXT -> Icons.Outlined.SelectAll
    GoatBotMessageActionKind.SHARE -> Icons.Outlined.Share
    GoatBotMessageActionKind.QUOTE_REPLY -> Icons.Outlined.FormatQuote
    GoatBotMessageActionKind.RETRY -> Icons.Outlined.Refresh
    GoatBotMessageActionKind.EDIT -> Icons.Outlined.Edit
    GoatBotMessageActionKind.CANCEL_QUEUED,
    GoatBotMessageActionKind.DISCARD_FAILED,
    -> Icons.Outlined.DeleteOutline
    GoatBotMessageActionKind.REPORT -> Icons.Outlined.Flag
}
