package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.AccountTree
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import kotlinx.coroutines.delay
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.LinkInteractionListener
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.ComposerAttachHostCalls
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.InlineApprovalPayload
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.features.composerattach.QuestionAttachmentKey
import si.goat.mobile.features.composerattach.otherQuestionsAttachmentCount
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens
import kotlin.math.min

private val USER_BUBBLE_RADIUS = 20.dp
private val FEED_CARD_RADIUS = 12.dp
private val CODE_WELL_RADIUS = 10.dp
private val THREAD_REF_CHIP_RADIUS = 6.dp
private const val USER_BUBBLE_MAX_WIDTH_FRACTION = 0.85f
private const val MAX_INLINE_NESTING_DEPTH = 4
private const val THREAD_REF_CHIP_KEY_PREFIX = "goat_thread_ref_"
private const val THREAD_REF_MAX_LABEL_CHARS = 28

/**
 * Optional composition-local handler for navigating to `goat-thread://v1/<id>` references.
 * When absent (and no explicit `onOpenThreadLink` callback is provided), tapping a thread
 * reference chip copies the reference safely instead of delegating an unregistered custom URI
 * scheme to Android's `LocalUriHandler` (which would throw `ActivityNotFoundException`).
 */
internal val LocalThreadLinkNavigator = staticCompositionLocalOf<((String) -> Unit)?> { null }

// Hoisted compiled inline Markdown regexes (P0-3: never recompiled during recomposition).
// Negative lookahead prevents adjacent bare URLs (e.g. `https://a.com(https://b.com)`) from merging.
private val BARE_URL_OR_THREAD_REGEX =
    Regex("""(?:https?://|goat-thread://v1/|t3-thread://v1/)(?:(?!https?://|goat-thread://v1/|t3-thread://v1/)[^\s<>'"`])+""")
private val THREAD_LINK_HREF_REGEX = Regex("""^(?:goat-thread|t3-thread)://v1/([A-Za-z0-9._:@-]+)$""")
private val SAFE_EXTERNAL_URL_REGEX = Regex("""^(?:https?://[^\s<>'"`]+|mailto:[^\s<>'"`]+)$""", RegexOption.IGNORE_CASE)
private val ALWAYS_STRIP_TRAILING_URL_PUNCT = setOf('.', ',', ';', ':', '!', '?')

internal sealed interface InlineMarkdownToken {
    data class Text(val text: String) : InlineMarkdownToken
    data class Code(val code: String) : InlineMarkdownToken
    data class Bold(
        val text: String,
        val children: List<InlineMarkdownToken> = listOf(Text(text)),
    ) : InlineMarkdownToken

    data class Italic(
        val text: String,
        val children: List<InlineMarkdownToken> = listOf(Text(text)),
    ) : InlineMarkdownToken

    data class Strikethrough(
        val text: String,
        val children: List<InlineMarkdownToken> = listOf(Text(text)),
    ) : InlineMarkdownToken

    data class Link(
        val label: String,
        val url: String,
        val children: List<InlineMarkdownToken> = listOf(Text(label)),
    ) : InlineMarkdownToken

    data class ThreadRef(val label: String, val href: String, val threadId: String) : InlineMarkdownToken
}

internal data class ThreadRefChipSpec(
    val id: String,
    val label: String,
    val href: String,
    val threadId: String,
)

internal data class InlineMarkdownPresentation(
    val annotated: AnnotatedString,
    val threadChips: List<ThreadRefChipSpec>,
)

internal data class ThreadFeedRowPlan(
    val isUserBubble: Boolean,
    val showBody: Boolean,
    val showAttachments: Boolean,
    val showToolCall: Boolean,
    val showDiff: Boolean,
    val showApproval: Boolean,
    val showAsk: Boolean,
) {
    val hasStructuredPayloads: Boolean
        get() = showToolCall || showDiff || showApproval || showAsk
}

internal fun resolveThreadFeedRowPlan(
    item: ThreadFeedItem,
    hasStreamingDelta: Boolean,
): ThreadFeedRowPlan = ThreadFeedRowPlan(
    isUserBubble = item.kind == ThreadMessageKind.USER,
    showBody = item.body.isNotBlank() || hasStreamingDelta,
    showAttachments = item.attachments.isNotEmpty(),
    showToolCall = item.toolCall != null,
    showDiff = item.diff != null,
    showApproval = item.approval != null,
    showAsk = item.ask != null,
)

