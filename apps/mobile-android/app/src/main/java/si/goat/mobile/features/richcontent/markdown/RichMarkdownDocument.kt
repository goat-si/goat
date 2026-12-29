package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.withContext
import si.goat.mobile.designsystem.theme.GoatTextAppearance
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.LocalGoatTextAppearance
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.livehtml.GENUI_MESSAGE_BUDGET
import si.goat.mobile.features.richcontent.livehtml.GenUiBudget
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.richcontent.marks.paragraphParts
import si.goat.mobile.features.richcontent.math.NativeMathBlock
import si.goat.mobile.features.richcontent.media.MarkdownImageRef
import si.goat.mobile.features.richcontent.media.MarkdownParagraphSegment
import si.goat.mobile.features.richcontent.media.RichMarkdownImage
import si.goat.mobile.features.richcontent.media.ThreadInlineMarkdownVideoCard
import si.goat.mobile.features.richcontent.media.isMarkdownVideoSource
import si.goat.mobile.features.richcontent.selection.MessageSelectionContainer
import si.goat.mobile.features.richcontent.selection.SelectionBlock
import si.goat.mobile.navigation.open

/**
 * True when an ancestor (such as [RichMarkdownDocument] or [si.goat.mobile.features.threads.detail.ThreadAssistantReader])
 * already owns a [MessageSelectionContainer], preventing per-paragraph / per-cell nested SelectionContainer explosion.
 */
internal val LocalInsideSelectionContainer = staticCompositionLocalOf { false }

/** Single-concurrency off-Main worker for streaming Markdown parsing. */
@OptIn(ExperimentalCoroutinesApi::class)
internal val DefaultStreamingMarkdownDispatcher: CoroutineDispatcher = Dispatchers.Default.limitedParallelism(1)

/** Dispatcher for streaming Markdown sanitization & parsing; defaults to single-concurrency background worker. */
internal val LocalStreamingMarkdownDispatcher = staticCompositionLocalOf<CoroutineDispatcher> {
    DefaultStreamingMarkdownDispatcher
}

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
    val parseDispatcher = LocalStreamingMarkdownDispatcher.current
    val streamingParser = remember(visualScopeId, genUiBudget) {
        StreamingRichMarkdownParser(initialBudget = genUiBudget)
    }
    DisposableEffect(streamingParser) {
        onDispose { streamingParser.close() }
    }
    val document = if (streaming) {
        val latestMarkdown by rememberUpdatedState(markdown)
        var rendered by remember(streamingParser) {
            mutableStateOf(
                if (markdown.isEmpty()) "" to ParsedRichDocument(emptyList(), emptyList())
                else markdown to streamingParser.updateWithLiveScan(markdown),
            )
        }
        LaunchedEffect(streamingParser, parseDispatcher) {
            snapshotFlow { latestMarkdown }.conflate().collect { incoming ->
                if (rendered.first == incoming) return@collect
                val waitMs = streamingParser.throttleRemainingMs(incoming)
                if (waitMs > 0L) delay(waitMs)
                val target = latestMarkdown
                if (rendered.first == target) return@collect
                val parsed = withContext(parseDispatcher) { streamingParser.updateWithLiveScan(target) }
                rendered = target to parsed
            }
        }
        rendered.second
    } else {
        remember(markdown, genUiBudget) { RichMarkdownBlockCache.getOrParse(markdown, genUiBudget) }
    }
    RichMarkdownDocumentContent(
        document = document,
        modifier = modifier,
        streaming = streaming,
        visualScopeId = visualScopeId,
        mathRenderingEnabled = mathRenderingEnabled,
        onUseArtifactTemplate = onUseArtifactTemplate,
    )
}

