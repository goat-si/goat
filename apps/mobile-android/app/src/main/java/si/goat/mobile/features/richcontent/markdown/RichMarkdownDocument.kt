package si.goat.mobile.features.richcontent.markdown

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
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
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.layout.size
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.livehtml.GENUI_MESSAGE_BUDGET
import si.goat.mobile.features.richcontent.livehtml.GenUiBudget
import si.goat.mobile.features.richcontent.math.NativeMathBlock
import si.goat.mobile.features.richcontent.math.rememberInlineMathContent
import si.goat.mobile.features.richcontent.media.MarkdownImageRef
import si.goat.mobile.features.richcontent.media.RichMarkdownImage
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.open
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * A whole Markdown document drawn natively: the artifact viewer's markdown body (RN `GoatBotMarkdown`,
 * `ArtifactsBrowser.tsx:682-688`), assistant markdown (`AssistantMarkdownBlocks.tsx`), and attachment
 * previews. Fenced blocks go through [RichFenceBlock] (live-html, chart-json, mermaid, math, code),
 * `<details>` folds render via [MarkdownDetailsFold], `::artifact-template` cards render via
 * [ArtifactTemplateCard], `$$...$$` display math renders via [NativeMathBlock], and images go through
 * [RichMarkdownImage]. [visualScopeId] prefixes live visual ids like RN `visualScopeId`.
 */
@Composable
fun RichMarkdownDocument(
    markdown: String,
    modifier: Modifier = Modifier,
    streaming: Boolean = false,
    visualScopeId: String? = null,
    mathRenderingEnabled: Boolean = LocalRichContentScope.current?.mathRenderingEnabled ?: true,
    onUseArtifactTemplate: ((CodexArtifactTemplate) -> Unit)? = LocalRichContentScope.current?.onUseArtifactTemplate,
    genUiBudget: GenUiBudget = GENUI_MESSAGE_BUDGET,
) {
    val blocks = remember(markdown, streaming, genUiBudget) {
        parseRichBlocks(markdown, streaming = streaming, genUiBudget = genUiBudget)
    }
    val images = remember(blocks) { collectMarkdownImages(blocks) }
    // Every block that draws Markdown text reads the document's math setting (RN passes it to the renderer,
    // EnrichedMarkdownText.tsx:314-317), not only the display-math block (N13-101).
    CompositionLocalProvider(LocalDocumentMathRendering provides mathRenderingEnabled) {
        Column(modifier, verticalArrangement = Arrangement.spacedBy(10.dp)) {
            blocks.forEach { block ->
                RichBlockView(
                    block = block,
                    streaming = streaming,
                    visualScopeId = visualScopeId,
                    gallery = images,
                    mathRenderingEnabled = mathRenderingEnabled,
                    onUseArtifactTemplate = onUseArtifactTemplate,
                )
            }
        }
    }
}

/** The enclosing [RichMarkdownDocument]'s math setting; null outside one, where [MarkdownText] reads the scope. */
private val LocalDocumentMathRendering = staticCompositionLocalOf<Boolean?> { null }

private fun collectMarkdownImages(blocks: List<RichBlock>): List<MarkdownImageRef> = buildList {
    for (block in blocks) {
        when (block) {
            is RichBlock.Paragraph -> findInlineImages(block.text).forEach {
                add(MarkdownImageRef(it.source, it.alt, it.title))
            }
            is RichBlock.Details -> addAll(collectMarkdownImages(block.children))
            else -> Unit
        }
    }
}

@Composable
private fun RichBlockView(
    block: RichBlock,
    streaming: Boolean,
    visualScopeId: String?,
    gallery: List<MarkdownImageRef>,
    mathRenderingEnabled: Boolean,
    onUseArtifactTemplate: ((CodexArtifactTemplate) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val body = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground)
    when (block) {
        is RichBlock.Heading -> {
            val headingSize = HEADING_SIZES.getOrElse(block.level - 1) { 15.sp }
            MarkdownText(
                block.text,
                body.copy(
                    fontSize = headingSize,
                    lineHeight = (headingSize.value * 1.32f).sp,
                    fontWeight = FontWeight.Bold,
                    letterSpacing = if (block.level <= 2) (-0.3).sp else TextStyle.Default.letterSpacing,
                ),
            )
        }
        is RichBlock.Paragraph -> ParagraphView(block.text, body, gallery)
        is RichBlock.ListBlock -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            block.items.forEachIndexed { index, item ->
                Row {
                    Text(
                        text = if (block.ordered) "${block.start + index}." else "\u2022",
                        style = body.copy(color = colors.foregroundMuted),
                        modifier = Modifier.widthIn(min = 22.dp),
                    )
                    MarkdownText(item, body, Modifier.weight(1f))
                }
            }
        }
        is RichBlock.Quote -> Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min)) {
            Box(Modifier.width(3.dp).fillMaxHeight().background(colors.border, RoundedCornerShape(2.dp)))
            MarkdownText(block.text, body.copy(color = colors.foregroundMuted), Modifier.padding(start = 10.dp))
        }
        is RichBlock.Rule -> HorizontalDivider(color = colors.divider, thickness = GoatTokens.BorderWidth)
        is RichBlock.Table -> TableView(block, body)
        is RichBlock.MathDisplay -> if (mathRenderingEnabled) {
            NativeMathBlock(tex = block.tex, fallbackCode = block.tex)
        } else {
            MarkdownText(block.rawSource, body)
        }
        is RichBlock.Details -> MarkdownDetailsFold(
            summary = block.summary,
            initiallyOpen = block.open,
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                block.children.forEach { child ->
                    RichBlockView(
                        block = child,
                        streaming = streaming,
                        visualScopeId = visualScopeId,
                        gallery = gallery,
                        mathRenderingEnabled = mathRenderingEnabled,
                        onUseArtifactTemplate = onUseArtifactTemplate,
                    )
                }
            }
        }
        is RichBlock.ArtifactTemplate -> ArtifactTemplateCard(
            template = block.template,
            onUse = onUseArtifactTemplate,
        )
        is RichBlock.Fence -> RichFenceBlock(
            fence = block,
            streaming = streaming,
            visualScopeId = visualScopeId,
            mathRenderingEnabled = mathRenderingEnabled,
        )
    }
}

