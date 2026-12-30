package si.goat.mobile.features.richcontent

import java.nio.charset.CharacterCodingException
import si.goat.mobile.core.ffi.Wave2DirectRichAndMediaUniFfi
import si.goat.mobile.features.richcontent.chart.CHART_COLOR_TOKENS
import si.goat.mobile.features.richcontent.chart.ChartJsonParseResult
import si.goat.mobile.features.richcontent.chart.ChartJsonType
import si.goat.mobile.features.richcontent.chart.ChartOrientation
import si.goat.mobile.features.richcontent.chart.NormalizedChartPoint
import si.goat.mobile.features.richcontent.chart.NormalizedChartSeries
import si.goat.mobile.features.richcontent.chart.NormalizedChartSpec
import si.goat.mobile.features.richcontent.genui.GenUiJsonValue
import si.goat.mobile.features.richcontent.genui.GenUiParseResult
import si.goat.mobile.features.richcontent.genui.GenUiValidationException
import si.goat.mobile.features.richcontent.genui.decodeGenUiCard
import si.goat.mobile.features.richcontent.genui.parseStrictGenUiJson
import si.goat.mobile.features.richcontent.livehtml.ARTIFACT_PREVIEW_MAX_BYTES
import si.goat.mobile.features.richcontent.livehtml.GoatVizThemePayload
import si.goat.mobile.features.richcontent.livehtml.HTML_RENDER_MAX_FRAGMENT_BYTES
import si.goat.mobile.features.richcontent.livehtml.LiveVisualFenceMeta
import si.goat.mobile.features.richcontent.livehtml.LiveVisualMode
import si.goat.mobile.features.richcontent.livehtml.WIDGET_STREAM_MAX_BYTES
import si.goat.mobile.features.richcontent.livehtml.serializeScriptValue

internal const val WIRE_RICH_SCHEMA_VERSION: Int = 1

/**
 * R8-safe, zero-reflection UniFFI seam matching the `rich_*` exports in
 * `crates/goat2-client-ffi/src/wire_rich_ffi.rs` (`origin/goat2_rust_wave2_base` `1d50f532b6`).
 */
interface RustWave2RichContentBindings {
    fun richExtractSegmentsJson(markdown: String): String

    fun richRouteFenceJson(
        info: String?,
        isClosed: Boolean,
        mathEnabled: Boolean,
        genUiBudgeted: Boolean,
    ): String

    fun richValidateGenuiCardJson(raw: String, streaming: Boolean): String

    fun richBuildLiveHtmlDocumentJson(fragment: String, optionsJson: String): String

    fun richBuildLiveHtmlScriptJson(fragment: String, optionsJson: String): String

    fun richNavigationDecisionJson(inputJson: String): String

    fun richParseChartJson(raw: String, streaming: Boolean): String
}

enum class Wave2RichBlockKind(val wire: String) {
    MERMAID("mermaid"),
    CHART_JSON("chart-json"),
    LIVE_HTML("live-html"),
    GEN_UI("gen-ui"),
    DIFF("diff"),
    MATH("math"),
    HTML("html"),
    SVG("svg"),
    CODE("code"),
    ;

    companion object {
        fun fromWire(value: String?): Wave2RichBlockKind =
            entries.firstOrNull { it.wire == value } ?: CODE
    }
}

enum class Wave2RichFenceRoute(val wire: String) {
    CHART("chart"),
    LIVE_HTML("live-html"),
    GEN_UI("gen-ui"),
    MERMAID("mermaid"),
    DIFF("diff"),
    MATH("math"),
    CODE("code"),
    ;

    companion object {
        fun fromWire(value: String?): Wave2RichFenceRoute =
            entries.firstOrNull { it.wire == value } ?: CODE
    }
}

enum class Wave2LiveHtmlRenderMode(val wire: String) {
    LIVE_HTML("live-html"),
    HTML_RENDER("html-render"),
    SVG("svg"),
    MCP_APP("mcp-app"),
}

