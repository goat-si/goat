package si.goat.mobile.features.pullrequests.activity

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.pullrequests.data.ChangeRequestTerminology
import si.goat.mobile.features.pullrequests.data.PullRequestActor
import si.goat.mobile.features.pullrequests.ui.PullRequestEmptyState
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Shared composables for the PR Activity, Discussion, and Guide surfaces.
 *
 * Ports:
 * - PullRequestPresentation.tsx:13-71 (PullRequestReadStatus, PullRequestAvatar)
 * - PullRequestControls.tsx:36-107 (PullRequestCardRow)
 */
@Composable
internal fun PullRequestAvatar(
    actor: PullRequestActor?,
    modifier: Modifier = Modifier,
    size: Dp = 24.dp,
) {
    val initial = actor?.login?.firstOrNull()?.uppercaseChar()?.toString() ?: "?"
    val label = actor?.login ?: "Unknown author"
    Box(
        modifier = modifier
            .size(size)
            .clip(CircleShape)
            .background(GoatTheme.colors.groupedCard)
            .border(GoatTokens.BorderWidth, GoatTheme.colors.border, CircleShape)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = initial,
            style = MaterialTheme.typography.labelMedium,
            color = GoatTheme.colors.foregroundMuted,
            maxLines = 1,
        )
    }
}

/** RN PullRequestPresentation.tsx:13-33. */
@Composable
internal fun PullRequestReadStatus(
    pending: Boolean,
    error: String?,
    unavailable: String?,
    terminology: ChangeRequestTerminology,
    modifier: Modifier = Modifier,
) {
    when {
        unavailable != null -> {
            Text(
                text = unavailable,
                style = MaterialTheme.typography.bodyMedium,
                color = GoatTheme.colors.foregroundMuted,
                modifier = modifier.fillMaxWidth().padding(vertical = 24.dp),
            )
        }
        pending -> {
            Box(
                modifier = modifier.fillMaxWidth().padding(vertical = 40.dp),
                contentAlignment = Alignment.Center,
            ) {
                CircularProgressIndicator(
                    color = GoatTheme.colors.foreground,
                    strokeWidth = 2.dp,
                    modifier = Modifier.size(24.dp),
                )
            }
        }
        error != null -> {
            PullRequestEmptyState(
                title = "Couldn't load this ${terminology.singular}",
                detail = error,
                modifier = modifier,
            )
        }
    }
}