private val HEADING_SIZES = listOf(24.sp, 20.sp, 17.sp, 16.sp, 15.sp, 15.sp)

@Composable
private fun ParagraphView(text: String, style: TextStyle, gallery: List<MarkdownImageRef>) {
    val images = remember(text) { findInlineImages(text) }
    if (images.isEmpty()) {
        MarkdownText(text, style)
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        var cursor = 0
        images.forEach { image ->
            val before = text.substring(cursor, image.range.first).trim()
            if (before.isNotEmpty()) MarkdownText(before, style)
            RichMarkdownImage(MarkdownImageRef(image.source, image.alt, image.title), gallery = gallery)
            cursor = image.range.last + 1
        }
        val after = text.substring(cursor).trim()
        if (after.isNotEmpty()) MarkdownText(after, style)
    }
}

@Composable
private fun TableView(table: RichBlock.Table, style: TextStyle) {
    val colors = GoatTheme.colors
    val columns = maxOf(table.header.size, table.rows.maxOfOrNull { it.size } ?: 0)
    Box(
        Modifier
            .border(GoatTokens.BorderWidth, colors.border, RoundedCornerShape(10.dp))
            .horizontalScroll(rememberScrollState()),
    ) {
        Column {
            listOf(table.header).plus(table.rows).forEachIndexed { rowIndex, row ->
                Row(Modifier.background(if (rowIndex == 0) colors.groupedCard else colors.card)) {
                    (0 until columns).forEach { column ->
                        MarkdownText(
                            row.getOrElse(column) { "" },
                            style.copy(fontWeight = if (rowIndex == 0) FontWeight.SemiBold else style.fontWeight),
                            Modifier.widthIn(min = 96.dp, max = 240.dp).padding(horizontal = 10.dp, vertical = 8.dp),
                        )
                    }
                }
                if (rowIndex < table.rows.size) HorizontalDivider(color = colors.divider, thickness = GoatTokens.BorderWidth)
            }
        }
    }
}

/**
 * Inline Markdown with clickable links: web links open the browser, app links open their route,
 * and workspace file links open [si.goat.mobile.navigation.GoatRoute.ThreadFile] only when
 * `navigator.canOpen(GoatRouteName.ThreadFile)` and the enclosing [RichContentScope] has a thread.
 */