data class Wave2RichFenceRouting(
    val route: Wave2RichFenceRoute,
    val kind: Wave2RichBlockKind,
    val language: String?,
    val meta: LiveVisualFenceMeta,
)

sealed interface Wave2RichDocumentSegment {
    data class Markdown(val id: String, val text: String) : Wave2RichDocumentSegment
    data class RichBlock(
        val id: String,
        val kind: Wave2RichBlockKind,
        val languageTag: String,
        val meta: LiveVisualFenceMeta,
        val rawContent: String,
        val isClosed: Boolean,
        val startLine: Int,
        val endLine: Int,
        val sourceByteOffset: Int,
    ) : Wave2RichDocumentSegment
}

data class Wave2RichSegmentsExtraction(
    val segments: List<Wave2RichDocumentSegment>,
    val endsInsideOpenFence: Boolean,
)

/** What a text is shown as, with the most bytes the Rust core takes for it. */
enum class Wave2LiveHtmlSurface(val wire: String, val maxBytes: Int) {
    INLINE_FRAGMENT("inline-fragment", WIDGET_STREAM_MAX_BYTES),
    HOST_RENDER("host-render", HTML_RENDER_MAX_FRAGMENT_BYTES),
    ARTIFACT_DOCUMENT("artifact-document", ARTIFACT_PREVIEW_MAX_BYTES),
    /** The page that stays loaded while a visual is patched into it. */
    STREAM_SHELL("stream-shell", 0),
}

data class Wave2LiveHtmlDocumentRequest(
    val surface: Wave2LiveHtmlSurface = Wave2LiveHtmlSurface.INLINE_FRAGMENT,
    val mode: Wave2LiveHtmlRenderMode = Wave2LiveHtmlRenderMode.LIVE_HTML,
    val theme: GoatVizThemePayload? = null,
    val bridgeNonce: String = "",
    val title: String? = null,
    val fullscreen: Boolean = false,
    val compact: Boolean = false,
    val isFinal: Boolean = true,
)

sealed interface Wave2LiveHtmlDocumentResult {
    data class Built(val html: String) : Wave2LiveHtmlDocumentResult

    /** Rust refused the size. Show the notice with the source. */
    data object TooLarge : Wave2LiveHtmlDocumentResult

    /** Rust is not linked, or its answer cannot be used. */
    data object Unavailable : Wave2LiveHtmlDocumentResult

    val htmlOrNull: String? get() = (this as? Built)?.html
}

sealed interface Wave2NavigationDecision {
    data object Allow : Wave2NavigationDecision
    data class OpenExternal(val url: String) : Wave2NavigationDecision
    data object Block : Wave2NavigationDecision
}

/**
 * Single domain-local adapter over `crates/goat2-client-ffi/src/wire_rich_ffi.rs` (`rich_*_json`).
 *
 * Uses direct compile-time UniFFI bindings (`Wave2DirectRichAndMediaUniFfi.richContentBindings`)
 * with zero reflection. Security boundaries (`validateGenUiCard`, `navigationDecision`,
 * `buildLiveHtmlDocument`, `parseChartJson`) fail closed on Rust rejections or malformed envelopes;
 * a missing native library and text that is not valid Unicode return `null`.
 */
object RustWave2RichContentAdapter {
    @Volatile
    private var overrideBindings: RustWave2RichContentBindings? = null

    private fun activeBindings(): Pair<RustWave2RichContentBindings, Boolean>? {
        overrideBindings?.let { return it to false }
        val direct = Wave2DirectRichAndMediaUniFfi.richContentBindings ?: return null
        return direct to true
    }

    private inline fun callRaw(
        block: (RustWave2RichContentBindings) -> String,
    ): String? {
        val (api, catchLinkage) = activeBindings() ?: return null
        return if (catchLinkage) {
            try {
                block(api)
            } catch (_: LinkageError) {
                null
            } catch (_: CharacterCodingException) {
                // The bindings refuse half a surrogate pair, which text cut inside an emoji ends with.
                null
            }
        } else {
            block(api)
        }
    }

