package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.features.quotes.GoatQuoteBlock
import si.goat.mobile.features.quotes.GoatQuoteStyle
import si.goat.mobile.features.quotes.quoteHighlight
import si.goat.mobile.features.threads.composer.ComposerReviewComments
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.onLongClick
import si.goat.mobile.R
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.core.media.TurnArtifactTarget
import si.goat.mobile.features.richcontent.TurnArtifactChips
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.ProvideRichContent
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import si.goat.mobile.features.richcontent.markdown.LocalInsideSelectionContainer
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.media.MessageAttachmentList
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.layout.layout
import kotlin.math.roundToInt
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.MenuBook
import androidx.compose.material.icons.outlined.CallSplit
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.SubdirectoryArrowRight
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.Beta18NoReplySuppression
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.core.rpc.TurnThreadCreatedTarget
import si.goat.mobile.features.secrets.ComposerSecretReferences
import si.goat.mobile.features.secrets.SentSecretChips
import si.goat.mobile.features.threads.ThreadFeedCheckpoint
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedInputIntent
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.theme.GoatTheme

/** Reply chrome geometry (iOS `ThreadRNFeedStyle`; RN `renderMessageEntry.tsx`). */
private val UserBubbleRadius = 18.dp
private const val UserBubbleMaxWidthFraction = 0.82f
private val FooterStyle = TextStyle(fontSize = 12.sp, fontWeight = FontWeight.Medium)

internal fun steerIntentBadge(intent: ThreadFeedInputIntent, unread: Boolean): String? = when {
    !intent.isSteer -> null
    unread -> STEER_UNREAD_BADGE
    else -> STEER_BADGE
}

private const val STEER_BADGE = "Steer"
private const val STEER_UNREAD_BADGE = "Steer · waiting to be read"

@Composable
private fun intentBadgeText(badge: String): String = when (badge) {
    STEER_UNREAD_BADGE -> stringResource(R.string.b23t_steer_unread)
    STEER_BADGE -> stringResource(R.string.b23t_steer)
    else -> badge
}

/** What the footer under a user message shows (RN `renderMessageEntry.tsx:527-585`). */
data class ThreadUserMessageFooter(
    /** "Steer" or "Steer · waiting to be read" (RN `userMessageIntentBadge.ts:8-35`). */
    val intentBadge: String?,
    /** True while the message is not yet acknowledged: the time reads "Pending". */
    val pending: Boolean,
    /** Says more than "Pending" about a message this phone still holds. */
    val pendingLabel: String? = null,
    /** RN `PendingMessageWaitReason.tsx:124-136`: the reason the message waits, right aligned under the footer. */
    val waitReason: String? = null,
    val onRetry: (() -> Unit)? = null,
    val onEditPending: (() -> Unit)? = null,
    val onPromoteToSteer: (() -> Unit)? = null,
    val onMoveQueuedUp: (() -> Unit)? = null,
    val onMoveQueuedDown: (() -> Unit)? = null,
    val onCancelQueued: (() -> Unit)? = null,
    val onCopyPromptLink: ((String) -> Unit)? = null,
)

/**
 * User message: the bubble, then a right-aligned row with the intent badge, the time (or "Pending"), the pending edit
 * button and copy; a waiting message adds its reason and Retry below (RN `renderMessageEntry.tsx:527-585`).
 */
