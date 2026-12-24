package si.goat.mobile.features.prs.detail

import si.goat.mobile.features.prs.ui.LocalForgeLinkOpener
import androidx.compose.runtime.mutableStateOf
import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckBox
import androidx.compose.material.icons.rounded.CheckBoxOutlineBlank
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.PlayCircleOutline
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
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
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner

private val COLLAPSED_DESCRIPTION_HEIGHT = 240.dp

/**
 * Collapsible Markdown PR description with interactive task-list checkboxes, reactions footer,
 * and web attachments strip (RN `PullRequestDescription.tsx:1-190`, `PullRequestMarkdown.tsx`).
 */
@Composable
internal fun PullRequestDescriptionSection(
    markdown: String,
    provider: String?,
    changeRequestUrl: String?,
    expanded: Boolean,
    onExpandedChange: (Boolean) -> Unit,
    onTaskToggle: ((markerOffset: Int, checked: Boolean) -> Unit)?,
    onOpenUrl: (String) -> Unit,
    footer: @Composable () -> Unit,
    modifier: Modifier = Modifier,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val density = LocalDensity.current
    val collapsedPx = with(density) { COLLAPSED_DESCRIPTION_HEIGHT.roundToPx() }
    val blocks = remember(markdown) { PullRequestMarkdownLogic.parseBlocks(markdown) }
    val attachments = remember(markdown) { PullRequestMarkdownLogic.extractAttachments(markdown) }
    var measuredFullHeightPx by remember(markdown) { mutableIntStateOf(0) }
    val canCollapse = measuredFullHeightPx > collapsedPx
    val isCollapsed = canCollapse && !expanded
    var viewing by remember(markdown) { mutableStateOf<PullRequestDescriptionAttachment?>(null) }
    viewing?.let { attachment ->
        PullRequestAttachmentViewer(
            attachment = attachment,
            onDismiss = { viewing = null },
            onUnavailable = {
                viewing = null
                onOpenUrl(attachment.uri)
            },
        )
    }

    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(20.dp)) {
        Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(
                text = tr("Description"),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            if (markdown.isNotBlank()) {
                Box(modifier = Modifier.fillMaxWidth()) {
                    val containerModifier = if (isCollapsed) {
                        Modifier.fillMaxWidth().height(COLLAPSED_DESCRIPTION_HEIGHT).clipToBounds()
                    } else {
                        Modifier.fillMaxWidth()
                    }
                    Box(modifier = containerModifier) {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .onSizeChanged { size ->
                                    if (!isCollapsed || size.height > measuredFullHeightPx) {
                                        measuredFullHeightPx = size.height
                                    }
                                },
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            PullRequestMarkdownContent(
                                blocks = blocks,
                                provider = provider,
                                changeRequestUrl = changeRequestUrl,
                                onTaskToggle = onTaskToggle,
                                onOpenUrl = LocalForgeLinkOpener.current ?: onOpenUrl,
                            )
                        }
                    }
                    if (isCollapsed) {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(84.dp)
                                .align(Alignment.BottomCenter)
                                .background(
                                    Brush.verticalGradient(
                                        0f to Color.Transparent,
                                        0.55f to colors.screen.copy(alpha = 0.94f),
                                        1f to colors.screen,
                                    ),
                                ),
                        )
                    }
                }
                if (canCollapse) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 44.dp)
                            .semantics {
                                contentDescription = if (expanded) tr("Collapse description") else tr("Expand description")
                                stateDescription = if (expanded) tr("Expanded") else tr("Collapsed")
                            }
                            .clickable(role = Role.Button) { onExpandedChange(!expanded) }
                            .padding(vertical = 8.dp),
                        horizontalArrangement = Arrangement.Center,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = if (expanded) tr("Show less") else tr("Show more"),
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foreground,
                        )
                        Box(Modifier.width(4.dp))
                        Icon(
                            imageVector = if (expanded) Icons.Rounded.KeyboardArrowUp else Icons.Rounded.KeyboardArrowDown,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                }
            } else {
                Text(
                    text = tr("No description provided."),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            footer()
        }

        if (attachments.isNotEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(
                    text = tr("Attachments"),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    attachments.forEach { attachment ->
                        Surface(
                            shape = RoundedCornerShape(GoatTokens.CardRadius),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier
                                .widthIn(min = 140.dp, max = 220.dp)
                                .semantics(mergeDescendants = true) {
                                    contentDescription = tr("Open attachment ${attachment.caption}")
                                }
                                .clickable(role = Role.Button) { if (opensInApp(attachment)) viewing = attachment else onOpenUrl(attachment.uri) },
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Icon(
                                    imageVector = if (attachment.kind == PullRequestAttachmentKind.VIDEO) {
                                        Icons.Rounded.PlayCircleOutline
                                    } else {
                                        Icons.Rounded.Image
                                    },
                                    contentDescription = null,
                                    tint = colors.foregroundMuted,
                                    modifier = Modifier.size(18.dp),
                                )
                                Text(
                                    text = attachment.caption,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foreground,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PullRequestMarkdownContent(
    blocks: List<PullRequestMarkdownBlock>,
    provider: String?,
    changeRequestUrl: String?,
    onTaskToggle: ((markerOffset: Int, checked: Boolean) -> Unit)?,
    onOpenUrl: (String) -> Unit,
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    blocks.forEach { block ->
        when (block) {
            is PullRequestMarkdownBlock.Heading -> {
                val style = when {
                    block.level <= 2 -> MaterialTheme.typography.titleMedium
                    else -> MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.SemiBold)
                }
                Text(
                    text = buildInlineAnnotatedString(block.text, provider, changeRequestUrl, onOpenUrl),
                    style = style,
                    color = colors.foreground,
                )
            }
            is PullRequestMarkdownBlock.Paragraph -> {
                Text(
                    text = buildInlineAnnotatedString(block.text, provider, changeRequestUrl, onOpenUrl),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foreground,
                )
            }
            is PullRequestMarkdownBlock.TaskItem -> {
                val interactive = onTaskToggle != null
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .then(
                            if (interactive) {
                                Modifier.clickable(role = Role.Checkbox) {
                                    onTaskToggle?.invoke(block.markerOffset, !block.checked)
                                }
                            } else {
                                Modifier
                            },
                        )
                        .padding(vertical = 2.dp),
                    verticalAlignment = Alignment.Top,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Icon(
                        imageVector = if (block.checked) Icons.Rounded.CheckBox else Icons.Rounded.CheckBoxOutlineBlank,
                        contentDescription = if (block.checked) tr("Checked") else tr("Unchecked"),
                        tint = if (block.checked) colors.statusOnline else colors.foregroundMuted,
                        modifier = Modifier.padding(top = 1.dp).size(18.dp),
                    )
                    Text(
                        text = buildInlineAnnotatedString(block.text, provider, changeRequestUrl, onOpenUrl),
                        style = MaterialTheme.typography.bodyMedium,
                        color = if (block.checked) colors.foregroundMuted else colors.foreground,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
            is PullRequestMarkdownBlock.BulletItem -> {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(text = "\u2022", style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                    Text(
                        text = buildInlineAnnotatedString(block.text, provider, changeRequestUrl, onOpenUrl),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foreground,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
            is PullRequestMarkdownBlock.OrderedItem -> {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(text = block.number, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                    Text(
                        text = buildInlineAnnotatedString(block.text, provider, changeRequestUrl, onOpenUrl),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foreground,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
            is PullRequestMarkdownBlock.Blockquote -> {
                Row(modifier = Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    Box(
                        Modifier
                            .width(3.dp)
                            .heightIn(min = 20.dp)
                            .clip(RoundedCornerShape(2.dp))
                            .background(colors.border),
                    )
                    Text(
                        text = buildInlineAnnotatedString(block.text, provider, changeRequestUrl, onOpenUrl),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        modifier = Modifier.weight(1f),
                    )
                }
            }
            is PullRequestMarkdownBlock.CodeBlock -> {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = colors.groupedCard,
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
                            .padding(12.dp),
                    )
                }
            }
            is PullRequestMarkdownBlock.Table -> {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Column(
                        Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                    ) {
                        TableRowLine(
                            cells = block.headers,
                            isHeader = true,
                            provider = provider,
                            changeRequestUrl = changeRequestUrl,
                            onOpenUrl = onOpenUrl,
                        )
                        block.rows.forEach { row ->
                            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                            TableRowLine(
                                cells = row,
                                isHeader = false,
                                provider = provider,
                                changeRequestUrl = changeRequestUrl,
                                onOpenUrl = onOpenUrl,
                            )
                        }
                    }
                }
            }
            PullRequestMarkdownBlock.HorizontalRule -> {
                HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            }
        }
    }
}

@Composable
private fun TableRowLine(
    cells: List<String>,
    isHeader: Boolean,
    provider: String?,
    changeRequestUrl: String?,
    onOpenUrl: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .background(if (isHeader) colors.groupedCard else Color.Transparent)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        cells.forEach { cell ->
            Text(
                text = buildInlineAnnotatedString(cell, provider, changeRequestUrl, onOpenUrl),
                style = if (isHeader) MaterialTheme.typography.labelMedium else MaterialTheme.typography.bodySmall,
                color = colors.foreground,
                modifier = Modifier.widthIn(min = 84.dp, max = 220.dp),
                maxLines = 4,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun buildInlineAnnotatedString(
    text: String,
    provider: String?,
    changeRequestUrl: String?,
    onOpenUrl: (String) -> Unit,
): AnnotatedString {
    val colors = GoatTheme.colors
    val spans = remember(text, provider, changeRequestUrl) {
        PullRequestMarkdownLogic.parseInline(InlineMarkScanner.strip(text), provider, changeRequestUrl)
    }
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
                    append(" ${span.text} ")
                }
                is PullRequestInlineSpan.Link -> withLink(
                    LinkAnnotation.Clickable(
                        tag = "url",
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
