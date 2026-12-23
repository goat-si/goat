package si.goat.mobile.features.richcontent.markdown

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import si.goat.mobile.features.artifacts.SavableVisualCard
import si.goat.mobile.features.artifacts.SavableVisualKind
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.Wave2RichFenceRoute
import si.goat.mobile.features.richcontent.chart.NativeChartCard
import si.goat.mobile.features.richcontent.code.CodeFenceRenderer
import si.goat.mobile.features.richcontent.code.HighlightedCodeBlock
import si.goat.mobile.features.richcontent.code.codeFenceRenderer
import si.goat.mobile.features.richcontent.genui.card.GenUiCardHost
import si.goat.mobile.features.richcontent.livehtml.LiveVisualCard
import si.goat.mobile.features.richcontent.livehtml.LiveVisualFenceMeta
import si.goat.mobile.features.richcontent.livehtml.ProvideViewportWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.parseFenceMetaLinear
import si.goat.mobile.features.richcontent.livehtml.parseLiveVisualFenceMeta
import si.goat.mobile.features.richcontent.math.NativeMathBlock
import si.goat.mobile.features.richcontent.mermaid.MermaidCodeBlock

private val MATH_BLANK_LINES = Regex("""\n\s*\n""")

/**
 * Resolves the canonical renderer route and parsed fence metadata via Rust Wave-2
 * `rich_route_fence_json` when bound, with an exact local fallback when unbound.
 */
internal fun resolveRichFenceRouteAndMeta(
    fence: RichBlock.Fence,
    isFinal: Boolean,
    mathRenderingEnabled: Boolean,
): Pair<Wave2RichFenceRoute, LiveVisualFenceMeta> {
    RustWave2RichContentAdapter.routeFenceOrNull(
        info = fence.info.ifEmpty { null },
        isClosed = isFinal,
        mathEnabled = mathRenderingEnabled,
        genUiBudgeted = fence.budgetedGenUi,
    )?.let { routed ->
        val mergedMeta = routed.meta.copy(
            compact = routed.meta.compact || parseFenceMetaLinear(fence.meta).compact,
        )
        return routed.route to mergedMeta
    }
    val meta = parseLiveVisualFenceMeta(fence.meta)
    val route = when (fence.language) {
        "live-html" -> Wave2RichFenceRoute.LIVE_HTML
        "chart-json" -> Wave2RichFenceRoute.CHART
        "genui", "interactive-card" -> if (fence.budgetedGenUi) Wave2RichFenceRoute.GEN_UI else Wave2RichFenceRoute.CODE
        else -> when (codeFenceRenderer(fence.language, mathRenderingEnabled)) {
            CodeFenceRenderer.Mermaid -> if (isFinal) Wave2RichFenceRoute.MERMAID else Wave2RichFenceRoute.CODE
            CodeFenceRenderer.Math -> if (isFinal) Wave2RichFenceRoute.MATH else Wave2RichFenceRoute.CODE
            is CodeFenceRenderer.Highlight,
            CodeFenceRenderer.Native,
            -> Wave2RichFenceRoute.CODE
        }
    }
    return route to meta
}

/**
 * One fenced block of a reply, routed via [resolveRichFenceRouteAndMeta] (`rich_route_fence_json`).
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
    val (route, meta) = resolveRichFenceRouteAndMeta(fence, isFinal, mathRenderingEnabled)
    when (route) {
        Wave2RichFenceRoute.LIVE_HTML -> ProvideViewportWidgetVisibility(modifier = modifier) {
            SavableVisualCard(SavableVisualKind.HTML, source = fence.code, title = meta.title, isFinal = isFinal) {
                LiveVisualCard(
                    id = if (visualScopeId != null) "$visualScopeId:live-html:${fence.sourceOffset}" else "live-html:${fence.sourceOffset}",
                    html = fence.code,
                    isFinal = isFinal,
                    modifier = Modifier,
                    mode = meta.mode,
                    compact = meta.compact,
                    title = meta.title,
                    onRequestFix = scope?.onRequestVisualFix,
                    onFollowUp = scope?.onVisualFollowUp,
                )
            }
        }
        Wave2RichFenceRoute.CHART -> SavableVisualCard(SavableVisualKind.CHART, fence.code, meta.title, isFinal, modifier) {
            NativeChartCard(
                rawJson = fence.code,
                isFinal = isFinal,
                title = meta.title,
                renderFallback = { code -> HighlightedCodeBlock(code = code, language = "json") },
            )
        }
        Wave2RichFenceRoute.GEN_UI -> GenUiCardHost(
            code = fence.code,
            isFinal = isFinal,
            modifier = modifier,
            title = meta.title,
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
        Wave2RichFenceRoute.MERMAID -> MermaidCodeBlock(code = fence.code, modifier = modifier)
        Wave2RichFenceRoute.MATH -> NativeMathBlock(
            tex = fence.code.replace(MATH_BLANK_LINES, "\n").trim(),
            fallbackCode = fence.code,
            modifier = modifier,
            isFinal = true,
        )
        Wave2RichFenceRoute.DIFF,
        Wave2RichFenceRoute.CODE,
        -> HighlightedCodeBlock(
            code = fence.code,
            language = fence.language.ifEmpty { null },
            modifier = modifier,
            isFinal = isFinal,
        )
    }
}

/**
 * The thread feed's entry point (lane A3 hook): a fenced block from the feed's own Markdown parser.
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
