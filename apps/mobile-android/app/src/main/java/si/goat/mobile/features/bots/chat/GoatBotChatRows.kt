package si.goat.mobile.features.bots.chat

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.CustomAccessibilityAction
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.customActions
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.richcontent.markdown.LocalInsideSelectionContainer
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.util.Locale

@Composable
internal fun GoatBotDayStampRow(label: String) {
    val colors = GoatTheme.colors
    Text(
        text = label,
        style = MaterialTheme.typography.bodySmall,
        color = colors.foregroundMuted,
        textAlign = TextAlign.Center,
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 16.dp),
    )
}

internal fun formatBotMessageClock(
    atMillis: Long,
    zone: ZoneId = ZoneId.systemDefault(),
    locale: Locale = Locale.getDefault(),
): String {
    if (atMillis <= 0L) return ""
    return DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT)
        .withLocale(locale)
        .format(Instant.ofEpochMilli(atMillis).atZone(zone))
}

@Composable
internal fun GoatBotTimeCaption(
    createdAtMillis: Long,
    modifier: Modifier = Modifier,
) {
    val formatted = remember(createdAtMillis) { formatBotMessageClock(createdAtMillis) }
    if (formatted.isBlank()) return
    val colors = GoatTheme.colors
    Text(
        text = formatted,
        style = MaterialTheme.typography.bodySmall,
        color = colors.foregroundMuted,
        modifier = modifier.semantics { contentDescription = "Sent at $formatted" },
    )
}

/**
 * Softens touching inner-left corners (6dp) for consecutive grouped bot reply cards
 * matching RN `goatBotGroupedCornerStyle` (`GoatBotMessageParts.tsx:35-41`).
 */
internal fun goatBotReplyCardShape(position: GoatBotGroupPosition): RoundedCornerShape = when (position) {
    GoatBotGroupPosition.SINGLE -> RoundedCornerShape(18.dp)
    GoatBotGroupPosition.FIRST -> RoundedCornerShape(topStart = 18.dp, topEnd = 18.dp, bottomEnd = 18.dp, bottomStart = 6.dp)
    GoatBotGroupPosition.MIDDLE -> RoundedCornerShape(topStart = 6.dp, topEnd = 18.dp, bottomEnd = 18.dp, bottomStart = 6.dp)
    GoatBotGroupPosition.LAST -> RoundedCornerShape(topStart = 6.dp, topEnd = 18.dp, bottomEnd = 18.dp, bottomStart = 18.dp)
}

