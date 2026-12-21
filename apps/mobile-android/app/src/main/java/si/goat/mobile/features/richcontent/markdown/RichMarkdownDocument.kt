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
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import kotlinx.coroutines.delay
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.Constraints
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
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * True when an ancestor (such as [RichMarkdownDocument] or [si.goat.mobile.features.threads.detail.ThreadAssistantReader])
 * already owns a [SelectionContainer], preventing per-paragraph / per-cell nested SelectionContainer explosion.
 */
internal val LocalInsideSelectionContainer = staticCompositionLocalOf { false }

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
    val streamingParser = remember(visualScopeId, genUiBudget) {
        StreamingRichMarkdownParser(initialBudget = genUiBudget)
    }
    DisposableEffect(streamingParser) {
        onDispose { streamingParser.close() }
    }
    val document = if (streaming) {
        var throttledDoc by remember(streamingParser) { mutableStateOf(streamingParser.updateThrottled(markdown)) }
        val immediateDoc = remember(markdown, streamingParser) {
            streamingParser.updateThrottled(markdown).also { throttledDoc = it }
        }
        LaunchedEffect(markdown, streamingParser) {
            if (streamingParser.hasPendingProjection) {
                delay(StreamingRichMarkdownParser.STREAMING_REPROJECT_THROTTLE_MS)
                throttledDoc = streamingParser.flushPending()
            }
        }
        if (streamingParser.hasPendingProjection) throttledDoc else immediateDoc
    } else {
        remember(markdown, genUiBudget) { RichMarkdownBlockCache.getOrParse(markdown, genUiBudget) }
    }
    val blocks = document.blocks
    val images = document.images
    val alreadySelectable = LocalInsideSelectionContainer.current
    // Every block that draws Markdown text reads the document's math setting (RN passes it to the renderer,
    // EnrichedMarkdownText.tsx:314-317), not only the display-math block (N13-101).
    val renderBlocks: @Composable (Modifier) -> Unit = { contentModifier ->
        Column(contentModifier, verticalArrangement = Arrangement.spacedBy(10.dp)) {
            blocks.forEach { block ->
                key(block.sourceOffset, block::class) {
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
    CompositionLocalProvider(
        LocalDocumentMathRendering provides mathRenderingEnabled,
        LocalInsideSelectionContainer provides true,
    ) {
        if (alreadySelectable) {
            renderBlocks(modifier)
        } else {
            SelectionContainer(modifier) {
                renderBlocks(Modifier)
            }
        }
    }
}

/** The enclosing [RichMarkdownDocument]'s math setting; null outside one, where [MarkdownText] reads the scope. */
private val LocalDocumentMathRendering = staticCompositionLocalOf<Boolean?> { null }

internal fun collectMarkdownImages(blocks: List<RichBlock>): List<MarkdownImageRef> = buildList {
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
    if (columns == 0) return
    val allRows = remember(table.header, table.rows) { listOf(table.header) + table.rows }
    val rowCount = allRows.size
    val shape = RoundedCornerShape(10.dp)
    Box(
        Modifier
            .clip(shape)
            .border(GoatTokens.BorderWidth, colors.border, shape)
            .horizontalScroll(rememberScrollState()),
    ) {
        Layout(
            content = {
                // 1. Row background surfaces (indices 0 until rowCount)
                for (rowIndex in 0 until rowCount) {
                    Box(Modifier.background(if (rowIndex == 0) colors.groupedCard else colors.card))
                }
                // 2. Row horizontal dividers (indices rowCount until 2 * rowCount - 1)
                for (rowIndex in 0 until (rowCount - 1)) {
                    Box(Modifier.background(colors.divider))
                }
                // 3. Synchronized table cells in row-major order
                allRows.forEachIndexed { rowIndex, row ->
                    for (column in 0 until columns) {
                        val alignment = table.alignments.getOrElse(column) { TableColumnAlignment.START }
                        val textAlign = when (alignment) {
                            TableColumnAlignment.START -> TextAlign.Start
                            TableColumnAlignment.CENTER -> TextAlign.Center
                            TableColumnAlignment.END -> TextAlign.End
                        }
                        val cellAlignment = when (alignment) {
                            TableColumnAlignment.START -> Alignment.CenterStart
                            TableColumnAlignment.CENTER -> Alignment.Center
                            TableColumnAlignment.END -> Alignment.CenterEnd
                        }
                        Box(
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                            contentAlignment = cellAlignment,
                        ) {
                            MarkdownText(
                                text = row.getOrElse(column) { "" },
                                style = style.copy(
                                    fontWeight = if (rowIndex == 0) FontWeight.SemiBold else style.fontWeight,
                                    textAlign = textAlign,
                                ),
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }
            },
        ) { measurables, _ ->
            val minColPx = 96.dp.roundToPx()
            val maxColPx = 240.dp.roundToPx()
            val dividerPx = GoatTokens.BorderWidth.roundToPx().coerceAtLeast(1)
            val dividerOffset = rowCount
            val cellOffset = rowCount + (rowCount - 1).coerceAtLeast(0)

            val colWidths = IntArray(columns) { col ->
                var maxWidth = minColPx
                for (rowIndex in 0 until rowCount) {
                    val intrinsic = measurables[cellOffset + rowIndex * columns + col]
                        .maxIntrinsicWidth(Int.MAX_VALUE)
                    if (intrinsic > maxWidth) maxWidth = intrinsic
                }
                maxWidth.coerceIn(minColPx, maxColPx)
            }

            val totalWidth = colWidths.sum()
            val cellPlaceables = Array(rowCount) { rowIndex ->
                Array(columns) { col ->
                    measurables[cellOffset + rowIndex * columns + col].measure(
                        Constraints(
                            minWidth = colWidths[col],
                            maxWidth = colWidths[col],
                            minHeight = 0,
                            maxHeight = Constraints.Infinity,
                        ),
                    )
                }
            }
            val rowHeights = IntArray(rowCount) { rowIndex ->
                cellPlaceables[rowIndex].maxOfOrNull { it.height } ?: 0
            }
            val bgPlaceables = Array(rowCount) { rowIndex ->
                measurables[rowIndex].measure(Constraints.fixed(totalWidth, rowHeights[rowIndex]))
            }
            val dividerPlaceables = Array((rowCount - 1).coerceAtLeast(0)) { idx ->
                measurables[dividerOffset + idx].measure(Constraints.fixed(totalWidth, dividerPx))
            }
            val totalHeight = rowHeights.sum() + dividerPlaceables.size * dividerPx

            layout(totalWidth, totalHeight) {
                var y = 0
                for (rowIndex in 0 until rowCount) {
                    val rowHeight = rowHeights[rowIndex]
                    bgPlaceables[rowIndex].placeRelative(0, y)
                    var x = 0
                    for (col in 0 until columns) {
                        val cell = cellPlaceables[rowIndex][col]
                        val cellY = y + ((rowHeight - cell.height) / 2).coerceAtLeast(0)
                        cell.placeRelative(x, cellY)
                        x += colWidths[col]
                    }
                    y += rowHeight
                    if (rowIndex < dividerPlaceables.size) {
                        dividerPlaceables[rowIndex].placeRelative(0, y)
                        y += dividerPx
                    }
                }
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
                val weightedEm = clipped.sumOf { ch -> if (isCjkOrHangulChar(ch)) 1.05 else 0.62 }.toFloat()
                val widthEm = (weightedEm + 2.6f).coerceIn(4.2f, 22.0f).em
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
    if (LocalInsideSelectionContainer.current) {
        Text(annotated, style = style, inlineContent = inlineContent, modifier = modifier)
    } else {
        SelectionContainer(modifier) { Text(annotated, style = style, inlineContent = inlineContent) }
    }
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