    fun isBound(): Boolean = overrideBindings != null || Wave2DirectRichAndMediaUniFfi.isNativeRichContentBound()

    fun bind(nativeBindings: RustWave2RichContentBindings?) {
        overrideBindings = nativeBindings
    }

    internal fun resetForTests() {
        overrideBindings = null
    }

    fun extractSegmentsOrNull(markdown: String): Wave2RichSegmentsExtraction? {
        val rawEnvelope = callRaw { it.richExtractSegmentsJson(markdown) } ?: return null
        val failClosed = Wave2RichSegmentsExtraction(segments = emptyList(), endsInsideOpenFence = false)
        val data = decodeOkData(rawEnvelope) ?: return failClosed
        val rawSegments = (data.entries["segments"] as? GenUiJsonValue.Arr)?.items ?: return failClosed
        val endsOpen = (data.entries["endsInsideOpenFence"] as? GenUiJsonValue.Bool)?.value ?: return failClosed
        val out = ArrayList<Wave2RichDocumentSegment>(rawSegments.size)
        for (item in rawSegments) {
            val obj = item as? GenUiJsonValue.Obj ?: return failClosed
            when (obj.str("type")) {
                "markdown" -> out += Wave2RichDocumentSegment.Markdown(
                    id = obj.str("id").orEmpty(),
                    text = obj.str("text").orEmpty(),
                )
                "richBlock" -> out += Wave2RichDocumentSegment.RichBlock(
                    id = obj.str("id").orEmpty(),
                    kind = Wave2RichBlockKind.fromWire(obj.str("kind")),
                    languageTag = obj.str("languageTag").orEmpty(),
                    meta = decodeMeta(obj.entries["meta"] as? GenUiJsonValue.Obj),
                    rawContent = obj.str("rawContent").orEmpty(),
                    isClosed = (obj.entries["isClosed"] as? GenUiJsonValue.Bool)?.value ?: false,
                    startLine = (obj.int("startLine") ?: 0).coerceAtLeast(0),
                    endLine = (obj.int("endLine") ?: 0).coerceAtLeast(0),
                    sourceByteOffset = (obj.int("sourceByteOffset") ?: 0).coerceAtLeast(0),
                )
                else -> return failClosed
            }
        }
        return Wave2RichSegmentsExtraction(segments = out, endsInsideOpenFence = endsOpen)
    }

    fun routeFenceOrNull(
        info: String?,
        isClosed: Boolean,
        mathEnabled: Boolean,
        genUiBudgeted: Boolean,
    ): Wave2RichFenceRouting? {
        val rawEnvelope = callRaw { it.richRouteFenceJson(info, isClosed, mathEnabled, genUiBudgeted) } ?: return null
        val data = decodeOkData(rawEnvelope)
            ?: return Wave2RichFenceRouting(
                route = Wave2RichFenceRoute.CODE,
                kind = Wave2RichBlockKind.CODE,
                language = null,
                meta = LiveVisualFenceMeta(LiveVisualMode.INLINE, compact = false, title = null),
            )
        return Wave2RichFenceRouting(
            route = Wave2RichFenceRoute.fromWire(data.str("route")),
            kind = Wave2RichBlockKind.fromWire(data.str("kind")),
            language = data.str("language"),
            meta = decodeMeta(data.entries["meta"] as? GenUiJsonValue.Obj),
        )
    }

    fun validateGenUiCardOrNull(raw: String, streaming: Boolean): GenUiParseResult? {
        val rawEnvelope = callRaw { it.richValidateGenuiCardJson(raw, streaming) } ?: return null
        val envelope = parseEnvelope(rawEnvelope)
            ?: return GenUiParseResult.Failure("invalid_ffi_envelope", "Malformed Rust GenUI envelope", false)
        return when (envelope) {
            is EnvelopeResult.Err -> GenUiParseResult.Failure(
                code = envelope.code,
                message = envelope.message,
                incomplete = envelope.incomplete ?: false,
            )
            is EnvelopeResult.Ok -> {
                val specObj = envelope.data as? GenUiJsonValue.Obj
                    ?: return GenUiParseResult.Failure("invalid_ffi_envelope", "GenUI envelope data is not an object", false)
                try {
                    GenUiParseResult.Ok(decodeGenUiCard(specObj))
                } catch (e: GenUiValidationException) {
                    GenUiParseResult.Failure(e.code, e.message, false)
                }
            }
        }
    }