@Composable
internal fun ThreadUserMessageRow(
    item: ThreadFeedItem,
    footer: ThreadUserMessageFooter,
    onCopy: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    onOpenActions: (() -> Unit)? = null,
    onOpenQuote: ((QuotedMessage) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val haptic = LocalHapticFeedback.current
    val splitInstructions = remember(item.body) { StandingInstructionsParser.split(item.body) }
    val secrets = remember(splitInstructions) { ComposerSecretReferences.strip(ComposerContextDisplay.forDisplay(splitInstructions.text)) }
    val displayBody = secrets.text
    val review = remember(displayBody) { ComposerReviewComments.split(displayBody) }
    val copyText = remember(displayBody, item.body) { ComposerContextDisplay.forReading(displayBody.ifBlank { ComposerSecretReferences.readable(item.body) }) }
    val promptLink = remember(copyText) { ThreadPromptLink.linkForMessage(copyText) }
    var showPromptLinkMenu by remember(item.id) { mutableStateOf(false) }
    val actionsLabel = stringResource(R.string.b23t_message_actions)

    Column(Modifier.fillMaxWidth().quoteHighlight(item.id), horizontalAlignment = Alignment.End) {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
            Column(
                modifier = Modifier
                    .maxWidthFraction(UserBubbleMaxWidthFraction)
                    .background(colors.groupedCard, RoundedCornerShape(UserBubbleRadius))
                    .then(
                        if (onOpenActions != null) {
                            Modifier
                                .pointerInput(onOpenActions) {
                                    detectTapGestures(
                                        onLongPress = {
                                            haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                                            onOpenActions()
                                        },
                                    )
                                }
                                .semantics {
                                    onLongClick(label = actionsLabel) {
                                        onOpenActions()
                                        true
                                    }
                                }
                        } else {
                            Modifier
                        },
                    )
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                splitInstructions.block?.let { block ->
                    StandingInstructionsRow(block = block)
                }
                remember(item.quote, item.body) { item.quote?.takeUnless { QuotedReplies.isCommand(item.body) } }?.let { quote ->
                    GoatQuoteBlock(
                        quote.authorLabel, quote.excerpt, GoatQuoteStyle.SENT,
                        onClick = onOpenQuote?.let { open -> { open(quote) } }, onLongClick = onOpenActions,
                    )
                }
                if (review.body.isNotBlank()) {
                    CollapsibleUserMessageBody(
                        itemId = item.id,
                        bubbleColor = colors.groupedCard,
                    ) {
                        UserMessageMarkdown(
                            text = review.body,
                            messageId = item.id,
                            onCopyCode = onCopy,
                            onOpenThreadLink = onOpenThreadLink,
                        )
                    }
                }
                ThreadReviewCommentCards(review.comments)
                SentSecretChips(secrets.names)
                if (item.attachments.isNotEmpty()) ThreadAttachmentStrip(item.attachments)
            }
        }
        Row(
            modifier = Modifier.padding(top = 4.dp, end = 2.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            footer.intentBadge?.let { badge ->
                Icon(
                    Icons.Rounded.SubdirectoryArrowRight, null, tint = colors.foregroundTertiary,
                    modifier = Modifier.size(12.dp),
                )
                Text(intentBadgeText(badge), style = GoatTheme.textAppearance.text(FooterStyle), color = colors.foregroundMuted)
                Text("·", style = GoatTheme.textAppearance.text(FooterStyle), color = colors.foregroundMuted)
            }
            Text(
                if (footer.pending) footer.pendingLabel ?: stringResource(R.string.b23t_pending) else item.timestampLabel,
                style = GoatTheme.textAppearance.text(FooterStyle), color = colors.foregroundMuted,
            )
            footer.onPromoteToSteer?.let { steer -> ReplyActionButton(Icons.Rounded.Bolt, stringResource(R.string.b23t_steer_now), steer) }
            footer.onMoveQueuedUp?.let { moveUp -> ReplyActionButton(Icons.Rounded.KeyboardArrowUp, stringResource(R.string.b23t_queue_up), moveUp) }
            footer.onMoveQueuedDown?.let { moveDown -> ReplyActionButton(Icons.Rounded.KeyboardArrowDown, stringResource(R.string.b23t_queue_down), moveDown) }
            footer.onEditPending?.let { edit -> ReplyActionButton(Icons.Outlined.Edit, stringResource(R.string.b23t_edit_message), edit) }
            footer.onCancelQueued?.let { cancel -> ReplyActionButton(Icons.Rounded.Close, stringResource(R.string.b23t_cancel_queued), cancel) }
            if (!footer.pending) ThreadUserMessageBranchFooterActions(item)
            if (copyText.isNotBlank()) {
                Box {
                    ReplyActionButton(
                        icon = Icons.Outlined.ContentCopy,
                        label = stringResource(R.string.b23t_copy_message),
                        onClick = { onCopy(copyText) },
                        onLongClick = if (promptLink != null && footer.onCopyPromptLink != null) {
                            { showPromptLinkMenu = true }
                        } else {
                            null
                        },
                    )
                    if (promptLink != null && footer.onCopyPromptLink != null) {
                        DropdownMenu(
                            expanded = showPromptLinkMenu,
                            onDismissRequest = { showPromptLinkMenu = false },
                        ) {
                            DropdownMenuItem(
                                text = { Text(stringResource(R.string.b23t_copy_prompt_link)) },
                                leadingIcon = {
                                    Icon(Icons.Rounded.Link, contentDescription = null, modifier = Modifier.size(16.dp))
                                },
                                onClick = {
                                    showPromptLinkMenu = false
                                    footer.onCopyPromptLink.invoke(promptLink)
                                },
                            )
                        }
                    }
                }
            }
            if (onOpenActions != null) {
                ReplyActionButton(Icons.Rounded.MoreHoriz, actionsLabel, onOpenActions)
            }
        }
        if (!footer.pending) ThreadMessageBranchSwitcherPill(item.id)
        footer.waitReason?.let { reason ->
            Text(
                reason, style = GoatTheme.textAppearance.text(TextStyle(fontSize = 12.sp)), color = colors.foregroundMuted,
                modifier = Modifier.padding(end = 2.dp),
            )
        }
        footer.onRetry?.let { retry -> TextButton(onClick = retry) { Text(stringResource(R.string.action_retry), color = colors.foreground) } }
    }
}

/** The reply actions RN shows under a settled turn's last reply (RN `renderMessageEntry.tsx:650-683`). */
data class ThreadAssistantFooter(
    val onCopy: () -> Unit,
    /** Null when no fork destination is registered (lane rule: unregistered destinations stay hidden). */
    val onFork: (() -> Unit)?,
    /** Non-null only when RN `canReadResponse` holds (`thread-feed/assistantReader.ts:6-18`). */
    val onRead: (() -> Unit)?,
)

/**
 * Assistant reply: prose (selectable), attachments, and the footer only under the turn's last settled reply
 * (RN `renderMessageEntry.tsx:85-93,600-683`). Streaming text is read in a leaf so the row does not recompose
 * per token.
 */
@Composable
internal fun ThreadAssistantMessageRow(
    item: ThreadFeedItem,
    streamingState: State<String>?,
    footer: ThreadAssistantFooter?,
    artifacts: List<TurnArtifactTarget>,
    checkpoint: ThreadFeedCheckpoint? = null,
    onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Unit)? = null,
    threadTargets: List<TurnThreadCreatedTarget> = emptyList(),
    currentEnvironmentId: String? = null,
    workspaceFlow: StateFlow<WorkspaceSnapshot>? = null,
    onOpenThread: ((String) -> Unit)? = null,
    onOpenActions: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val haptic = LocalHapticFeedback.current
    val actionsLabel = stringResource(R.string.b23t_message_actions)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .quoteHighlight(item.id)
            .then(
                if (onOpenActions != null) {
                    Modifier
                        .pointerInput(onOpenActions) {
                            detectTapGestures(
                                onLongPress = {
                                    haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                                    onOpenActions()
                                },
                            )
                        }
                        .semantics {
                            onLongClick(label = actionsLabel) {
                                onOpenActions()
                                true
                            }
                        }
                } else {
                    Modifier
                },
            )
            .padding(horizontal = 4.dp)
            .padding(bottom = if (footer != null) 20.dp else 4.dp),
    ) {
        ThreadReplyBody(item, streamingState)
        if (item.attachments.isNotEmpty()) ThreadAttachmentStrip(item.attachments)
        if (footer != null && checkpoint != null) {
            TurnDiffStat(
                checkpoint = checkpoint,
                onOpenTurnDiff = onOpenTurnDiff,
                compact = false,
            )
        }
        if (footer != null) {
            Row(
                modifier = Modifier.padding(top = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                ReplyActionButton(Icons.Outlined.ContentCopy, stringResource(R.string.b23t_copy_response), footer.onCopy)
                footer.onFork?.let { ReplyActionButton(Icons.Outlined.CallSplit, stringResource(R.string.b23t_fork), it) }
                footer.onRead?.let { ReplyActionButton(Icons.AutoMirrored.Outlined.MenuBook, stringResource(R.string.b23t_read), it) }
                if (onOpenActions != null) {
                    ReplyActionButton(Icons.Rounded.MoreHoriz, actionsLabel, onOpenActions)
                }
                Text(item.timestampLabel, style = GoatTheme.textAppearance.text(FooterStyle), color = colors.foregroundMuted)
            }
            if (threadTargets.isNotEmpty()) {
                TurnThreadCards(
                    targets = threadTargets,
                    currentEnvironmentId = currentEnvironmentId,
                    workspaceFlow = workspaceFlow,
                    onOpenThread = onOpenThread,
                )
            }
            TurnArtifactChips(artifacts)
        }
    }
}