@Composable
internal fun ThreadFeedRow(
    item: ThreadFeedItem,
    streamingState: State<String>?,
    isToolExpanded: Boolean,
    draftAskAnswer: String,
    onToggleToolExpanded: () -> Unit,
    onRespondApproval: (String, Boolean) -> Unit,
    onAskDraftChange: (String, String) -> Unit,
    onSubmitAskAnswer: (askId: String, explicitAnswer: String?, questionId: String) -> Unit,
    onCopyCode: (String) -> Unit,
    inFlightActionIds: Set<String>? = null,
    actionErrors: Map<String, String>? = null,
    onRetryApproval: ((String) -> Unit)? = null,
    onRetryAsk: ((String) -> Unit)? = null,
    onOpenThreadLink: ((String) -> Unit)? = null,
    biometricPolicy: (InlineApprovalPayload) -> Boolean = ::approvalRequiresBiometric,
    environmentId: String = "",
    hostCalls: ComposerAttachHostCalls? = null,
    draftQuestionAttachments: Map<QuestionAttachmentKey, List<ComposerAttachment>> = emptyMap(),
    onQuestionAttachmentsAdded: (String, String, List<ComposerAttachment>) -> Int = { _, _, _ -> 0 },
    onRemoveQuestionAttachment: (String, String, String) -> Unit = { _, _, _ -> },
    showAssistantFooter: Boolean = false,
    onForkMessage: ((ThreadFeedItem) -> Unit)? = null,
) {
    val plan = resolveThreadFeedRowPlan(item = item, hasStreamingDelta = streamingState != null)
    val localNavigator = LocalThreadLinkNavigator.current
    val clipboard = LocalClipboardManager.current
    val resolvedThreadLinkHandler: (String) -> Unit = remember(onOpenThreadLink, localNavigator, clipboard) {
        onOpenThreadLink ?: localNavigator ?: { threadId ->
            clipboard.setText(AnnotatedString("goat-thread://v1/$threadId"))
        }
    }

    if (!plan.hasStructuredPayloads) {
        if (plan.isUserBubble) {
            UserMessageBubble(
                item = item,
                streamingState = streamingState,
                onCopyCode = onCopyCode,
                onOpenThreadLink = resolvedThreadLinkHandler,
            )
        } else {
            OpenCanvasMessage(
                item = item,
                streamingState = streamingState,
                onCopyCode = onCopyCode,
                onOpenThreadLink = resolvedThreadLinkHandler,
                showFooter = showAssistantFooter,
                onForkMessage = onForkMessage,
            )
        }
        return
    }

    Column(
        modifier = Modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (plan.showBody || plan.showAttachments) {
            if (plan.isUserBubble) {
                UserMessageBubble(
                    item = item,
                    streamingState = streamingState,
                    onCopyCode = onCopyCode,
                    onOpenThreadLink = resolvedThreadLinkHandler,
                )
            } else {
                OpenCanvasMessage(
                    item = item,
                    streamingState = streamingState,
                    onCopyCode = onCopyCode,
                    onOpenThreadLink = resolvedThreadLinkHandler,
                    showFooter = showAssistantFooter,
                    onForkMessage = onForkMessage,
                )
            }
        }

        item.toolCall?.let { tool ->
            ToolCallCard(
                tool = tool,
                expanded = isToolExpanded,
                onToggleExpanded = onToggleToolExpanded,
            )
        }
        item.diff?.let { diff ->
            DiffPreviewCard(diff = diff)
        }
        item.approval?.let { approval ->
            val approvalId = approval.approvalId
            val hasExplicitState = inFlightActionIds != null || actionErrors != null
            val bridgedFlow = remember(approvalId, hasExplicitState) {
                if (hasExplicitState) null else ThreadActionBridge.observe(ThreadActionKind.APPROVAL, approvalId)
            }
            val bridgedState = bridgedFlow?.collectAsStateWithLifecycle()?.value
            val isSubmitting = if (inFlightActionIds != null) {
                approvalId in inFlightActionIds
            } else {
                bridgedState?.isSubmitting ?: false
            }
            val errorMessage = if (actionErrors != null) {
                actionErrors[approvalId]
            } else {
                bridgedState?.errorMessage
            }
            val retryCallback: (() -> Unit)? = when {
                onRetryApproval != null -> {
                    { onRetryApproval(approvalId) }
                }
                hasExplicitState -> null
                else -> bridgedState?.onRetry
            }
            InlineApprovalCard(
                item = item,
                approval = approval,
                onRespond = { approve -> onRespondApproval(approvalId, approve) },
                isSubmitting = isSubmitting,
                errorMessage = errorMessage,
                requiresBiometric = biometricPolicy(approval),
                onRetry = retryCallback,
            )
        }
        item.ask?.let { ask ->
            val askId = ask.askId
            val hasExplicitState = inFlightActionIds != null || actionErrors != null
            val bridgedFlow = remember(askId, hasExplicitState) {
                if (hasExplicitState) null else ThreadActionBridge.observe(ThreadActionKind.ASK, askId)
            }
            val bridgedState = bridgedFlow?.collectAsStateWithLifecycle()?.value
            val isSubmitting = if (inFlightActionIds != null) {
                askId in inFlightActionIds
            } else {
                bridgedState?.isSubmitting ?: false
            }
            val errorMessage = if (actionErrors != null) {
                actionErrors[askId]
            } else {
                bridgedState?.errorMessage
            }
            val retryCallback: (() -> Unit)? = when {
                onRetryAsk != null -> {
                    { onRetryAsk(askId) }
                }
                hasExplicitState -> null
                else -> bridgedState?.onRetry
            }
            val questionAttachments = draftQuestionAttachments[
                QuestionAttachmentKey(askId = askId, questionId = ask.questionId),
            ].orEmpty()
            val otherQuestionCount = otherQuestionsAttachmentCount(
                attachmentsByQuestion = draftQuestionAttachments,
                askId = askId,
                questionId = ask.questionId,
            )
            InlineAskCard(
                item = item,
                ask = ask,
                draftAnswer = draftAskAnswer,
                onDraftChange = { value -> onAskDraftChange(askId, value) },
                onSubmit = { explicit -> onSubmitAskAnswer(askId, explicit, ask.questionId) },
                isSubmitting = isSubmitting,
                errorMessage = errorMessage,
                onRetry = retryCallback,
                environmentId = environmentId,
                hostCalls = hostCalls,
                attachments = questionAttachments,
                otherQuestionsAttachmentCount = otherQuestionCount,
                onAttachmentsAdded = { added -> onQuestionAttachmentsAdded(askId, ask.questionId, added) },
                onRemoveAttachment = { attachmentId -> onRemoveQuestionAttachment(askId, ask.questionId, attachmentId) },
            )
        }
    }
}