@Composable
internal fun RichMarkdownDocumentContent(
    document: ParsedRichDocument,
    modifier: Modifier = Modifier,
    streaming: Boolean = false,
    visualScopeId: String? = null,
    mathRenderingEnabled: Boolean = LocalRichContentScope.current?.mathRenderingEnabled ?: true,
    onUseArtifactTemplate: ((CodexArtifactTemplate) -> Unit)? = LocalRichContentScope.current?.onUseArtifactTemplate,
) {
    val blocks = document.blocks
    val images = document.images
    val alreadySelectable = LocalInsideSelectionContainer.current
    // Every block that draws Markdown text reads the document's math setting (RN passes it to the renderer,
    // EnrichedMarkdownText.tsx:314-317), not only the display-math block (N13-101).
    val body = MaterialTheme.typography.bodyLarge.copy(color = GoatTheme.colors.foreground)
    val env = remember(body, streaming, visualScopeId, images, mathRenderingEnabled, onUseArtifactTemplate) {
        RichBlockEnv(
            body = body,
            streaming = streaming,
            visualScopeId = visualScopeId,
            gallery = images,
            mathRenderingEnabled = mathRenderingEnabled,
            onUseArtifactTemplate = onUseArtifactTemplate,
        )
    }
    val renderBlocks: @Composable (Modifier) -> Unit = { contentModifier ->
        Column(contentModifier, verticalArrangement = Arrangement.spacedBy(10.dp)) {
            RichBlockChildren(blocks, env)
        }
    }
    CompositionLocalProvider(
        LocalDocumentMathRendering provides mathRenderingEnabled,
        LocalInsideSelectionContainer provides true,
    ) {
        if (alreadySelectable) {
            renderBlocks(modifier)
        } else {
            // A reply that is still written is not quoted, as its menu has it.
            MessageSelectionContainer(modifier, canQuote = !streaming) {
                renderBlocks(Modifier)
            }
        }
    }
}

internal fun collectMarkdownImages(blocks: List<RichBlock>): List<MarkdownImageRef> = buildList {
    for (block in blocks) {
        when (block) {
            is RichBlock.Paragraph -> findInlineImages(block.text)
                .filterNot { isMarkdownVideoSource(it.source) }
                .forEach { add(MarkdownImageRef(it.source, it.alt, it.title)) }
            is RichBlock.Details -> addAll(collectMarkdownImages(block.children))
            is RichBlock.Quote -> addAll(collectMarkdownImages(block.children))
            is RichBlock.ListBlock -> block.items.forEach { addAll(collectMarkdownImages(it.blocks)) }
            else -> Unit
        }
    }
}

/** What every block of one document shares, however deep it sits. [body] is the text style of the surrounding block. */
@Immutable
internal data class RichBlockEnv(
    val body: TextStyle,
    val streaming: Boolean,
    val visualScopeId: String?,
    val gallery: List<MarkdownImageRef>,
    val mathRenderingEnabled: Boolean,
    val onUseArtifactTemplate: ((CodexArtifactTemplate) -> Unit)?,
    val listDepth: Int = 0,
    /** The marker of the list item that starts with this block. */
    val marker: String? = null,
) {
    val selectionBlock: SelectionBlock get() = marker?.let(SelectionBlock::ListItem) ?: SelectionBlock.Paragraph
}

@Composable
internal fun RichBlockView(block: RichBlock, env: RichBlockEnv) {
    val body = env.body
    when (block) {
        is RichBlock.Heading -> {
            val headingSize = markdownHeadingSize(block.level, body.fontSize.value, LocalGoatTextAppearance.current)
            MarkdownText(
                block.text,
                body.copy(
                    fontSize = headingSize,
                    lineHeight = (headingSize.value * 1.32f).sp,
                    fontWeight = FontWeight.Bold,
                    letterSpacing = if (block.level <= 2) (-0.3).sp else TextStyle.Default.letterSpacing,
                ),
                inline = block.inline,
                block = env.selectionBlock,
            )
        }
        is RichBlock.Paragraph -> ParagraphView(block, body, env.gallery, env.selectionBlock)
        is RichBlock.ListBlock -> RichListView(block, env)
        is RichBlock.Quote -> RichQuoteView(block, env)
        is RichBlock.Rule -> HorizontalDivider(color = GoatTheme.colors.divider, thickness = GoatTokens.BorderWidth)
        is RichBlock.Table -> RichTableView(block, body)
        is RichBlock.MathDisplay -> if (env.mathRenderingEnabled) {
            NativeMathBlock(tex = block.tex, fallbackCode = block.tex)
        } else {
            MarkdownText(block.rawSource, body)
        }
        is RichBlock.Details -> MarkdownDetailsFold(
            summary = block.summary,
            initiallyOpen = block.open,
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                RichBlockChildren(block.children, env)
            }
        }
        is RichBlock.ArtifactTemplate -> ArtifactTemplateCard(
            template = block.template,
            onUse = env.onUseArtifactTemplate,
        )
        is RichBlock.Fence -> RichFenceBlock(
            fence = block,
            streaming = env.streaming,
            visualScopeId = env.visualScopeId,
            mathRenderingEnabled = env.mathRenderingEnabled,
        )
    }
}

