package si.goat.mobile.features.prs.activity

import si.goat.mobile.features.prs.ui.LocalForgeLinkOpener
import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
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
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestActor
import si.goat.mobile.features.prs.detail.PullRequestInlineSpan
import si.goat.mobile.features.prs.detail.PullRequestMarkdownLogic
import si.goat.mobile.features.prs.ui.PullRequestEmptyState
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.RichContentWebLinks
import si.goat.mobile.features.richcontent.markdown.isWebLinkNeverFromAMessage
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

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
    val tr = pullRequestTranslator()
    val initial = actor?.login?.firstOrNull()?.uppercaseChar()?.toString() ?: "?"
    val label = actor?.login ?: tr("Unknown author")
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
    val tr = pullRequestTranslator()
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
                title = tr("Couldn't load this ${terminology.singular}"),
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
 * Inline/block markdown renderer for PR comments, discussion replies, and guide copy with full GFM
 * table and clickable link parity. Keeps all text at >= 12.sp using theme tokens.
 */
@Composable
internal fun PullRequestMarkdownText(
    markdown: String,
    modifier: Modifier = Modifier,
    color: Color = GoatTheme.colors.foreground,
    provider: String? = null,
    changeRequestUrl: String? = null,
    onOpenUrl: ((String) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val uriHandler = LocalUriHandler.current
    val openUrl: (String) -> Unit = onOpenUrl ?: LocalForgeLinkOpener.current ?: { url ->
        if (RichContentWebLinks.isWeb(url) && !isWebLinkNeverFromAMessage(url)) {
            runCatching { uriHandler.openUri(url) }
        }
    }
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
                            modifier = Modifier
                                .fillMaxWidth()
                                .horizontalScroll(rememberScrollState())
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                        )
                    }
                }
                is MarkdownBlock.Heading -> {
                    Text(
                        text = styleInlineMarkdown(block.text, colors, provider, changeRequestUrl, openUrl),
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
                            text = styleInlineMarkdown(block.text, colors, provider, changeRequestUrl, openUrl),
                            style = MaterialTheme.typography.bodyMedium,
                            color = color,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
                is MarkdownBlock.OrderedItem -> {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text(
                            text = block.number,
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                        Text(
                            text = styleInlineMarkdown(block.text, colors, provider, changeRequestUrl, openUrl),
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
                            text = styleInlineMarkdown(block.text, colors, provider, changeRequestUrl, openUrl),
                            style = MaterialTheme.typography.bodyMedium,
                            color = colors.foregroundMuted,
                        )
                    }
                }
                is MarkdownBlock.Table -> {
                    Surface(
                        shape = RoundedCornerShape(10.dp),
                        color = colors.card,
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .horizontalScroll(rememberScrollState()),
                        ) {
                            PullRequestCommentTableRow(
                                cells = block.headers,
                                isHeader = true,
                                colors = colors,
                                provider = provider,
                                changeRequestUrl = changeRequestUrl,
                                onOpenUrl = openUrl,
                            )
                            block.rows.forEach { row ->
                                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                                PullRequestCommentTableRow(
                                    cells = row,
                                    isHeader = false,
                                    colors = colors,
                                    provider = provider,
                                    changeRequestUrl = changeRequestUrl,
                                    onOpenUrl = openUrl,
                                )
                            }
                        }
                    }
                }
                MarkdownBlock.HorizontalRule -> {
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                }
                is MarkdownBlock.Paragraph -> {
                    Text(
                        text = styleInlineMarkdown(block.text, colors, provider, changeRequestUrl, openUrl),
                        style = MaterialTheme.typography.bodyMedium,
                        color = color,
                    )
                }
            }
        }
    }
}

@Composable
private fun PullRequestCommentTableRow(
    cells: List<String>,
    isHeader: Boolean,
    colors: GoatColorTokens,
    provider: String?,
    changeRequestUrl: String?,
    onOpenUrl: (String) -> Unit,
) {
    Row(
        modifier = Modifier
            .background(if (isHeader) colors.groupedCard else Color.Transparent)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        cells.forEach { cell ->
            Text(
                text = styleInlineMarkdown(cell, colors, provider, changeRequestUrl, onOpenUrl),
                style = if (isHeader) {
                    MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold)
                } else {
                    MaterialTheme.typography.bodySmall
                },
                color = colors.foreground,
                modifier = Modifier.widthIn(min = 84.dp, max = 220.dp),
            )
        }
    }
}

private fun styleInlineMarkdown(
    text: String,
    colors: GoatColorTokens,
    provider: String?,
    changeRequestUrl: String?,
    onOpenUrl: (String) -> Unit,
): AnnotatedString {
    val spans = PullRequestMarkdownLogic.parseInline(InlineMarkScanner.strip(text), provider, changeRequestUrl)
    return buildAnnotatedString {
        spans.forEach { span ->
            when (span) {
                is PullRequestInlineSpan.Plain -> append(span.text)
                is PullRequestInlineSpan.Bold -> withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) {
                    append(span.text)
                }
                is PullRequestInlineSpan.Italic -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                    append(span.text)
                }
                is PullRequestInlineSpan.Strike -> withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) {
                    append(span.text)
                }
                is PullRequestInlineSpan.Code -> withStyle(
                    SpanStyle(
                        fontFamily = FontFamily.Monospace,
                        background = colors.groupedCard,
                    ),
                ) {
                    append(span.text)
                }
                is PullRequestInlineSpan.Link -> withLink(
                    LinkAnnotation.Clickable(
                        tag = "pr_comment_url",
                        styles = TextLinkStyles(
                            style = SpanStyle(color = colors.link, textDecoration = TextDecoration.Underline),
                        ),
                        linkInteractionListener = { onOpenUrl(span.url) },
                    ),
                ) {
                    append(span.label)
                }
            }
        }
    }
}