/**
 * Assistant and system prose renders directly on the open transparent L1-Flat canvas with zero
 * outer bordered card wrapper (DESIGN.md §2 Surface Decision Tree, §3.4 NO 1). Terminal settled
 * assistant messages render RN's quiet below-prose copy/fork/timestamp footer (`renderMessageEntry.tsx`).
 */
@Composable
private fun OpenCanvasMessage(
    item: ThreadFeedItem,
    streamingState: State<String>?,
    onCopyCode: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    showFooter: Boolean = false,
    onForkMessage: ((ThreadFeedItem) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val isSystem = item.kind == ThreadMessageKind.SYSTEM
    val clipboard = LocalClipboardManager.current
    var copied by remember(item.id) { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1_500L)
            copied = false
        }
    }
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (item.attachments.isNotEmpty()) {
            ThreadAttachmentStrip(attachments = item.attachments)
        }

        if (streamingState != null) {
            StreamingBodyLeaf(
                baseBody = item.body,
                streamingState = streamingState,
                onCopyCode = onCopyCode,
                onOpenThreadLink = onOpenThreadLink,
                inCardContainer = false,
            )
        } else if (item.body.isNotBlank()) {
            MarkdownMessageBody(
                markdown = item.body,
                onCopyCode = onCopyCode,
                onOpenThreadLink = onOpenThreadLink,
                inCardContainer = false,
                mutedProse = isSystem,
            )
        }

        if (showFooter && !isSystem && streamingState == null && item.body.isNotBlank()) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier.padding(top = 2.dp),
            ) {
                FeedFooterIconButton(
                    icon = if (copied) Icons.Rounded.Check else Icons.Outlined.ContentCopy,
                    contentDescription = if (copied) "Copied message" else "Copy message",
                    tint = if (copied) colors.statusOnline else colors.foregroundMuted,
                    onClick = {
                        clipboard.setText(AnnotatedString(item.body))
                        copied = true
                    },
                )
                if (onForkMessage != null) {
                    FeedFooterIconButton(
                        icon = Icons.Outlined.AccountTree,
                        contentDescription = "Fork from message",
                        tint = colors.foregroundMuted,
                        onClick = { onForkMessage(item) },
                    )
                }
                if (item.timestampLabel.isNotBlank()) {
                    Text(
                        text = item.timestampLabel,
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                        modifier = Modifier.padding(start = 4.dp),
                    )
                }
            }
        }
    }
}

/**
 * User utterances render as a trailing-aligned L2-Bubble (20dp RN pill radius, max ~85% width,
 * neutral matte surface) with a quiet below-bubble footer row showing tabular timestamp + copy
 * icon (RN `renderMessageEntry.tsx:314-565`).
 */
@Composable
private fun UserMessageBubble(
    item: ThreadFeedItem,
    streamingState: State<String>?,
    onCopyCode: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    var copied by remember(item.id) { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1_500L)
            copied = false
        }
    }
    Column(
        modifier = Modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.End,
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        BoxWithConstraints(
            modifier = Modifier.fillMaxWidth(),
            contentAlignment = Alignment.CenterEnd,
        ) {
            val maxBubbleWidth = maxWidth * USER_BUBBLE_MAX_WIDTH_FRACTION
            Surface(
                shape = RoundedCornerShape(USER_BUBBLE_RADIUS),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.widthIn(max = maxBubbleWidth),
            ) {
                Column(
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (item.attachments.isNotEmpty()) {
                        ThreadAttachmentStrip(attachments = item.attachments)
                    }

                    if (streamingState != null) {
                        StreamingBodyLeaf(
                            baseBody = item.body,
                            streamingState = streamingState,
                            onCopyCode = onCopyCode,
                            onOpenThreadLink = onOpenThreadLink,
                            inCardContainer = true,
                        )
                    } else if (item.body.isNotBlank()) {
                        MarkdownMessageBody(
                            markdown = item.body,
                            onCopyCode = onCopyCode,
                            onOpenThreadLink = onOpenThreadLink,
                            inCardContainer = true,
                        )
                    }
                }
            }
        }

        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(2.dp),
            modifier = Modifier.padding(end = 2.dp),
        ) {
            if (item.timestampLabel.isNotBlank()) {
                Text(
                    text = item.timestampLabel,
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                )
            }
            if (item.body.isNotBlank()) {
                FeedFooterIconButton(
                    icon = if (copied) Icons.Rounded.Check else Icons.Outlined.ContentCopy,
                    contentDescription = if (copied) "Copied message" else "Copy message",
                    tint = if (copied) colors.statusOnline else colors.foregroundMuted,
                    onClick = {
                        clipboard.setText(AnnotatedString(item.body))
                        copied = true
                    },
                )
            }
        }
    }
}

@Composable
private fun FeedFooterIconButton(
    icon: androidx.compose.ui.graphics.vector.ImageVector,
    contentDescription: String,
    tint: androidx.compose.ui.graphics.Color,
    onClick: () -> Unit,
) {
    Box(
        modifier = Modifier
            .size(GoatTokens.MinTouchTarget)
            .clip(CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics { this.contentDescription = contentDescription },
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(16.dp),
        )
    }
}

