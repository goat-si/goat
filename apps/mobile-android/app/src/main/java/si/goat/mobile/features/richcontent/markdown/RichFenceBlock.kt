package si.goat.mobile.features.richcontent.markdown

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.chart.NativeChartCard
import si.goat.mobile.features.richcontent.code.CodeFenceRenderer
import si.goat.mobile.features.richcontent.code.HighlightedCodeBlock
import si.goat.mobile.features.richcontent.code.codeFenceRenderer
import si.goat.mobile.features.richcontent.genui.card.GenUiCardHost
import si.goat.mobile.features.richcontent.livehtml.LiveVisualCard
import si.goat.mobile.features.richcontent.livehtml.parseLiveVisualFenceMeta
import si.goat.mobile.features.richcontent.math.NativeMathBlock
import si.goat.mobile.features.richcontent.mermaid.MermaidCodeBlock

private val MATH_BLANK_LINES = Regex("""\n\s*\n""")

/**
 * One fenced block of a reply, drawn the way RN draws it:
 * - `live-html` -> the live visual web view (`AssistantMarkdownBlocks.tsx:227-244`,
 *   `GoatBotMarkdown.tsx:86-98` passing `onFollowUp` from `RichContentScope.onVisualFollowUp`),
 * - `chart-json` -> the native chart card, with the json code block as its fallback (:198-226),
 * - `genui` / `interactive-card` -> when budgeted as a card, the native GenUI card host with a
 *   read-only code block fallback (`AssistantMarkdownBlocks.tsx:245-269`); over-budget fences stay
 *   ordinary code blocks,
 * - `mermaid` -> the diagram once the fence is complete, the plain fence while it streams
 *   (`EnrichedMarkdownText.tsx:71-75`),
 * - `math` -> when [mathRenderingEnabled] and complete, the native math block (falling back to
 *   a `math` code block for unsupported LaTeX or hostile input); while streaming or when math is
 *   off, the plain `math` code block (`codeBlockMarkdown.ts:84-91`, `EnrichedMarkdownText.tsx:76-91`),
 * - anything else -> the code block, coloured for the languages RN colours (`codeBlockMarkdown.ts`).
 * A fence is final when it closed or the message stopped streaming (`liveVisualBlocks.ts:158-166`).
 */
@Composable
fun RichFenceBlock(
    fence: RichBlock.Fence,
    streaming: Boolean,
    modifier: Modifier = Modifier,
    visualScopeId: String? = null,
    mathRenderingEnabled: Boolean = LocalRichContentScope.current?.mathRenderingEnabled ?: true,
) {
    val scope = LocalRichContentScope.current
    val isFinal = fence.closed || !streaming
    when (fence.language) {
        "live-html" -> {
            val meta = parseLiveVisualFenceMeta(fence.meta)
            val offset = fence.sourceOffset
            LiveVisualCard(
                id = if (visualScopeId != null) "$visualScopeId:live-html:$offset" else "live-html:$offset",
                html = fence.code,
                isFinal = isFinal,
                modifier = modifier,
                mode = meta.mode,
                compact = meta.compact,
                title = meta.title,
                onRequestFix = scope?.onRequestVisualFix,
                onFollowUp = scope?.onVisualFollowUp,
            )
        }
        "chart-json" -> NativeChartCard(
            rawJson = fence.code,
            isFinal = isFinal,
            modifier = modifier,
            title = parseLiveVisualFenceMeta(fence.meta).title,
            renderFallback = { code -> HighlightedCodeBlock(code = code, language = "json") },
        )
        "genui", "interactive-card" -> if (fence.budgetedGenUi) {
            GenUiCardHost(
                code = fence.code,
                isFinal = isFinal,
                modifier = modifier,
                title = parseLiveVisualFenceMeta(fence.meta).title,
                canOperateHost = scope?.canOperateHost,
                onFollowUp = scope?.onGenUiFollowUp,
                onComposerPrefill = scope?.onGenUiComposerPrefill,
                onOpenFile = scope?.onGenUiOpenFile,
                fallback = {
                    HighlightedCodeBlock(
                        code = fence.code,
                        language = fence.language.ifEmpty { null },
                        isFinal = true,
                    )
                },
            )
        } else {
            HighlightedCodeBlock(
                code = fence.code,
                language = fence.language.ifEmpty { null },
                modifier = modifier,
                isFinal = isFinal,
            )
        }
        else -> when (codeFenceRenderer(fence.language, mathRenderingEnabled)) {
            CodeFenceRenderer.Mermaid -> if (isFinal) {
                MermaidCodeBlock(code = fence.code, modifier = modifier)
            } else {
                HighlightedCodeBlock(code = fence.code, language = "mermaid", modifier = modifier, isFinal = false)
            }
            CodeFenceRenderer.Math -> if (isFinal) {
                val normalized = fence.code.replace(MATH_BLANK_LINES, "\n").trim()
                NativeMathBlock(
                    tex = normalized,
                    fallbackCode = fence.code,
                    modifier = modifier,
                    isFinal = true,
                )
            } else {
                HighlightedCodeBlock(code = fence.code, language = "math", modifier = modifier, isFinal = false)
            }
            is CodeFenceRenderer.Highlight,
            CodeFenceRenderer.Native,
            -> HighlightedCodeBlock(
                code = fence.code,
                language = fence.language.ifEmpty { null },
                modifier = modifier,
                isFinal = isFinal,
            )
        }
    }
}

/**
 * The thread feed's entry point (lane A3 hook): a fenced block from the feed's own Markdown parser, given
 * its info string (`MarkdownBlock.CodeBlock.language`), code and whether its closing fence arrived ([closed];
 * a closed fence in a streaming message is final, RN liveVisualBlocks.ts:229-235). Pass [budgetedGenUi] from a per-message
 * `budgetedGenUiFenceOffsets(markdown, streaming)` lookup (`sourceOffset in budgetedOffsets`) so GenUI
 * fences obey the 8-card / 256 KiB message budget. Use [RichFenceBlock] directly when the parser knows
 * whether the fence closed.
 */
@Composable
fun RichFeedFence(
    info: String?,
    code: String,
    streaming: Boolean,
    modifier: Modifier = Modifier,
    sourceOffset: Int = 0,
    mathRenderingEnabled: Boolean = LocalRichContentScope.current?.mathRenderingEnabled ?: true,
    budgetedGenUi: Boolean = false,
    closed: Boolean = !streaming,
) {
    RichFenceBlock(
        fence = richFeedFenceBlock(info, code, streaming, closed, sourceOffset, budgetedGenUi),
        streaming = streaming,
        modifier = modifier,
        mathRenderingEnabled = mathRenderingEnabled,
    )
}

/** The block [RichFeedFence] draws: closed when its closing fence arrived or the message stopped streaming. */
internal fun richFeedFenceBlock(
    info: String?,
    code: String,
    streaming: Boolean,
    closed: Boolean,
    sourceOffset: Int,
    budgetedGenUi: Boolean,
): RichBlock.Fence = RichBlock.Fence(
    info = info.orEmpty(),
    code = code,
    closed = closed || !streaming,
    sourceOffset = sourceOffset,
    budgetedGenUi = budgetedGenUi,
)