/** Keep delta reads here. A10 spends one budget across the entire document, including nested details. */
@Composable
private fun ThreadReplyBody(item: ThreadFeedItem, delta: State<String>?) {
    val lastWords = remember(item.id) { arrayOf("") }
    val words = delta?.value.orEmpty()
    if (words.isNotEmpty()) lastWords[0] = words
    // The finished text reaches the row a moment after the live words went. The row must not be empty in between.
    val raw = item.body + words.ifEmpty { if (item.isStreaming && item.body.isEmpty()) lastWords[0] else "" }
    val suppressed = remember(raw, item.isStreaming) {
        if (item.isStreaming) {
            Beta18NoReplySuppression.isSuppressedStreamingAssistant(raw)
        } else {
            Beta18NoReplySuppression.isSuppressedSettledAssistant(raw)
        }
    }
    if (suppressed) return
    val markdown = remember(raw, item.isStreaming) { ThreadRemoteReportsParser.visibleAssistantReply(raw, item.isStreaming) }
    if (markdown.isNotBlank()) {
        val parent = checkNotNull(LocalRichContentScope.current)
        val scope = remember(parent, item.isStreaming) { parent.forReply(item.isStreaming) }
        ProvideRichContent(scope) {
            RichMarkdownDocument(markdown = markdown, streaming = item.isStreaming, visualScopeId = item.id)
        }
    }
}