@Composable
private fun ThreadAttachmentStrip(attachments: List<ComposerAttachment>) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        attachments.forEach { attachment ->
            Box(
                modifier = Modifier
                    .background(
                        color = colors.card,
                        shape = RoundedCornerShape(8.dp),
                    )
                    .padding(horizontal = 10.dp, vertical = 5.dp)
                    .semantics {
                        contentDescription = "${attachment.kind.label} attachment: ${attachment.name}"
                    },
            ) {
                Text(
                    text = "${attachment.kind.label}: ${attachment.name}",
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                )
            }
        }
    }
}

/**
 * Explicit loading / error + Retry status card for thread feed loading boundaries (`UX-STATE-01`).
 */
@Composable
internal fun ThreadFeedStatusCard(
    loadState: ThreadFeedLoadState,
    onRetry: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    when (loadState) {
        ThreadFeedLoadState.Ready -> Unit
        ThreadFeedLoadState.Loading -> Surface(
            shape = RoundedCornerShape(FEED_CARD_RADIUS),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = modifier
                .fillMaxWidth()
                .semantics {
                    liveRegion = LiveRegionMode.Polite
                    contentDescription = "Loading thread messages"
                },
        ) {
            Row(
                modifier = Modifier.padding(16.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                CircularProgressIndicator(
                    color = colors.foreground,
                    strokeWidth = 2.dp,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = "Loading thread…",
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
        }
        is ThreadFeedLoadState.Error -> Surface(
            shape = RoundedCornerShape(FEED_CARD_RADIUS),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier.padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Text(
                    text = "Unable to load thread",
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
                Text(
                    text = loadState.message,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.danger,
                )
                Button(
                    onClick = onRetry,
                    shape = RoundedCornerShape(10.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                    ),
                    modifier = Modifier
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .semantics { contentDescription = "Retry loading thread" },
                ) {
                    Text(text = "Retry", style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

/**
 * Leaf composable isolating high-frequency streaming token reads so parent feed rows do not
 * recompose on every incoming delta. Intentionally omits `animateItem()`.
 */
@Composable
private fun StreamingBodyLeaf(
    baseBody: String,
    streamingState: State<String>,
    onCopyCode: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
    inCardContainer: Boolean,
) {
    val delta = streamingState.value
    val combined = if (delta.isEmpty()) baseBody else baseBody + delta
    Box(
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
    ) {
        MarkdownMessageBody(
            markdown = combined,
            onCopyCode = onCopyCode,
            onOpenThreadLink = onOpenThreadLink,
            inCardContainer = inCardContainer,
        )
    }
}

@Composable
private fun MarkdownMessageBody(
    markdown: String,
    onCopyCode: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)? = null,
    inCardContainer: Boolean = false,
    mutedProse: Boolean = false,
) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val blocks = remember(markdown) { parseMarkdownBlocks(markdown) }
    val proseColor = if (mutedProse) colors.foregroundMuted else colors.foreground

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        blocks.forEach { block ->
            when (block) {
                is MarkdownBlock.Heading -> {
                    val headingStyle = when (block.level) {
                        1 -> MaterialTheme.typography.headlineSmall
                        2 -> MaterialTheme.typography.titleLarge
                        else -> MaterialTheme.typography.titleMedium
                    }
                    val presentation = styleInlineMarkdownPresentation(block.text, onOpenThreadLink)
                    Text(
                        text = presentation.annotated,
                        inlineContent = threadRefInlineContent(presentation.threadChips, colors),
                        style = headingStyle,
                        color = proseColor,
                    )
                }
                is MarkdownBlock.Bullet -> {
                    val presentation = styleInlineMarkdownPresentation(block.text, onOpenThreadLink)
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = "•",
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.foregroundMuted,
                        )
                        Text(
                            text = presentation.annotated,
                            inlineContent = threadRefInlineContent(presentation.threadChips, colors),
                            style = MaterialTheme.typography.bodyLarge,
                            color = proseColor,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
                is MarkdownBlock.Paragraph -> {
                    val presentation = styleInlineMarkdownPresentation(block.text, onOpenThreadLink)
                    Text(
                        text = presentation.annotated,
                        inlineContent = threadRefInlineContent(presentation.threadChips, colors),
                        style = MaterialTheme.typography.bodyLarge,
                        color = proseColor,
                    )
                }
                is MarkdownBlock.CodeBlock -> CodeBlockCard(
                    language = block.language,
                    code = block.code,
                    inCardContainer = inCardContainer,
                    onCopy = {
                        clipboard.setText(AnnotatedString(block.code))
                        onCopyCode(block.code)
                    },
                )
            }
        }
    }
}

@Composable
private fun CodeBlockCard(
    language: String?,
    code: String,
    inCardContainer: Boolean,
    onCopy: () -> Unit,
) {
    val colors = GoatTheme.colors
    val label = language ?: "code"
    val innerContent: @Composable () -> Unit = {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 12.dp, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = label,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foregroundMuted,
                )
                IconButton(
                    onClick = onCopy,
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.ContentCopy,
                        contentDescription = "Copy $label snippet",
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
            }
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            Text(
                text = code,
                style = GoatTokens.MonoStyle,
                color = colors.foreground,
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(12.dp),
            )
        }
    }

    if (inCardContainer) {
        // Inside a bordered user bubble, use a borderless tonal well so we never stack box-in-box.
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.card, RoundedCornerShape(CODE_WELL_RADIUS)),
        ) {
            innerContent()
        }
    } else {
        Surface(
            shape = RoundedCornerShape(CODE_WELL_RADIUS),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxWidth(),
        ) {
            innerContent()
        }
    }
}

@Composable
private fun styleInlineMarkdownPresentation(
    raw: String,
    onOpenThreadLink: ((String) -> Unit)? = null,
): InlineMarkdownPresentation {
    val colors = GoatTheme.colors
    return remember(raw, colors, onOpenThreadLink) {
        buildInlineMarkdownPresentation(
            raw = raw,
            colors = colors,
            onOpenThreadLink = onOpenThreadLink,
        )
    }
}

@Composable
private fun styleInlineMarkdown(
    raw: String,
    onOpenThreadLink: ((String) -> Unit)? = null,
): AnnotatedString = styleInlineMarkdownPresentation(raw, onOpenThreadLink).annotated

/**
 * Renders `INLINE-THREAD-REF-01` chips: rounded `6dp` monochrome pill with `groupedCard` fill,
 * `1dp` hairline rim, `Icons.Outlined.Forum` monochrome icon, and bounded ellipsized label.
 */
private fun threadRefInlineContent(
    chips: List<ThreadRefChipSpec>,
    colors: GoatColorTokens,
): Map<String, InlineTextContent> {
    if (chips.isEmpty()) return emptyMap()
    return chips.associate { chip ->
        val displayLabel = if (chip.label.length > THREAD_REF_MAX_LABEL_CHARS) {
            chip.label.take(THREAD_REF_MAX_LABEL_CHARS - 1) + "…"
        } else {
            chip.label
        }
        val estimatedWidthEm = estimateChipWidthEm(displayLabel)
        chip.id to InlineTextContent(
            placeholder = Placeholder(
                width = estimatedWidthEm.em,
                height = 1.45.em,
                placeholderVerticalAlign = PlaceholderVerticalAlign.TextCenter,
            ),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                modifier = Modifier
                    .background(colors.groupedCard, RoundedCornerShape(THREAD_REF_CHIP_RADIUS))
                    .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(THREAD_REF_CHIP_RADIUS))
                    .padding(horizontal = 6.dp, vertical = 2.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Forum,
                    contentDescription = "Thread reference",
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(12.dp),
                )
                Text(
                    text = displayLabel,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

private fun estimateChipWidthEm(label: String): Float {
    var textEm = 0f
    for (ch in label) {
        textEm += when {
            ch.code >= 0x1100 -> 0.95f
            ch in "ilI1.,|:;!'` " -> 0.38f
            ch in "mwMW@#" -> 0.80f
            else -> 0.56f
        }
    }
    return min(16.5f, 2.4f + textEm)
}

/**
 * Strips trailing unbalanced punctuation (`.,;:!?)]`) from a bare URL in O(n) linear time while
 * preserving balanced parentheses and brackets inside URL paths such as Wikipedia links.
 */
internal fun trimTrailingUnbalancedUrlPunctuation(rawUrl: String): Pair<String, String> {
    var openParens = 0
    var closeParens = 0
    var openBrackets = 0
    var closeBrackets = 0
    for (idx in 0 until rawUrl.length) {
        when (rawUrl[idx]) {
            '(' -> openParens++
            ')' -> closeParens++
            '[' -> openBrackets++
            ']' -> closeBrackets++
        }
    }

    var end = rawUrl.length
    while (end > 0) {
        val last = rawUrl[end - 1]
        when {
            last in ALWAYS_STRIP_TRAILING_URL_PUNCT -> end--
            last == ')' && closeParens > openParens -> {
                closeParens--
                end--
            }
            last == '(' && openParens > closeParens -> {
                openParens--
                end--
            }
            last == ']' && closeBrackets > openBrackets -> {
                closeBrackets--
                end--
            }
            last == '[' && openBrackets > closeBrackets -> {
                openBrackets--
                end--
            }
            else -> break
        }
    }
    return rawUrl.substring(0, end) to rawUrl.substring(end)
}

internal fun parseThreadRefId(href: String): String? =
    THREAD_LINK_HREF_REGEX.matchEntire(href)?.groupValues?.getOrNull(1)

/**
 * Pure single-pass linear inline Markdown tokenizer supporting inline code (highest precedence),
 * Markdown links (with balanced destination parens and nested inline spans in labels),
 * angle-bracket autolinks (`<https://...>`), bare HTTP/HTTPS URLs (with O(n) unbalanced trailing
 * punctuation stripping), `goat-thread://` / `t3-thread://` references, and nested `**bold**`,
 * `*italic*`, and `~~strikethrough~~` (single-tilde disabled per DESIGN.md §9).
 */
internal fun parseInlineMarkdownTokens(
    raw: String,
    depth: Int = 0,
    allowLinks: Boolean = true,
): List<InlineMarkdownToken> {
    if (raw.isEmpty()) return emptyList()
    val tokens = mutableListOf<InlineMarkdownToken>()
    val textBuffer = StringBuilder()

    fun flushText() {
        if (textBuffer.isNotEmpty()) {
            tokens += InlineMarkdownToken.Text(textBuffer.toString())
            textBuffer.setLength(0)
        }
    }

    var i = 0
    val len = raw.length
    var lineEnd = raw.indexOf('\n').let { if (it == -1) len else it }
    // Per-line high-water failure flags prevent quadratic rescanning on pathological unmatched delimiters.
    var noMoreBackticksOnLine = false
    var noMoreCloseAngleOnLine = false
    var noMoreLinkCloseOnLine = false
    var noMoreBoldCloseOnLine = false
    var noMoreStrikeCloseOnLine = false
    var noMoreItalicCloseOnLine = false

    while (i < len) {
        val ch = raw[i]
        if (ch == '\n') {
            textBuffer.append(ch)
            i++
            lineEnd = raw.indexOf('\n', startIndex = i).let { if (it == -1) len else it }
            noMoreBackticksOnLine = false
            noMoreCloseAngleOnLine = false
            noMoreLinkCloseOnLine = false
            noMoreBoldCloseOnLine = false
            noMoreStrikeCloseOnLine = false
            noMoreItalicCloseOnLine = false
            continue
        }

        // 1. Inline code: `code` (always highest precedence; no nested formatting)
        if (ch == '`' && !noMoreBackticksOnLine) {
            val close = indexOfCharBefore(raw, '`', start = i + 1, endExclusive = lineEnd)
            if (close == -1) {
                noMoreBackticksOnLine = true
            } else if (close > i + 1) {
                flushText()
                tokens += InlineMarkdownToken.Code(raw.substring(i + 1, close))
                i = close + 1
                continue
            }
        }

        // 2. Angle-bracket autolink: <https://...> or <goat-thread://v1/...>
        if (allowLinks && ch == '<' && !noMoreCloseAngleOnLine) {
            val closeAngle = indexOfCharBefore(raw, '>', start = i + 1, endExclusive = lineEnd)
            if (closeAngle == -1) {
                noMoreCloseAngleOnLine = true
            } else if (closeAngle > i + 1) {
                val candidate = raw.substring(i + 1, closeAngle)
                if (candidate.none { it.isWhitespace() }) {
                    val threadId = parseThreadRefId(candidate)
                    if (threadId != null) {
                        flushText()
                        tokens += InlineMarkdownToken.ThreadRef(
                            label = threadId,
                            href = candidate,
                            threadId = threadId,
                        )
                        i = closeAngle + 1
                        continue
                    } else if (SAFE_EXTERNAL_URL_REGEX.matches(candidate)) {
                        flushText()
                        tokens += InlineMarkdownToken.Link(
                            label = candidate,
                            url = candidate,
                        )
                        i = closeAngle + 1
                        continue
                    }
                }
            }
        }

        // 3. Markdown link: [label](url) or [label](<url>)
        if (allowLinks && ch == '[' && !noMoreLinkCloseOnLine) {
            val closeBracket = indexOfCharBefore(raw, ']', start = i + 1, endExclusive = lineEnd)
            if (closeBracket == -1) {
                noMoreLinkCloseOnLine = true
            } else {
                val parsedLink = tryParseMarkdownLink(raw, openBracket = i, closeBracket = closeBracket, lineEnd = lineEnd)
                if (parsedLink != null) {
                    flushText()
                    val (label, dest, nextIndex) = parsedLink
                    val threadId = parseThreadRefId(dest)
                    when {
                        threadId != null -> tokens += InlineMarkdownToken.ThreadRef(
                            label = label,
                            href = dest,
                            threadId = threadId,
                        )
                        SAFE_EXTERNAL_URL_REGEX.matches(dest) -> {
                            val children = if (depth < MAX_INLINE_NESTING_DEPTH) {
                                parseInlineMarkdownTokens(label, depth = depth + 1, allowLinks = false)
                            } else {
                                listOf(InlineMarkdownToken.Text(label))
                            }
                            tokens += InlineMarkdownToken.Link(
                                label = label,
                                url = dest,
                                children = children,
                            )
                        }
                        else -> textBuffer.append(label)
                    }
                    i = nextIndex
                    continue
                }
            }
        }

        // 4. Bold: **text** (respects inline code spans & supports nested links/italic/strike)
        if (ch == '*' && i + 1 < lineEnd && raw[i + 1] == '*' && !noMoreBoldCloseOnLine) {
            val close = findClosingDelimiter(raw, startContent = i + 2, lineEnd = lineEnd, delimiter = "**")
            if (close == -1) {
                if (raw.indexOf("**", startIndex = i + 2).let { it == -1 || it + 2 > lineEnd }) {
                    noMoreBoldCloseOnLine = true
                }
            } else {
                flushText()
                val inner = raw.substring(i + 2, close)
                val children = if (depth < MAX_INLINE_NESTING_DEPTH) {
                    parseInlineMarkdownTokens(inner, depth = depth + 1, allowLinks = allowLinks)
                } else {
                    listOf(InlineMarkdownToken.Text(inner))
                }
                tokens += InlineMarkdownToken.Bold(text = inner, children = children)
                i = close + 2
                continue
            }
        }

        // 5. Double-tilde strikethrough: ~~text~~ (single tilde stays literal per DESIGN.md §9)
        if (ch == '~' && i + 1 < lineEnd && raw[i + 1] == '~' && !noMoreStrikeCloseOnLine) {
            val close = findClosingDelimiter(raw, startContent = i + 2, lineEnd = lineEnd, delimiter = "~~")
            if (close == -1) {
                if (raw.indexOf("~~", startIndex = i + 2).let { it == -1 || it + 2 > lineEnd }) {
                    noMoreStrikeCloseOnLine = true
                }
            } else {
                flushText()
                val inner = raw.substring(i + 2, close)
                val children = if (depth < MAX_INLINE_NESTING_DEPTH) {
                    parseInlineMarkdownTokens(inner, depth = depth + 1, allowLinks = allowLinks)
                } else {
                    listOf(InlineMarkdownToken.Text(inner))
                }
                tokens += InlineMarkdownToken.Strikethrough(text = inner, children = children)
                i = close + 2
                continue
            }
        }

        // 6. Italic: *text* (non-whitespace flanking, respects inline code spans)
        if (ch == '*' && (i + 1 >= lineEnd || raw[i + 1] != '*') && !noMoreItalicCloseOnLine) {
            val close = findClosingSingleStar(raw, startContent = i + 1, lineEnd = lineEnd)
            if (close == -1) {
                if (indexOfCharBefore(raw, '*', start = i + 1, endExclusive = lineEnd) == -1) {
                    noMoreItalicCloseOnLine = true
                }
            } else {
                flushText()
                val inner = raw.substring(i + 1, close)
                val children = if (depth < MAX_INLINE_NESTING_DEPTH) {
                    parseInlineMarkdownTokens(inner, depth = depth + 1, allowLinks = allowLinks)
                } else {
                    listOf(InlineMarkdownToken.Text(inner))
                }
                tokens += InlineMarkdownToken.Italic(text = inner, children = children)
                i = close + 1
                continue
            }
        }

        // 7. Bare URL or bare goat-thread:// / t3-thread:// reference
        val precededByWord = i > 0 && raw[i - 1].isLetterOrDigit()
        if (allowLinks && !precededByWord && (ch == 'h' || ch == 'g' || ch == 't')) {
            val match = BARE_URL_OR_THREAD_REGEX.matchAt(raw, i)
            if (match != null) {
                val boundedRaw = if (match.range.last >= lineEnd) {
                    raw.substring(i, lineEnd)
                } else {
                    match.value
                }
                val (cleanUrl, _) = trimTrailingUnbalancedUrlPunctuation(boundedRaw)
                if (cleanUrl.isNotEmpty()) {
                    val threadId = parseThreadRefId(cleanUrl)
                    if (threadId != null) {
                        flushText()
                        tokens += InlineMarkdownToken.ThreadRef(
                            label = threadId,
                            href = cleanUrl,
                            threadId = threadId,
                        )
                        i += cleanUrl.length
                        continue
                    } else if (SAFE_EXTERNAL_URL_REGEX.matches(cleanUrl)) {
                        flushText()
                        tokens += InlineMarkdownToken.Link(
                            label = cleanUrl,
                            url = cleanUrl,
                        )
                        i += cleanUrl.length
                        continue
                    }
                }
            }
        }

        textBuffer.append(ch)
        i++
    }

    flushText()
    return tokens
}

private data class ParsedMarkdownLink(
    val label: String,
    val destination: String,
    val nextIndex: Int,
)

private fun indexOfCharBefore(raw: String, target: Char, start: Int, endExclusive: Int): Int {
    for (idx in start until endExclusive) {
        if (raw[idx] == target) return idx
    }
    return -1
}

private fun tryParseMarkdownLink(
    raw: String,
    openBracket: Int,
    closeBracket: Int,
    lineEnd: Int,
): ParsedMarkdownLink? {
    if (closeBracket <= openBracket + 1 || closeBracket + 1 >= lineEnd || raw[closeBracket + 1] != '(') {
        return null
    }
    val label = raw.substring(openBracket + 1, closeBracket)

    var pos = closeBracket + 2
    if (pos >= lineEnd) return null

    // Angle-bracket destination: [label](<url>)
    if (raw[pos] == '<') {
        val closeAngle = indexOfCharBefore(raw, '>', start = pos + 1, endExclusive = lineEnd)
        if (closeAngle <= pos + 1 || closeAngle + 1 >= lineEnd || raw[closeAngle + 1] != ')') return null
        val dest = raw.substring(pos + 1, closeAngle).trim()
        if (dest.isEmpty() || dest.any { it.isWhitespace() }) return null
        return ParsedMarkdownLink(label = label, destination = dest, nextIndex = closeAngle + 2)
    }

    // Standard destination supporting balanced nested parentheses like Wikipedia links.
    val destStart = pos
    var parenDepth = 0
    while (pos < lineEnd) {
        val c = raw[pos]
        if (c.isWhitespace()) return null
        when (c) {
            '(' -> parenDepth++
            ')' -> {
                if (parenDepth == 0) {
                    val dest = raw.substring(destStart, pos)
                    if (dest.isEmpty()) return null
                    return ParsedMarkdownLink(label = label, destination = dest, nextIndex = pos + 1)
                }
                parenDepth--
            }
        }
        pos++
    }
    return null
}

/**
 * Finds the closing 2-character delimiter on the same line while skipping over matched inline
 * code spans (so `` **run `x**2` here** `` respects code-span precedence).
 */
private fun findClosingDelimiter(
    raw: String,
    startContent: Int,
    lineEnd: Int,
    delimiter: String,
): Int {
    if (startContent >= lineEnd || raw[startContent].isWhitespace()) return -1
    val d0 = delimiter[0]
    val d1 = delimiter[1]
    var i = startContent
    while (i + 1 < lineEnd) {
        val c = raw[i]
        if (c == '`') {
            val closeTick = indexOfCharBefore(raw, '`', start = i + 1, endExclusive = lineEnd)
            if (closeTick > i + 1) {
                i = closeTick + 1
                continue
            }
        }
        if (c == d0 && raw[i + 1] == d1 && i > startContent && !raw[i - 1].isWhitespace()) {
            return i
        }
        i++
    }
    return -1
}

private fun findClosingSingleStar(raw: String, startContent: Int, lineEnd: Int): Int {
    if (startContent >= lineEnd || raw[startContent].isWhitespace()) return -1
    var i = startContent
    while (i < lineEnd) {
        val c = raw[i]
        if (c == '`') {
            val closeTick = indexOfCharBefore(raw, '`', start = i + 1, endExclusive = lineEnd)
            if (closeTick > i + 1) {
                i = closeTick + 1
                continue
            }
        }
        if (c == '*') {
            val isDouble = (i + 1 < lineEnd && raw[i + 1] == '*') ||
                (i > startContent && raw[i - 1] == '*')
            if (!isDouble && i > startContent && !raw[i - 1].isWhitespace()) {
                return i
            }
        }
        i++
    }
    return -1
}

internal fun buildInlineMarkdownPresentation(
    raw: String,
    colors: GoatColorTokens,
    onOpenThreadLink: ((String) -> Unit)? = null,
): InlineMarkdownPresentation {
    val tokens = parseInlineMarkdownTokens(raw)
    val externalLinkStyles = TextLinkStyles(
        style = SpanStyle(
            color = colors.link,
            textDecoration = TextDecoration.Underline,
        ),
    )
    // INLINE-THREAD-REF-01: unified neutral monochrome pill (never chromatic blue/underline).
    val threadRefLinkStyles = TextLinkStyles(
        style = SpanStyle(
            color = colors.foreground,
            background = colors.groupedCard,
            fontWeight = FontWeight.Medium,
            textDecoration = TextDecoration.None,
        ),
    )
    val chips = mutableListOf<ThreadRefChipSpec>()

    val annotated = buildAnnotatedString {
        appendInlineTokens(
            tokens = tokens,
            colors = colors,
            externalLinkStyles = externalLinkStyles,
            threadRefLinkStyles = threadRefLinkStyles,
            onOpenThreadLink = onOpenThreadLink,
            chips = chips,
        )
    }
    return InlineMarkdownPresentation(annotated = annotated, threadChips = chips)
}

private fun AnnotatedString.Builder.appendInlineTokens(
    tokens: List<InlineMarkdownToken>,
    colors: GoatColorTokens,
    externalLinkStyles: TextLinkStyles,
    threadRefLinkStyles: TextLinkStyles,
    onOpenThreadLink: ((String) -> Unit)?,
    chips: MutableList<ThreadRefChipSpec>,
) {
    tokens.forEach { token ->
        when (token) {
            is InlineMarkdownToken.Text -> append(token.text)
            is InlineMarkdownToken.Code -> {
                pushStyle(
                    SpanStyle(
                        fontFamily = FontFamily.Monospace,
                        background = colors.groupedCard,
                        color = colors.foreground,
                    ),
                )
                append(token.code)
                pop()
            }
            is InlineMarkdownToken.Bold -> {
                pushStyle(SpanStyle(fontWeight = FontWeight.SemiBold))
                appendInlineTokens(
                    tokens = token.children,
                    colors = colors,
                    externalLinkStyles = externalLinkStyles,
                    threadRefLinkStyles = threadRefLinkStyles,
                    onOpenThreadLink = onOpenThreadLink,
                    chips = chips,
                )
                pop()
            }
            is InlineMarkdownToken.Italic -> {
                pushStyle(SpanStyle(fontStyle = FontStyle.Italic))
                appendInlineTokens(
                    tokens = token.children,
                    colors = colors,
                    externalLinkStyles = externalLinkStyles,
                    threadRefLinkStyles = threadRefLinkStyles,
                    onOpenThreadLink = onOpenThreadLink,
                    chips = chips,
                )
                pop()
            }
            is InlineMarkdownToken.Strikethrough -> {
                pushStyle(
                    SpanStyle(
                        textDecoration = TextDecoration.LineThrough,
                        color = colors.foregroundMuted,
                    ),
                )
                appendInlineTokens(
                    tokens = token.children,
                    colors = colors,
                    externalLinkStyles = externalLinkStyles,
                    threadRefLinkStyles = threadRefLinkStyles,
                    onOpenThreadLink = onOpenThreadLink,
                    chips = chips,
                )
                pop()
            }
            is InlineMarkdownToken.Link -> {
                withLink(
                    LinkAnnotation.Url(
                        url = token.url,
                        styles = externalLinkStyles,
                    ),
                ) {
                    appendInlineTokens(
                        tokens = token.children,
                        colors = colors,
                        externalLinkStyles = externalLinkStyles,
                        threadRefLinkStyles = threadRefLinkStyles,
                        onOpenThreadLink = onOpenThreadLink,
                        chips = chips,
                    )
                }
            }
            is InlineMarkdownToken.ThreadRef -> {
                val chipId = "$THREAD_REF_CHIP_KEY_PREFIX${chips.size}"
                chips += ThreadRefChipSpec(
                    id = chipId,
                    label = token.label,
                    href = token.href,
                    threadId = token.threadId,
                )
                // Always attach a LinkInteractionListener so tapping a custom `goat-thread://`
                // URI never delegates to Android's unregistered LocalUriHandler.
                val safeListener = LinkInteractionListener {
                    onOpenThreadLink?.invoke(token.threadId)
                }
                withLink(
                    LinkAnnotation.Url(
                        url = token.href,
                        styles = threadRefLinkStyles,
                        linkInteractionListener = safeListener,
                    ),
                ) {
                    appendInlineContent(chipId, token.label)
                }
            }
        }
    }
}

internal fun buildInlineMarkdownAnnotatedString(
    raw: String,
    colors: GoatColorTokens,
    onOpenThreadLink: ((String) -> Unit)? = null,
): AnnotatedString = buildInlineMarkdownPresentation(
    raw = raw,
    colors = colors,
    onOpenThreadLink = onOpenThreadLink,
).annotated