    fun buildLiveHtmlDocument(
        fragment: String,
        request: Wave2LiveHtmlDocumentRequest,
    ): Wave2LiveHtmlDocumentResult {
        val optionsJson = serializeScriptValue(
            linkedMapOf<String, Any?>(
                "schemaVersion" to WIRE_RICH_SCHEMA_VERSION,
                "surface" to request.surface.wire,
                "mode" to request.mode.wire,
                "bridgeNonce" to request.bridgeNonce,
                "title" to request.title,
                "fullscreen" to request.fullscreen,
                "compact" to request.compact,
                "isFinal" to request.isFinal,
            ).apply { request.theme?.let { put("theme", themeOptions(it)) } },
        )
        val envelope = callRaw { it.richBuildLiveHtmlDocumentJson(fragment, optionsJson) }?.let(::parseEnvelope)
        if ((envelope as? EnvelopeResult.Err)?.code == "too_large") return Wave2LiveHtmlDocumentResult.TooLarge
        val html = ((envelope as? EnvelopeResult.Ok)?.data as? GenUiJsonValue.Obj)?.str("html")
        return html?.let(Wave2LiveHtmlDocumentResult::Built) ?: Wave2LiveHtmlDocumentResult.Unavailable
    }

    /** Brings the visual in a [Wave2LiveHtmlSurface.STREAM_SHELL] to [html]. Null when Rust refuses it or is not linked. */
    fun liveVisualPatchScriptOrNull(html: String, isFinal: Boolean, seq: Int, surface: Wave2LiveHtmlSurface): String? =
        liveHtmlScriptOrNull(html, "kind" to "shell-patch", "surface" to surface.wire, "isFinal" to isFinal, "seq" to seq)

    fun liveVisualThemeScriptOrNull(theme: GoatVizThemePayload): String? =
        liveHtmlScriptOrNull("", "kind" to "theme", "theme" to themeOptions(theme))

    fun liveVisualVisibilityScriptOrNull(visible: Boolean): String? =
        liveHtmlScriptOrNull("", "kind" to "visibility", "visible" to visible)

    private fun liveHtmlScriptOrNull(fragment: String, vararg options: Pair<String, Any?>): String? {
        val optionsJson = serializeScriptValue(linkedMapOf("schemaVersion" to WIRE_RICH_SCHEMA_VERSION, *options))
        return callRaw { it.richBuildLiveHtmlScriptJson(fragment, optionsJson) }?.let(::decodeOkData)?.str("script")
    }

    private fun themeOptions(theme: GoatVizThemePayload): Map<String, Any?> = linkedMapOf(
        "mode" to theme.mode,
        "highContrast" to theme.highContrast,
        "reducedMotion" to theme.reducedMotion,
        "fontScale" to (theme.fontScale.takeIf { it.isFinite() } ?: 1f).toDouble(),
        "tokens" to theme.tokens,
    )

    fun navigationDecisionOrNull(
        url: String,
        isMainFrame: Boolean,
        isUserLinkActivated: Boolean = false,
        mode: Wave2LiveHtmlRenderMode = Wave2LiveHtmlRenderMode.LIVE_HTML,
        sourceUrl: String? = null,
        allowedFrameDomains: List<String> = emptyList(),
    ): Wave2NavigationDecision? {
        val payload = linkedMapOf<String, Any?>(
            "schemaVersion" to WIRE_RICH_SCHEMA_VERSION,
            "url" to url,
            "isMainFrame" to isMainFrame,
            "isUserLinkActivated" to isUserLinkActivated,
            "mode" to mode.wire,
            "allowedFrameDomains" to allowedFrameDomains,
        )
        if (sourceUrl != null) payload["sourceUrl"] = sourceUrl
        val rawEnvelope = callRaw { it.richNavigationDecisionJson(serializeScriptValue(payload)) } ?: return null
        val data = decodeOkData(rawEnvelope)
            ?: return Wave2NavigationDecision.Block
        return when (data.str("action")) {
            "allow" -> Wave2NavigationDecision.Allow
            "open_external" -> data.str("url")
                ?.takeIf { it.isNotEmpty() }
                ?.let { Wave2NavigationDecision.OpenExternal(it) }
                ?: Wave2NavigationDecision.Block
            else -> Wave2NavigationDecision.Block
        }
    }

