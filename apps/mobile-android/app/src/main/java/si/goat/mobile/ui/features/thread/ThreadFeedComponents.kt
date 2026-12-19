package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material.icons.outlined.Forum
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
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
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
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.InlineApprovalPayload
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens
import kotlin.math.min

internal val USER_BUBBLE_RADIUS = 14.dp
internal val FEED_CARD_RADIUS = 12.dp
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
    onSubmitAskAnswer: (String, String?) -> Unit,
    onCopyCode: (String) -> Unit,
    inFlightActionIds: Set<String>? = null,
    actionErrors: Map<String, String>? = null,
    onRetryApproval: ((String) -> Unit)? = null,
    onRetryAsk: ((String) -> Unit)? = null,
    onOpenThreadLink: ((String) -> Unit)? = null,
    biometricPolicy: (InlineApprovalPayload) -> Boolean = ::approvalRequiresBiometric,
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
            InlineAskCard(
                item = item,
                ask = ask,
                draftAnswer = draftAskAnswer,
                onDraftChange = { value -> onAskDraftChange(askId, value) },
                onSubmit = { explicit -> onSubmitAskAnswer(askId, explicit) },
                isSubmitting = isSubmitting,
                errorMessage = errorMessage,
                onRetry = retryCallback,
            )
        }
    }
}

/**
 * Assistant and system prose renders directly on the open transparent L1-Flat canvas with zero
 * outer bordered card wrapper (DESIGN.md §2 Surface Decision Tree, §3.4 NO 1).
 */
@Composable
internal fun OpenCanvasMessage(
    item: ThreadFeedItem,
    streamingState: State<String>?,
    onCopyCode: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val isSystem = item.kind == ThreadMessageKind.SYSTEM
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = item.authorLabel,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
            )
            Text(
                text = item.timestampLabel,
                style = GoatTokens.TabularNumericStyle,
                color = colors.foregroundTertiary,
            )
        }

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
    }
}

/**
 * User utterances render as a trailing-aligned L2-Bubble (14dp radius, max ~85% width, neutral
 * matte surface with uniform 1dp hairline rim per DESIGN.md §2 & §3.4 YES 3).
 */
@Composable
internal fun UserMessageBubble(
    item: ThreadFeedItem,
    streamingState: State<String>?,
    onCopyCode: (String) -> Unit,
    onOpenThreadLink: ((String) -> Unit)?,
) {
    val colors = GoatTheme.colors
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
                Row(
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = item.authorLabel,
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foregroundMuted,
                    )
                    Text(
                        text = item.timestampLabel,
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundTertiary,
                    )
                }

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