private val HEADING_SIZES = listOf(24.sp, 20.sp, 17.sp, 16.sp, 15.sp, 15.sp)

/** Headings follow the text size, and levels 1 to 4 stay one step apart and above prose of [bodySp], also at the 12 sp floor. */
private fun markdownHeadingSize(level: Int, bodySp: Float, appearance: GoatTextAppearance): TextUnit {
    val scaled = appearance.text(TextStyle(fontSize = HEADING_SIZES[(level - 1).coerceIn(HEADING_SIZES.indices)])).fontSize.value
    return maxOf(scaled, bodySp + (5 - level).coerceAtLeast(0)).sp
}

@Composable
private fun ParagraphView(block: RichBlock.Paragraph, style: TextStyle, gallery: List<MarkdownImageRef>, selectionBlock: SelectionBlock) {
    val scope = LocalRichContentScope.current
    val parts = remember(block.text, block.inline) { paragraphParts(block.text, block.inline) }
    if (parts.size == 1 && parts[0].segment is MarkdownParagraphSegment.Text) {
        MarkdownText(block.text, style, inline = block.inline, block = selectionBlock)
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        parts.forEachIndexed { index, (segment, inline) ->
            when (segment) {
                is MarkdownParagraphSegment.Text -> MarkdownText(segment.text, style, inline = inline, block = if (index == 0) selectionBlock else SelectionBlock.Paragraph)
                is MarkdownParagraphSegment.Image -> RichMarkdownImage(segment.ref, gallery = gallery)
                is MarkdownParagraphSegment.Video -> ThreadInlineMarkdownVideoCard(
                    source = segment.source,
                    label = segment.label,
                    mimeType = segment.mimeType,
                    scope = scope,
                )
            }
        }
    }
}

/**
 * The parts of [inline] between its images, one per text segment and null at the media segments. Null when they do not
 * line up (an HTML video or an image inside a longer construct), where each text is read from its own source.
 */
internal fun splitInlineAtMedia(inline: RustRichMarkdownText, segments: List<MarkdownParagraphSegment>): List<RustRichMarkdownText?>? {
    val parts = mutableListOf<RustRichMarkdownText?>()
    var runs = mutableListOf<RustRichMarkdownInlineRun>()
    fun isBlank(run: RustRichMarkdownInlineRun): Boolean = when (run.kind) {
        RustRichMarkdownRunKind.SOFT_BREAK, RustRichMarkdownRunKind.HARD_BREAK -> true
        RustRichMarkdownRunKind.TEXT -> inline.text.substring(run.displayUtf16Start, run.displayUtf16End).isBlank()
        else -> false
    }
    fun flush() {
        val shown = runs.dropWhile(::isBlank).dropLastWhile(::isBlank)
        if (shown.isNotEmpty()) parts += inline.copy(runs = shown)
        runs = mutableListOf()
    }
    for (run in inline.runs) {
        if (run.kind == RustRichMarkdownRunKind.IMAGE) {
            flush()
            parts += null
        } else {
            runs += run
        }
    }
    flush()
    val linesUp = parts.size == segments.size &&
        parts.indices.all { (parts[it] != null) == (segments[it] is MarkdownParagraphSegment.Text) }
    return parts.takeIf { linesUp }
}