    fun parseChartJsonOrNull(raw: String, streaming: Boolean): ChartJsonParseResult? {
        val rawEnvelope = callRaw { it.richParseChartJson(raw, streaming) } ?: return null
        val envelope = parseEnvelope(rawEnvelope)
            ?: return ChartJsonParseResult.Error("Malformed Rust chart-json envelope")
        return when (envelope) {
            is EnvelopeResult.Err -> ChartJsonParseResult.Error(envelope.message)
            is EnvelopeResult.Ok -> {
                val data = envelope.data as? GenUiJsonValue.Obj
                    ?: return ChartJsonParseResult.Error("Malformed Rust chart-json data")
                val specObj = data.entries["spec"] as? GenUiJsonValue.Obj
                    ?: return ChartJsonParseResult.Error("Missing chart spec in Rust envelope")
                val repaired = (data.entries["repaired"] as? GenUiJsonValue.Bool)?.value ?: false
                decodeNormalizedChartSpec(specObj)?.let { ChartJsonParseResult.Ok(it, repaired) }
                    ?: ChartJsonParseResult.Error("Malformed chart spec in Rust envelope")
            }
        }
    }

    internal fun utf8ByteOffsetToUtf16Index(text: String, targetByteOffset: Int): Int {
        if (targetByteOffset <= 0 || text.isEmpty()) return 0
        var bytes = 0
        var i = 0
        while (i < text.length && bytes < targetByteOffset) {
            val c = text[i]
            val charBytes = when {
                c.code < 0x80 -> 1
                c.code < 0x800 -> 2
                c.isHighSurrogate() && i + 1 < text.length && text[i + 1].isLowSurrogate() -> {
                    if (bytes + 4 > targetByteOffset) break
                    bytes += 4
                    i += 2
                    continue
                }
                else -> 3
            }
            if (bytes + charBytes > targetByteOffset) break
            bytes += charBytes
            i += 1
        }
        return i
    }

    private sealed interface EnvelopeResult {
        data class Ok(val data: GenUiJsonValue) : EnvelopeResult
        data class Err(val code: String, val message: String, val incomplete: Boolean?) : EnvelopeResult
    }

    private fun decodeOkData(rawEnvelope: String): GenUiJsonValue.Obj? =
        (parseEnvelope(rawEnvelope) as? EnvelopeResult.Ok)?.data as? GenUiJsonValue.Obj

    private fun parseEnvelope(rawEnvelope: String): EnvelopeResult? {
        val root = runCatching {
            parseStrictGenUiJson(rawEnvelope, maxBytes = Int.MAX_VALUE, maxDepth = 128)
        }.getOrNull() as? GenUiJsonValue.Obj ?: return null
        val version = (root.entries["schemaVersion"] as? GenUiJsonValue.Num)?.exactInt
        if (version != WIRE_RICH_SCHEMA_VERSION.toLong()) return null
        val ok = (root.entries["ok"] as? GenUiJsonValue.Bool)?.value ?: return null
        return if (ok) {
            val data = root.entries["data"] ?: return null
            EnvelopeResult.Ok(data)
        } else {
            val err = root.entries["error"] as? GenUiJsonValue.Obj ?: return null
            val code = err.str("code") ?: return null
            val message = err.str("message").orEmpty()
            val incomplete = (err.entries["incomplete"] as? GenUiJsonValue.Bool)?.value
            EnvelopeResult.Err(code = code, message = message, incomplete = incomplete)
        }
    }