@Composable
private fun ReplyActionButton(
    icon: ImageVector,
    label: String,
    onClick: () -> Unit,
    onLongClick: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .size(32.dp)
            .workLogPressable(onTap = onClick, onLongPress = onLongClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(15.dp))
    }
}

/**
 * Full-screen reader of a long reply: a close button and the reply as selectable markdown (RN
 * `AssistantReader.tsx:25-67`, opened by the Read button `:71-93`).
 */
@Composable
internal fun ThreadAssistantReader(text: String, onClose: () -> Unit) {
    val colors = GoatTheme.colors
    Dialog(
        onDismissRequest = onClose,
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(colors.screen)
                .statusBarsPadding()
                .navigationBarsPadding(),
        ) {
            Row(Modifier.fillMaxWidth().padding(end = 8.dp), horizontalArrangement = Arrangement.End) {
                GoatHeaderCircleButton(icon = Icons.Rounded.Close, contentDescription = stringResource(R.string.action_close), onClick = onClose)
            }
            SelectionContainer(Modifier.weight(1f)) {
                CompositionLocalProvider(LocalInsideSelectionContainer provides true) {
                    Column(
                        Modifier
                            .fillMaxSize()
                            .verticalScroll(rememberScrollState())
                            .padding(horizontal = 20.dp)
                            .padding(bottom = 24.dp),
                    ) {
                        RichMarkdownDocument(markdown = text)
                    }
                }
            }
        }
    }
}

/** Bounds max width to a fraction of parent constraints without SubcomposeLayout (`BoxWithConstraints`). */
private fun Modifier.maxWidthFraction(fraction: Float): Modifier = layout { measurable, constraints ->
    val maxW = if (constraints.hasBoundedWidth) {
        (constraints.maxWidth * fraction).roundToInt().coerceAtLeast(0)
    } else {
        constraints.maxWidth
    }
    val placeable = measurable.measure(
        constraints.copy(
            minWidth = constraints.minWidth.coerceAtMost(maxW),
            maxWidth = maxW,
        ),
    )
    layout(placeable.width, placeable.height) {
        placeable.placeRelative(0, 0)
    }
}

/** RN thread-feed/MessageAttachments.tsx:125-161. The shared viewer handles preview, collage and sharing. */
@Composable
internal fun ThreadAttachmentStrip(attachments: List<si.goat.mobile.features.threads.ComposerAttachment>) {
    val refs = remember(attachments) {
        attachments.map {
            MessageAttachmentRef(it.id, it.name, it.mimeType.orEmpty(), it.sizeBytes ?: 0L, localUri = it.uriString?.takeIf(String::isNotBlank))
        }
    }
    MessageAttachmentList(refs)
}