/** RN PullRequestControls.tsx:36-107. */
@Composable
internal fun PullRequestCardRow(
    title: String,
    icon: ImageVector,
    modifier: Modifier = Modifier,
    detail: String? = null,
    tint: Color = GoatTheme.colors.foregroundMuted,
    last: Boolean = false,
    onClick: (() -> Unit)? = null,
) {
    val clickableModifier = if (onClick != null) {
        Modifier.clickable(role = Role.Button, onClick = onClick)
    } else {
        Modifier
    }
    Column(modifier = modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 52.dp)
                .then(clickableModifier)
                .padding(horizontal = 16.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = tint,
                modifier = Modifier.size(18.dp),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = GoatTheme.colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (!detail.isNullOrBlank()) {
                    Text(
                        text = detail,
                        style = MaterialTheme.typography.bodySmall,
                        color = GoatTheme.colors.foregroundMuted,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            if (onClick != null) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                    contentDescription = null,
                    tint = GoatTheme.colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
        }
        if (!last) {
            HorizontalDivider(
                thickness = GoatTokens.BorderWidth,
                color = GoatTheme.colors.divider,
            )
        }
    }
}

/**
 * Lightweight inline/block markdown renderer for PR comments, discussion replies, and guide copy.
 * Keeps all text at >= 12.sp using theme tokens.
 */
@Composable
internal fun PullRequestMarkdownText(
    markdown: String,
    modifier: Modifier = Modifier,
    color: Color = GoatTheme.colors.foreground,
) {
    val colors = GoatTheme.colors
    val blocks = remember(markdown) { parseMarkdownBlocks(markdown) }
    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        blocks.forEach { block ->
            when (block) {
                is MarkdownBlock.CodeBlock -> {
                    Surface(
                        shape = RoundedCornerShape(10.dp),
                        color = colors.screen,
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = block.code,
                            style = GoatTokens.MonoStyle,
                            color = colors.foreground,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                        )
                    }
                }
                is MarkdownBlock.Heading -> {
                    Text(
                        text = styleInlineMarkdown(block.text, colors),
                        style = MaterialTheme.typography.titleMedium,
                        color = color,
                    )
                }
                is MarkdownBlock.Bullet -> {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = "•",
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                        Text(
                            text = styleInlineMarkdown(block.text, colors),
                            style = MaterialTheme.typography.bodyMedium,
                            color = color,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
                is MarkdownBlock.Quote -> {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(colors.screen, RoundedCornerShape(6.dp))
                            .padding(horizontal = 10.dp, vertical = 6.dp),
                    ) {
                        Text(
                            text = styleInlineMarkdown(block.text, colors),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                is MarkdownBlock.Paragraph -> {
                    Text(
                        text = styleInlineMarkdown(block.text, colors),
                        style = MaterialTheme.typography.bodyMedium,
                        color = color,
                    )
                }
            }
        }
    }
}

private sealed interface MarkdownBlock {
    data class Paragraph(val text: String) : MarkdownBlock
    data class Heading(val text: String) : MarkdownBlock
    data class Bullet(val text: String) : MarkdownBlock
    data class Quote(val text: String) : MarkdownBlock
    data class CodeBlock(val code: String) : MarkdownBlock
}

private fun parseMarkdownBlocks(markdown: String): List<MarkdownBlock> {
    val lines = markdown.replace("\r\n", "\n").lines()
    val blocks = mutableListOf<MarkdownBlock>()
    val paragraph = mutableListOf<String>()
    var inFence = false
    val fenceLines = mutableListOf<String>()

    fun flushParagraph() {
        if (paragraph.isNotEmpty()) {
            blocks.add(MarkdownBlock.Paragraph(paragraph.joinToString("\n")))
            paragraph.clear()
        }
    }

    for (line in lines) {
        val trimmed = line.trimStart()
        if (trimmed.startsWith("```")) {
            if (inFence) {
                blocks.add(MarkdownBlock.CodeBlock(fenceLines.joinToString("\n")))
                fenceLines.clear()
                inFence = false
            } else {
                flushParagraph()
                inFence = true
            }
            continue
        }
        if (inFence) {
            fenceLines.add(line)
            continue
        }
        when {
            trimmed.isEmpty() -> flushParagraph()
            trimmed.startsWith("#") && trimmed.dropWhile { it == '#' }.startsWith(" ") -> {
                flushParagraph()
                blocks.add(MarkdownBlock.Heading(trimmed.dropWhile { it == '#' }.trim()))
            }
            trimmed.startsWith("- ") || trimmed.startsWith("* ") -> {
                flushParagraph()
                blocks.add(MarkdownBlock.Bullet(trimmed.substring(2).trim()))
            }
            trimmed.startsWith("> ") -> {
                flushParagraph()
                blocks.add(MarkdownBlock.Quote(trimmed.substring(2).trim()))
            }
            else -> paragraph.add(line)
        }
    }
    if (inFence && fenceLines.isNotEmpty()) {
        blocks.add(MarkdownBlock.CodeBlock(fenceLines.joinToString("\n")))
    }
    flushParagraph()
    return blocks
}

private fun styleInlineMarkdown(text: String, colors: GoatColorTokens): AnnotatedString =
    buildAnnotatedString {
        var i = 0
        while (i < text.length) {
            when {
                text.startsWith("`", i) -> {
                    val end = text.indexOf('`', i + 1)
                    if (end > i + 1) {
                        val start = length
                        append(text.substring(i + 1, end))
                        addStyle(
                            SpanStyle(
                                fontFamily = FontFamily.Monospace,
                                background = colors.groupedCard,
                            ),
                            start,
                            length,
                        )
                        i = end + 1
                    } else {
                        append(text[i])
                        i++
                    }
                }
                text.startsWith("**", i) -> {
                    val end = text.indexOf("**", i + 2)
                    if (end > i + 2) {
                        val start = length
                        append(text.substring(i + 2, end))
                        addStyle(SpanStyle(fontWeight = FontWeight.SemiBold), start, length)
                        i = end + 2
                    } else {
                        append(text[i])
                        i++
                    }
                }
                text.startsWith("*", i) && !text.startsWith("**", i) -> {
                    val end = text.indexOf('*', i + 1)
                    if (end > i + 1) {
                        val start = length
                        append(text.substring(i + 1, end))
                        addStyle(SpanStyle(fontStyle = FontStyle.Italic), start, length)
                        i = end + 1
                    } else {
                        append(text[i])
                        i++
                    }
                }
                else -> {
                    append(text[i])
                    i++
                }
            }
        }
    }