@Composable
internal fun MarkdownText(text: String, style: TextStyle, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val navigator = LocalGoatNavigator.current
    val scope = LocalRichContentScope.current
    val allowFileLinks = canOpenMarkdownFileLinks(navigator, scope)
    val mathEnabled = LocalDocumentMathRendering.current ?: scope?.mathRenderingEnabled ?: true
    var unavailableThread by remember { mutableStateOf<ThreadLinkTarget?>(null) }
    val annotated = remember(text, colors, allowFileLinks, navigator, scope, mathEnabled) {
        val parsed = inlineMarkdown(
            text = text,
            colors = InlineMarkdownColors(colors.link, colors.foreground, colors.groupedCard),
            allowFileLinks = allowFileLinks,
            canOpenAppLink = navigator::canOpenLink,
            canOpenThreadLink = { threadId -> navigator.canOpenThreadLink(threadId, scope?.environmentId) },
            mathEnabled = mathEnabled,
        )
        withClickableLinks(parsed) { href ->
            openMarkdownLink(context, navigator, scope, href) { target -> unavailableThread = target }
        }
    }
    val formulas = remember(annotated) {
        annotated.getStringAnnotations(INLINE_MATH_TAG, 0, annotated.length).map { it.item }
    }
    val inlineMath = rememberInlineMathContent(formulas, style.fontSize, colors.foreground)
    val threadChipLabels = remember(annotated) {
        annotated.getStringAnnotations(THREAD_CHIP_TAG, 0, annotated.length).map { it.item }.distinct()
    }
    val inlineContent = remember(inlineMath, threadChipLabels, colors) {
        if (threadChipLabels.isEmpty()) {
            inlineMath
        } else {
            inlineMath + threadChipLabels.associate { label ->
                val clipped = if (label.length > 28) label.take(27) + "…" else label
                val widthEm = (clipped.length * 0.62f + 2.4f).coerceIn(4.2f, 19.5f).em
                (THREAD_CHIP_ID_PREFIX + label) to InlineTextContent(
                    placeholder = Placeholder(
                        width = widthEm,
                        height = 1.45.em,
                        placeholderVerticalAlign = PlaceholderVerticalAlign.TextCenter,
                    ),
                ) {
                    Surface(
                        shape = RoundedCornerShape(6.dp),
                        color = colors.groupedCard,
                        border = androidx.compose.foundation.BorderStroke(GoatTokens.BorderWidth, colors.border),
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Forum,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(12.dp),
                            )
                            Text(
                                text = clipped,
                                style = MaterialTheme.typography.labelMedium,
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
    SelectionContainer(modifier) { Text(annotated, style = style, inlineContent = inlineContent) }
    unavailableThread?.let { target ->
        // RN onMarkdownLinkPress (useThreadFeedMarkdown.tsx:183-189): a link that resolves to no single thread opens nothing.
        AlertDialog(
            onDismissRequest = { unavailableThread = null },
            title = { Text(stringResource(R.string.rich_thread_link_unavailable_title)) },
            text = {
                Text(
                    stringResource(
                        if (target == ThreadLinkTarget.Ambiguous) R.string.rich_thread_link_ambiguous else R.string.rich_thread_link_unplaced,
                    ),
                )
            },
            confirmButton = {
                TextButton(onClick = { unavailableThread = null }) { Text(stringResource(R.string.action_ok)) }
            },
        )
    }
}

internal fun canOpenMarkdownFileLinks(navigator: GoatNavigator, scope: RichContentScope?): Boolean =
    navigator.canOpen(GoatRouteName.ThreadFile) &&
        scope != null &&
        scope.environmentId.isNotBlank() &&
        !scope.threadId.isNullOrBlank()

private fun withClickableLinks(text: AnnotatedString, onClick: (String) -> Unit): AnnotatedString {
    val links = text.getStringAnnotations(LINK_TAG, 0, text.length)
    if (links.isEmpty()) return text
    return AnnotatedString.Builder().apply {
        var cursor = 0
        links.forEach { link ->
            append(text.subSequence(cursor, link.start))
            withLink(LinkAnnotation.Clickable(link.item) { onClick(link.item) }) {
                append(text.subSequence(link.start, link.end))
            }
            cursor = link.end
        }
        append(text.subSequence(cursor, text.length))
    }.toAnnotatedString()
}

private fun openMarkdownLink(
    context: android.content.Context,
    navigator: GoatNavigator,
    scope: RichContentScope?,
    href: String,
    onThreadUnavailable: (ThreadLinkTarget) -> Unit,
) {
    if (href.startsWith("http://", ignoreCase = true) || href.startsWith("https://", ignoreCase = true)) {
        runCatching {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(href)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }
        return
    }
    openInAppMarkdownLink(navigator, scope, href, onThreadUnavailable)
}

/**
 * Opens a link that stays in the app. A thread link resolves as RN's `resolveMobileThreadLink` does against the
 * threads the phone holds ([resolveThreadLink]) and selects that thread, or reports an ambiguous or unplaced target
 * to [onThreadUnavailable] and opens nothing (N10-201). An app link opens its route, a workspace file link the file
 * viewer. False when nothing here opened.
 */
internal fun openInAppMarkdownLink(
    navigator: GoatNavigator,
    scope: RichContentScope?,
    href: String,
    onThreadUnavailable: (ThreadLinkTarget) -> Unit,
): Boolean {
    val threadId = parseThreadLinkHref(href)
    if (threadId != null) {
        if (scope == null || !navigator.canOpenThreadLink(threadId, scope.environmentId)) return false
        val target = resolveThreadLink(
            environmentId = scope.environmentId,
            threadId = threadId,
            contextThreadId = scope.threadId,
            refs = scope.host.heldThreadRefs(),
            placeTurnThread = scope.placeTurnThread,
        )
        if (target !is ThreadLinkTarget.Thread) {
            onThreadUnavailable(target)
            return false
        }
        return navigator.selectDetail(threadLinkRoute(target.ref.threadId, target.ref.environmentId))
    }
    val appLink = GoatDeepLink.parse(href)
    if (appLink != null) {
        return navigator.canOpenLink(appLink) && navigator.open(appLink)
    }
    if (canOpenMarkdownFileLinks(navigator, scope)) {
        val route = resolveMarkdownFileLinkRoute(
            href = href,
            environmentId = scope?.environmentId,
            threadId = scope?.threadId,
        )
        if (route != null) {
            return navigator.navigate(route)
        }
    }
    return false
}