@Composable
internal fun GoatBotProseRow(
    text: String,
    botName: String,
    tone: GoatBotBotTone,
    proactive: Boolean,
    position: GoatBotGroupPosition,
    createdAtMillis: Long = 0L,
    isStreaming: Boolean = false,
    botId: String? = null,
    isMember: Boolean = false,
    avatar: String = "",
    avatarColor: String? = null,
    avatarImageUrl: String? = null,
    avatarCrop: String? = null,
    loadAvatarImage: (suspend (String) -> ByteArray?)? = null,
    visualScopeId: String? = null,
    entryId: String? = null,
    canQuote: Boolean = false,
    onQuote: ((String) -> Unit)? = null,
    onCopyFeedback: ((String) -> Unit)? = null,
    onActionError: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val haptic = LocalHapticFeedback.current
    var actionSheetOpen by remember(entryId, text) { mutableStateOf(false) }
    var selectTextOpen by remember(entryId, text) { mutableStateOf(false) }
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
                if (copyBotMessageToClipboard(context, text)) {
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
            GoatBotMessageActionKind.QUOTE_REPLY -> onQuote?.invoke(text)
            else -> Unit
        }
    }
    if (actionSheetOpen) {
        GoatBotMessageActionSheet(
            actions = messageActions,
            onSelect = performAction,
            onDismiss = { actionSheetOpen = false },
        )
    }
    if (selectTextOpen) {
        GoatBotSelectTextSheet(
            text = text,
            onDismiss = { selectTextOpen = false },
        )
    }
    val showsTime = !isStreaming &&
        createdAtMillis > 0L &&
        (position == GoatBotGroupPosition.LAST || position == GoatBotGroupPosition.SINGLE)
    val isFailure = tone == GoatBotBotTone.FAILURE
    val cardTag = entryId?.let { "goat-bot-reply-card-$it" }
    Column(
        modifier = Modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.Start,
    ) {
        if (proactive && (position == GoatBotGroupPosition.FIRST || position == GoatBotGroupPosition.SINGLE)) {
            Row(
                modifier = Modifier.padding(bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                GoatBotFaceMark(
                    size = 20.dp,
                    botName = botName,
                    isMember = isMember,
                    botId = botId,
                    avatar = avatar,
                    avatarColor = avatarColor,
                    avatarImageUrl = avatarImageUrl,
                    avatarCrop = avatarCrop,
                    loadAvatarImage = loadAvatarImage,
                )
                Text(
                    text = "$botName · Update",
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
        Surface(
            modifier = Modifier
                .fillMaxWidth()
                .then(if (cardTag != null) Modifier.testTag(cardTag) else Modifier)
                .then(
                    if (messageActions.isNotEmpty()) {
                        Modifier
                            .pointerInput(entryId, text, messageActions) {
                                detectTapGestures(
                                    onLongPress = {
                                        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                                        actionSheetOpen = true
                                    },
                                )
                            }
                            .semantics(mergeDescendants = false) {
                                customActions = messageActions.map { act ->
                                    CustomAccessibilityAction(act.label) {
                                        performAction(act)
                                        true
                                    }
                                }
                            }
                    } else {
                        Modifier
                    },
                ),
            shape = goatBotReplyCardShape(position),
            color = if (isFailure) colors.dangerSurface else colors.card,
            border = BorderStroke(
                GoatTokens.BorderWidth,
                if (isFailure) colors.dangerBorder else colors.border,
            ),
            tonalElevation = 0.dp,
            shadowElevation = 0.dp,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 14.dp, vertical = 10.dp),
            ) {
                if (isFailure) {
                    Text(
                        text = text,
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.danger,
                        textAlign = TextAlign.Start,
                        modifier = Modifier
                            .fillMaxWidth()
                            .semantics { contentDescription = "$botName: $text" },
                    )
                } else {
                    // Suppress inner SelectionContainer so bubble long-press opens the message action
                    // sheet (with partial selection in GoatBotSelectTextSheet) while nested links keep taps.
                    CompositionLocalProvider(LocalInsideSelectionContainer provides true) {
                        RichMarkdownDocument(
                            markdown = text,
                            visualScopeId = visualScopeId,
                            modifier = Modifier
                                .fillMaxWidth()
                                .semantics { contentDescription = "$botName: $text" },
                        )
                    }
                }
            }
        }
        if (showsTime) {
            GoatBotTimeCaption(
                createdAtMillis = createdAtMillis,
                modifier = Modifier.padding(top = 4.dp, start = 2.dp),
            )
        }
    }
}

@Composable
internal fun localizedBotDeliveryReceipt(
    delivery: GoatBotDelivery,
    readTimeLabel: String?,
): String? = when (delivery) {
    GoatBotDelivery.QUEUED -> stringResource(R.string.bot_chat_receipt_queued)
    GoatBotDelivery.SENDING -> stringResource(R.string.bot_chat_receipt_sending)
    GoatBotDelivery.SENT -> stringResource(R.string.bot_chat_receipt_sent)
    GoatBotDelivery.DELIVERED -> stringResource(R.string.bot_chat_receipt_delivered)
    GoatBotDelivery.READ -> if (readTimeLabel.isNullOrBlank()) {
        stringResource(R.string.bot_chat_receipt_read)
    } else {
        stringResource(R.string.bot_chat_receipt_read_time, readTimeLabel)
    }
    GoatBotDelivery.FAILED -> null
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun GoatBotUserBubble(
    entry: GoatBotEntry.User,
    botName: String,
    showReceipt: Boolean,
    canRetry: Boolean = true,
    onRetry: (() -> Unit)? = null,
    onEdit: (() -> Unit)? = null,
    onDiscard: (() -> Unit)? = null,
    canQuote: Boolean = false,
    onQuote: ((String) -> Unit)? = null,
    onCopyFeedback: ((String) -> Unit)? = null,
    onActionError: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val haptic = LocalHapticFeedback.current
    var actionSheetOpen by remember(entry.id, entry.text, entry.delivery) { mutableStateOf(false) }
    var selectTextOpen by remember(entry.id, entry.text) { mutableStateOf(false) }
    val messageActions = remember(entry, canRetry, canQuote, onRetry, onEdit, onDiscard, onQuote) {
        GoatBotMessageActionsResolver.actionsForUserMessage(
            entry = entry,
            canRetry = canRetry,
            canQuote = canQuote && onQuote != null,
            hasRetryHandler = onRetry != null,
            hasEditHandler = onEdit != null,
            hasDiscardHandler = onDiscard != null,
        )
    }
    val performAction: (GoatBotMessageActionKind) -> Unit = { action ->
        when (action) {
            GoatBotMessageActionKind.COPY -> {
                if (copyBotMessageToClipboard(context, entry.text)) {
                    haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                    onCopyFeedback?.invoke(GoatBotMessageActionsCopy.COPIED)
                } else {
                    onActionError?.invoke(GoatBotMessageActionsCopy.COPY_FAILED)
                }
            }
            GoatBotMessageActionKind.SELECT_TEXT -> selectTextOpen = true
            GoatBotMessageActionKind.SHARE -> {
                if (!shareBotMessage(context, entry.text)) {
                    onActionError?.invoke(GoatBotMessageActionsCopy.SHARE_FAILED)
                }
            }
            GoatBotMessageActionKind.QUOTE_REPLY -> onQuote?.invoke(entry.text)
            GoatBotMessageActionKind.RETRY -> onRetry?.invoke()
            GoatBotMessageActionKind.EDIT -> onEdit?.invoke()
            GoatBotMessageActionKind.CANCEL_QUEUED,
            GoatBotMessageActionKind.DISCARD_FAILED,
            -> onDiscard?.invoke()
        }
    }
    if (actionSheetOpen) {
        GoatBotMessageActionSheet(
            actions = messageActions,
            onSelect = performAction,
            onDismiss = { actionSheetOpen = false },
        )
    }
    if (selectTextOpen) {
        GoatBotSelectTextSheet(
            text = entry.text,
            onDismiss = { selectTextOpen = false },
        )
    }
    BoxWithConstraints(modifier = Modifier.fillMaxWidth()) {
        val bubbleMaxWidth = maxWidth * 0.8f
        Column(
            modifier = Modifier.fillMaxWidth(),
            horizontalAlignment = Alignment.End,
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            if (entry.attachments.isNotEmpty()) {
                FlowRow(
                    modifier = Modifier.widthIn(max = bubbleMaxWidth),
                    horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    entry.attachments.forEach { att ->
                        Surface(
                            shape = RoundedCornerShape(12.dp),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            tonalElevation = 0.dp,
                            shadowElevation = 0.dp,
                        ) {
                            Row(
                                modifier = Modifier
                                    .padding(horizontal = 10.dp, vertical = 6.dp)
                                    .semantics { contentDescription = "Attachment ${att.name}" },
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Icon(
                                    imageVector = if (att.isImage) Icons.Outlined.Image else Icons.Outlined.Description,
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(16.dp),
                                )
                                Text(
                                    text = att.name,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foreground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.widthIn(max = 180.dp),
                                )
                                if (att.sizeLabel.isNotBlank()) {
                                    Text(
                                        text = att.sizeLabel,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = colors.foregroundMuted,
                                        maxLines = 1,
                                    )
                                }
                            }
                        }
                    }
                }
            }
            if (entry.text.isNotBlank()) {
                Text(
                    text = entry.text,
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foreground,
                    modifier = Modifier
                        .widthIn(max = bubbleMaxWidth)
                        .clip(RoundedCornerShape(18.dp))
                        .background(colors.groupedCard, RoundedCornerShape(18.dp))
                        .then(
                            if (messageActions.isNotEmpty()) {
                                Modifier.pointerInput(entry.id, entry.text, messageActions) {
                                    detectTapGestures(
                                        onLongPress = {
                                            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                                            actionSheetOpen = true
                                        },
                                    )
                                }
                            } else {
                                Modifier
                            },
                        )
                        .padding(horizontal = 14.dp, vertical = 9.dp)
                        .semantics {
                            contentDescription = "You: " + entry.text
                            if (messageActions.isNotEmpty()) {
                                customActions = messageActions.map { act ->
                                    CustomAccessibilityAction(act.label) {
                                        performAction(act)
                                        true
                                    }
                                }
                            }
                        },
                )
            }
            if (showReceipt && entry.delivery != GoatBotDelivery.FAILED) {
                val receipt = localizedBotDeliveryReceipt(entry.delivery, entry.readTimeLabel)
                if (!receipt.isNullOrBlank()) {
                    Text(
                        text = receipt,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        textAlign = TextAlign.End,
                        modifier = Modifier.fillMaxWidth(),
                    )
                }
            }
            if (entry.delivery == GoatBotDelivery.FAILED || entry.delivery == GoatBotDelivery.QUEUED) {
                val isFailed = entry.delivery == GoatBotDelivery.FAILED
                Column(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalAlignment = Alignment.End,
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Text(
                            text = if (isFailed) GoatBotFailureReason.MISSING else GoatBotFailureReason.WAITING,
                            style = MaterialTheme.typography.bodySmall,
                            color = if (isFailed) colors.danger else colors.foregroundMuted,
                        )
                        if (isFailed && onRetry != null) {
                            TextButton(
                                onClick = onRetry,
                                enabled = canRetry,
                                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                colors = ButtonDefaults.textButtonColors(
                                    contentColor = colors.foreground,
                                    disabledContentColor = colors.foregroundMuted,
                                ),
                            ) {
                                Text(stringResource(R.string.library_rn_1c79d42e902ff431), style = MaterialTheme.typography.labelLarge)
                            }
                        }
                        if (onEdit != null) {
                            TextButton(
                                onClick = onEdit,
                                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                colors = ButtonDefaults.textButtonColors(contentColor = colors.foreground),
                            ) {
                                Text(stringResource(R.string.action_edit), style = MaterialTheme.typography.labelLarge)
                            }
                        }
                        if (onDiscard != null) {
                            TextButton(
                                onClick = onDiscard,
                                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                                colors = ButtonDefaults.textButtonColors(contentColor = colors.foregroundMuted),
                            ) {
                                Text(stringResource(R.string.library_rn_bf5602410d695db3), style = MaterialTheme.typography.labelLarge)
                            }
                        }
                    }
                    if (isFailed && entry.failureReason != null) {
                        Text(
                            text = entry.failureReason.caption,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.danger,
                            textAlign = TextAlign.End,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            }
        }
    }
}

/** Full-width work-log & diff row with zero 50% width truncation and semantic diff coloring. */
@Composable
internal fun GoatBotWorkLogRow(
    entry: GoatBotEntry.WorkLog,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Surface(
        modifier = modifier
            .fillMaxWidth()
            .padding(top = 6.dp),
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        tonalElevation = 0.dp,
        shadowElevation = 0.dp,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                if (entry.isRunning) {
                    Box(
                        modifier = Modifier
                            .size(8.dp)
                            .clip(CircleShape)
                            .background(colors.attention),
                    )
                } else {
                    Icon(
                        imageVector = if (entry.isFailed) Icons.Outlined.ErrorOutline else Icons.Outlined.Code,
                        contentDescription = null,
                        tint = if (entry.isFailed) colors.danger else colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
                Text(
                    text = entry.title,
                    style = MaterialTheme.typography.bodyMedium,
                    color = if (entry.isFailed) colors.danger else colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (entry.additions != null || entry.deletions != null) {
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        entry.additions?.let { add ->
                            Text(
                                text = "+$add",
                                style = GoatTokens.TabularNumericStyle,
                                color = colors.diffAddForeground,
                            )
                        }
                        entry.deletions?.let { del ->
                            Text(
                                text = "\u2212$del",
                                style = GoatTokens.TabularNumericStyle,
                                color = colors.diffRemoveForeground,
                            )
                        }
                    }
                } else if (entry.statusLabel.isNotBlank()) {
                    Text(
                        text = entry.statusLabel,
                        style = MaterialTheme.typography.labelSmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                    )
                }
            }
            if (entry.detail.isNotBlank()) {
                Text(
                    text = entry.detail,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            if (entry.diffLines.isNotEmpty()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(8.dp))
                        .background(colors.card)
                        .padding(vertical = 4.dp),
                ) {
                    entry.diffLines.forEach { line ->
                        val isAdd = line.startsWith("+") && !line.startsWith("+++")
                        val isDel = line.startsWith("-") && !line.startsWith("---")
                        val lineBg = when {
                            isAdd -> colors.diffAddSurface
                            isDel -> colors.diffRemoveSurface
                            else -> colors.card
                        }
                        val lineFg = when {
                            isAdd -> colors.diffAddForeground
                            isDel -> colors.diffRemoveForeground
                            else -> colors.foregroundMuted
                        }
                        Text(
                            text = line,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = lineFg,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(lineBg)
                                .padding(horizontal = 8.dp, vertical = 1.dp),
                        )
                    }
                }
            }
        }
    }
}

@Composable
internal fun GoatBotEventRow(text: String) {
    if (text.isBlank()) return
    val colors = GoatTheme.colors
    Text(
        text = text,
        style = MaterialTheme.typography.bodySmall,
        color = colors.foregroundMuted,
        textAlign = TextAlign.Center,
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 8.dp),
    )
}

@Composable
fun GoatBotArtifactRow(
    title: String,
    version: Int?,
    /** Opens the artifact; null leaves the row inert (its viewer is not registered). */
    onClick: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .then(if (onClick != null) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier)
            .semantics { contentDescription = if (onClick != null) "Open artifact " + title else title }
            .padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(
            imageVector = Icons.Outlined.Description,
            contentDescription = null,
            tint = colors.foreground,
        )
        Column(modifier = Modifier.weight(1f)) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foreground,
            )
            if (version != null) {
                Text(
                    text = "Version " + version,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                )
            }
        }
    }
}