    private fun decodeMeta(obj: GenUiJsonValue.Obj?): LiveVisualFenceMeta {
        if (obj == null) return LiveVisualFenceMeta(LiveVisualMode.INLINE, compact = false, title = null)
        val mode = if (obj.str("displayMode") == "wide") LiveVisualMode.WIDE else LiveVisualMode.INLINE
        val compact = (obj.entries["compact"] as? GenUiJsonValue.Bool)?.value ?: false
        val title = obj.str("title")?.takeIf { it.isNotEmpty() }
        return LiveVisualFenceMeta(mode = mode, compact = compact, title = title)
    }

    private fun decodeNormalizedChartSpec(obj: GenUiJsonValue.Obj): NormalizedChartSpec? {
        val type = when (obj.str("chartType")) {
            "bar" -> ChartJsonType.BAR
            "grouped-bar" -> ChartJsonType.GROUPED_BAR
            "stacked-bar" -> ChartJsonType.STACKED_BAR
            "line" -> ChartJsonType.LINE
            "area" -> ChartJsonType.AREA
            "pie" -> ChartJsonType.PIE
            "donut" -> ChartJsonType.DONUT
            "scatter" -> ChartJsonType.SCATTER
            else -> return null
        }
        val orientation = if (obj.str("orientation") == "horizontal") {
            ChartOrientation.HORIZONTAL
        } else {
            ChartOrientation.VERTICAL
        }
        val labels = (obj.entries["labels"] as? GenUiJsonValue.Arr)?.items
            ?.mapNotNull { (it as? GenUiJsonValue.Str)?.value }
            ?: emptyList()
        val seriesArr = (obj.entries["series"] as? GenUiJsonValue.Arr)?.items ?: return null
        val series = seriesArr.mapIndexed { idx, entry ->
            val sObj = entry as? GenUiJsonValue.Obj ?: return null
            val values = (sObj.entries["values"] as? GenUiJsonValue.Arr)?.items?.map { v ->
                (v as? GenUiJsonValue.Num)?.value
            } ?: emptyList()
            val points = (sObj.entries["points"] as? GenUiJsonValue.Arr)?.items?.mapNotNull { pt ->
                val pObj = pt as? GenUiJsonValue.Obj ?: return@mapNotNull null
                val x = (pObj.entries["x"] as? GenUiJsonValue.Num)?.value ?: return@mapNotNull null
                val y = (pObj.entries["y"] as? GenUiJsonValue.Num)?.value ?: return@mapNotNull null
                NormalizedChartPoint(x = x, y = y, label = pObj.str("label"))
            }
            NormalizedChartSeries(
                name = sObj.str("name") ?: "Series ${idx + 1}",
                values = values,
                points = points,
                color = sObj.str("color"),
                colorIndex = Math.floorMod(sObj.int("colorIndex") ?: idx, CHART_COLOR_TOKENS.size),
                valuePrefix = sObj.str("valuePrefix"),
                valueSuffix = sObj.str("valueSuffix"),
            )
        }
        return NormalizedChartSpec(
            type = type,
            orientation = orientation,
            title = obj.str("title"),
            subtitle = obj.str("subtitle"),
            footer = obj.str("footer"),
            unit = obj.str("unit"),
            xLabel = obj.str("xLabel"),
            yLabel = obj.str("yLabel"),
            showValues = (obj.entries["showValues"] as? GenUiJsonValue.Bool)?.value ?: false,
            showLegend = (obj.entries["showLegend"] as? GenUiJsonValue.Bool)?.value ?: false,
            labels = labels,
            series = series,
        )
    }

    private fun GenUiJsonValue.Obj.str(key: String): String? =
        (entries[key] as? GenUiJsonValue.Str)?.value

    private fun GenUiJsonValue.Obj.int(key: String): Int? =
        (entries[key] as? GenUiJsonValue.Num)?.exactInt?.toInt()
}
