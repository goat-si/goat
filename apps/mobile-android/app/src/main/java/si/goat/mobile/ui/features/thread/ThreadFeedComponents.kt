package si.goat.mobile.ui.features.thread

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.ThreadFeedItem
import si.goat.mobile.core.ThreadMessageKind
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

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
) {
    when {
        item.toolCall != null -> ToolCallCard(
            tool = item.toolCall,
            expanded = isToolExpanded,
            onToggleExpanded = onToggleToolExpanded,
        )
        item.diff != null -> DiffPreviewCard(diff = item.diff)
        item.approval != null -> InlineApprovalCard(
            item = item,
            approval = item.approval,
            onRespond = { approve -> onRespondApproval(item.approval.approvalId, approve) },
        )
        item.ask != null -> InlineAskCard(
            item = item,
            ask = item.ask,
            draftAnswer = draftAskAnswer,
            onDraftChange = { value -> onAskDraftChange(item.ask.askId, value) },
            onSubmit = { explicit -> onSubmitAskAnswer(item.ask.askId, explicit) },
        )
        else -> StandardMessageCard(
            item = item,
            streamingState = streamingState,
            onCopyCode = onCopyCode,
        )
    }
}

@Composable
private fun StandardMessageCard(
    item: ThreadFeedItem,
    streamingState: State<String>?,
    onCopyCode: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val surfaceColor = when (item.kind) {
        ThreadMessageKind.USER -> colors.groupedCard
        ThreadMessageKind.ASSISTANT -> colors.card
        ThreadMessageKind.SYSTEM -> colors.screen
        else -> colors.card
    }

    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = surfaceColor,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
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
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    item.attachments.forEach { attachment ->
                        GoatSemanticBadge(
                            label = "${attachment.kind.label}: ${attachment.name}",
                            containerColor = colors.card,
                            contentColor = colors.foregroundMuted,
                        )
                    }
                }
            }

            if (streamingState != null) {
                StreamingBodyLeaf(
                    baseBody = item.body,
                    streamingState = streamingState,
                )
            } else {
                MarkdownMessageBody(
                    markdown = item.body,
                    onCopyCode = onCopyCode,
                )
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
) {
    val delta = streamingState.value
    Text(
        text = if (delta.isEmpty()) baseBody else baseBody + delta,
        style = MaterialTheme.typography.bodyLarge,
        color = GoatTheme.colors.foreground,
    )
}

@Composable
private fun MarkdownMessageBody(
    markdown: String,
    onCopyCode: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    val clipboard = LocalClipboardManager.current
    val blocks = remember(markdown) { parseMarkdownBlocks(markdown) }

    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        blocks.forEach { block ->
            when (block) {
                is MarkdownBlock.Heading -> Text(
                    text = block.text,
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                )
                is MarkdownBlock.Bullet -> Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Text(
                        text = "•",
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foregroundMuted,
                    )
                    Text(
                        text = styleInlineMarkdown(block.text),
                        style = MaterialTheme.typography.bodyLarge,
                        color = colors.foreground,
                        modifier = Modifier.weight(1f),
                    )
                }
                is MarkdownBlock.Paragraph -> Text(
                    text = styleInlineMarkdown(block.text),
                    style = MaterialTheme.typography.bodyLarge,
                    color = colors.foreground,
                )
                is MarkdownBlock.CodeBlock -> Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = colors.groupedCard,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(modifier = Modifier.padding(10.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = block.language ?: "code",
                                style = MaterialTheme.typography.labelSmall,
                                color = colors.foregroundMuted,
                            )
                            IconButton(
                                onClick = {
                                    clipboard.setText(AnnotatedString(block.code))
                                    onCopyCode(block.code)
                                },
                                modifier = Modifier.size(GoatTokens.MinTouchTarget),
                            ) {
                                Icon(
                                    imageVector = Icons.Outlined.ContentCopy,
                                    contentDescription = "Copy code",
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(16.dp),
                                )
                            }
                        }
                        Text(
                            text = block.code,
                            style = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            color = colors.foreground,
                            modifier = Modifier.horizontalScroll(rememberScrollState()),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun styleInlineMarkdown(raw: String): AnnotatedString {
    val colors = GoatTheme.colors
    return remember(raw, colors) {
        buildAnnotatedString {
            var cursor = 0
            val tokenRegex = Regex("`([^`]+)`|(https?://\\S+)")
            for (match in tokenRegex.findAll(raw)) {
                if (match.range.first > cursor) {
                    append(raw.substring(cursor, match.range.first))
                }
                val inlineCode = match.groups[1]?.value
                val url = match.groups[2]?.value
                when {
                    inlineCode != null -> {
                        pushStyle(
                            SpanStyle(
                                fontFamily = FontFamily.Monospace,
                                background = colors.groupedCard,
                                color = colors.foreground,
                            ),
                        )
                        append(inlineCode)
                        pop()
                    }
                    url != null -> {
                        pushStyle(
                            SpanStyle(
                                color = colors.link,
                                textDecoration = TextDecoration.Underline,
                            ),
                        )
                        append(url)
                        pop()
                    }
                }
                cursor = match.range.last + 1
            }
            if (cursor < raw.length) {
                append(raw.substring(cursor))
            }
        }
    }
}
