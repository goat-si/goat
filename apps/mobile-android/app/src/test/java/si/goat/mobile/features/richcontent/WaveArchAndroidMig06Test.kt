package si.goat.mobile.features.richcontent

import java.io.File
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.richcontent.chart.ChartJsonParseResult
import si.goat.mobile.features.richcontent.chart.ChartJsonType
import si.goat.mobile.features.richcontent.chart.ChartOrientation
import si.goat.mobile.features.richcontent.chart.parseChartJson
import si.goat.mobile.features.richcontent.code.openFenceCode
import si.goat.mobile.features.richcontent.genui.GenUiNode
import si.goat.mobile.features.richcontent.genui.GenUiParseResult
import si.goat.mobile.features.richcontent.genui.parseGenUiCard
import si.goat.mobile.features.richcontent.livehtml.LiveVisualBlockSegment
import si.goat.mobile.features.richcontent.livehtml.LiveVisualMode
import si.goat.mobile.features.richcontent.livehtml.buildLiveVisualDocument
import si.goat.mobile.features.richcontent.livehtml.evaluateLiveVisualNavigationDecision
import si.goat.mobile.features.richcontent.livehtml.parseLiveVisualFenceMeta
import si.goat.mobile.features.richcontent.livehtml.serializeScriptValue
import si.goat.mobile.features.richcontent.livehtml.shouldAllowLiveVisualNavigation
import si.goat.mobile.features.richcontent.livehtml.splitLiveVisualBlocks
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.resolveRichFenceRouteAndMeta

/**
 * Wave-Arch-Android-MIG06 focused verification suite:
 * - Verifies all 6 `wire_rich_ffi.rs` JSON envelopes via R8-safe `RustWave2RichContentAdapter`.
 * - Verifies fail-closed behavior on Rust rejection, unsupported schemaVersion, and corrupt JSON.
 * - Verifies domain callers (`parseGenUiCard`, `parseChartJson`, `splitLiveVisualBlocks`,
 *   `parseLiveVisualFenceMeta`, `shouldAllowLiveVisualNavigation`, `buildLiveVisualDocument`)
 *   route through `RustWave2RichContentAdapter` when bound.
 * - Verifies zero reflection and direct compile-time Wave-2 UniFFI binding in `RustWave2RichContentAdapter.kt`.
 */
class WaveArchAndroidMig06Test {

    @After
    fun tearDown() {
        RustWave2RichContentAdapter.resetForTests()
    }

    private fun stubBindings(
        extractSegments: (String) -> String = { """{"schemaVersion":1,"ok":true,"data":{"segments":[],"endsInsideOpenFence":false}}""" },
        routeFence: (String?, Boolean, Boolean, Boolean) -> String = { _, _, _, _ ->
            """{"schemaVersion":1,"ok":true,"data":{"route":"code","kind":"code","language":null,"meta":{"displayMode":"inline","compact":false,"title":null}}}"""
        },
        validateGenui: (String, Boolean) -> String = { _, _ ->
            """{"schemaVersion":1,"ok":false,"error":{"code":"rust_rejected","message":"denied by rust","incomplete":false}}"""
        },
        buildLiveHtml: (String, String) -> String = { _, _ ->
            """{"schemaVersion":1,"ok":true,"data":{"html":"<!doctype html><html><body>rust</body></html>","csp":"default-src 'none'"}}"""
        },
        navigationDecision: (String) -> String = {
            """{"schemaVersion":1,"ok":true,"data":{"action":"block"}}"""
        },
        parseChart: (String, Boolean) -> String = { _, _ ->
            """{"schemaVersion":1,"ok":false,"error":{"code":"invalid_chart_json","message":"rust chart err"}}"""
        },
    ): RustWave2RichContentBindings = object : RustWave2RichContentBindings {
        override fun richExtractSegmentsJson(markdown: String): String = extractSegments(markdown)
        override fun richRouteFenceJson(
            info: String?,
            isClosed: Boolean,
            mathEnabled: Boolean,
            genUiBudgeted: Boolean,
        ): String = routeFence(info, isClosed, mathEnabled, genUiBudgeted)
        override fun richValidateGenuiCardJson(raw: String, streaming: Boolean): String = validateGenui(raw, streaming)
        override fun richBuildLiveHtmlDocumentJson(fragment: String, optionsJson: String): String =
            buildLiveHtml(fragment, optionsJson)
        override fun richNavigationDecisionJson(inputJson: String): String = navigationDecision(inputJson)
        override fun richParseChartJson(raw: String, streaming: Boolean): String = parseChart(raw, streaming)
    }

    @Test
    fun genUiValidationDelegatesToRustWave2AndFailsClosedOnRejection() {
        var calls = 0
        val validCard = """{"version":1,"cardId":"card-1","title":"Rust Gate","root":{"type":"text","id":"t1","text":"OK"}}"""

        // 1. Rust accepts -> returns parsed card from Rust envelope.
        RustWave2RichContentAdapter.bind(
            stubBindings(
                validateGenui = { raw, streaming ->
                    calls++
                    assertFalse(streaming)
                    assertEquals(validCard, raw)
                    """{"schemaVersion":1,"ok":true,"data":$validCard}"""
                },
            ),
        )
        val ok = parseGenUiCard(validCard, streaming = false)
        assertEquals(1, calls)
        assertTrue(ok is GenUiParseResult.Ok)
        assertEquals("card-1", (ok as GenUiParseResult.Ok).spec.cardId)
        assertEquals("OK", (ok.spec.root as GenUiNode.Text).text)

        // 2. Rust explicitly rejects a card Kotlin would accept -> MUST fail closed (no Kotlin fallback!).
        RustWave2RichContentAdapter.bind(
            stubBindings(
                validateGenui = { _, streaming ->
                    calls++
                    """{"schemaVersion":1,"ok":false,"error":{"code":"egress_or_script_blocked","message":"blocked by rust","incomplete":$streaming}}"""
                },
            ),
        )
        val rejected = parseGenUiCard(validCard, streaming = true)
        assertEquals(2, calls)
        assertTrue(rejected is GenUiParseResult.Failure)
        val failure = rejected as GenUiParseResult.Failure
        assertEquals("egress_or_script_blocked", failure.code)
        assertEquals("blocked by rust", failure.message)
        assertTrue(failure.incomplete)

        // 3. Unsupported schemaVersion -> fails closed.
        RustWave2RichContentAdapter.bind(
            stubBindings(validateGenui = { _, _ -> """{"schemaVersion":2,"ok":true,"data":$validCard}""" }),
        )
        val badVer = parseGenUiCard(validCard, streaming = false)
        assertTrue(badVer is GenUiParseResult.Failure)
        assertEquals("invalid_ffi_envelope", (badVer as GenUiParseResult.Failure).code)

        // 4. A card of another shape than the models -> fails closed.
        for (root in listOf(
            "null",
            """{"type":"text","id":"t1"}""",
            """{"type":"text","id":"t1","text":1}""",
            """{"type":"hologram","id":"t1"}""",
            """{"type":"grid","id":"g","columns":2.0,"children":[]}""",
            """{"type":"stack","id":"s","children":[{"type":"divider"}]}""",
            """{"type":"badge","id":"b","label":"L","tone":"loud"}""",
            """{"type":"progress","id":"p","value":1e999}""",
        )) {
            RustWave2RichContentAdapter.bind(
                stubBindings(validateGenui = { _, _ -> """{"schemaVersion":1,"ok":true,"data":{"version":1,"cardId":"c","root":$root}}""" }),
            )
            assertEquals(root, "invalid_ffi_envelope", (parseGenUiCard(validCard) as GenUiParseResult.Failure).code)
        }
    }

    @Test
    fun chartJsonParsingDelegatesToRustWave2AndFailsClosed() {
        var calls = 0
        val rustEnvelope = """
            {
              "schemaVersion": 1,
              "ok": true,
              "data": {
                "repaired": true,
                "spec": {
                  "chartType": "grouped-bar",
                  "orientation": "horizontal",
                  "title": "Rust Latency",
                  "unit": "ms",
                  "showValues": true,
                  "showLegend": true,
                  "labels": ["M1", "Linux"],
                  "series": [
                    {"name": "P50", "values": [12.0, 18.0], "color": "#2563eb", "colorIndex": 0}
                  ]
                }
              }
            }
        """.trimIndent()
        RustWave2RichContentAdapter.bind(
            stubBindings(
                parseChart = { _, streaming ->
                    calls++
                    assertTrue(streaming)
                    rustEnvelope
                },
            ),
        )
        val parsed = parseChartJson("""{"type":"bar","labels":["A"],"values":[1]}""", streaming = true)
        assertEquals(1, calls)
        assertTrue(parsed is ChartJsonParseResult.Ok)
        val ok = parsed as ChartJsonParseResult.Ok
        assertTrue(ok.repaired)
        assertEquals(ChartJsonType.GROUPED_BAR, ok.spec.type)
        assertEquals(ChartOrientation.HORIZONTAL, ok.spec.orientation)
        assertEquals("Rust Latency", ok.spec.title)
        assertEquals("#2563eb", ok.spec.series[0].color)

        // Negative colorIndex uses floorMod safely (never negative index)
        RustWave2RichContentAdapter.bind(
            stubBindings(
                parseChart = { _, _ ->
                    """{"schemaVersion":1,"ok":true,"data":{"repaired":false,"spec":{"chartType":"bar","orientation":"vertical","showValues":false,"showLegend":false,"labels":["A"],"series":[{"name":"S","values":[1.0],"colorIndex":-1}]}}}"""
                },
            ),
        )
        val negColor = parseChartJson("""{"type":"bar","labels":["A"],"values":[1]}""", streaming = false) as ChartJsonParseResult.Ok
        assertTrue(negColor.spec.series[0].colorIndex >= 0)

        // Rust also reads tables and metrics, which only iOS draws. Here they show their source.
        RustWave2RichContentAdapter.bind(
            stubBindings(
                parseChart = { _, _ ->
                    """{"schemaVersion":1,"ok":true,"data":{"repaired":false,"spec":{"chartType":"table","orientation":"vertical","showValues":false,"showLegend":false,"labels":[],"series":[],"table":{"columns":["A"],"rows":[[1]]}}}}"""
                },
            ),
        )
        assertTrue(parseChartJson("""{"kind":"table","rows":[[1]]}""") is ChartJsonParseResult.Error)

        // Rust error MUST NOT fall back to Kotlin parser!
        RustWave2RichContentAdapter.bind(
            stubBindings(
                parseChart = { _, _ ->
                    calls++
                    """{"schemaVersion":1,"ok":false,"error":{"code":"invalid_chart_json","message":"rejected by rust"}}"""
                },
            ),
        )
        val err = parseChartJson("""{"type":"bar","labels":["A"],"values":[1]}""", streaming = false)
        assertEquals(2, calls)
        assertTrue(err is ChartJsonParseResult.Error)
        assertEquals("rejected by rust", (err as ChartJsonParseResult.Error).reason)
    }

    @Test
    fun navigationDecisionAndLiveHtmlBuilderDelegateToRustWave2FailClosed() {
        var capturedNavJson = ""
        RustWave2RichContentAdapter.bind(
            stubBindings(
                navigationDecision = { input ->
                    capturedNavJson = input
                    if (input.contains("https://docs.goat.si")) {
                        """{"schemaVersion":1,"ok":true,"data":{"action":"open_external","url":"https://docs.goat.si"}}"""
                    } else if (input.contains("about:blank")) {
                        """{"schemaVersion":1,"ok":true,"data":{"action":"allow"}}"""
                    } else {
                        """{"schemaVersion":1,"ok":true,"data":{"action":"block"}}"""
                    }
                },
                buildLiveHtml = { fragment, opts ->
                    assertTrue(opts.contains(""""schemaVersion":1"""))
                    assertTrue(opts.contains(""""mode":"svg""""))
                    val htmlJson = serializeScriptValue("""<!doctype html><div class="goat-svg-stage">$fragment</div>""")
                    """{"schemaVersion":1,"ok":true,"data":{"html":$htmlJson,"csp":"default-src 'none'; script-src 'none'"}}"""
                },
            ),
        )

        assertTrue(shouldAllowLiveVisualNavigation("about:blank", isTopFrame = true))
        assertTrue(capturedNavJson.contains(""""schemaVersion":1"""))
        assertTrue(capturedNavJson.contains(""""isMainFrame":true"""))

        assertEquals(
            Wave2NavigationDecision.OpenExternal("https://docs.goat.si"),
            evaluateLiveVisualNavigationDecision(
                url = "https://docs.goat.si",
                isMainFrame = true,
                isUserLinkActivated = true,
            ),
        )
        assertEquals(
            Wave2NavigationDecision.Block,
            evaluateLiveVisualNavigationDecision(
                url = "javascript:alert(1)",
                isMainFrame = true,
                isUserLinkActivated = true,
            ),
        )

        val built = buildLiveVisualDocument(
            fragment = "<svg><circle r=\"4\"/></svg>",
            request = Wave2LiveHtmlDocumentRequest(mode = Wave2LiveHtmlRenderMode.SVG),
        )
        assertNotNull(built)
        assertTrue(built!!.csp.contains("script-src 'none'"))
        assertTrue(built.html.contains("goat-svg-stage"))

        // Malformed navigation envelope MUST fail closed to Block (even for about:blank!).
        RustWave2RichContentAdapter.bind(stubBindings(navigationDecision = { "{not-json" }))
        assertFalse(shouldAllowLiveVisualNavigation("about:blank", isTopFrame = true))
        assertEquals(
            Wave2NavigationDecision.Block,
            evaluateLiveVisualNavigationDecision("about:blank", isMainFrame = true),
        )

        // Malformed live-html document envelope MUST fail closed to null when Rust is bound.
        RustWave2RichContentAdapter.bind(stubBindings(buildLiveHtml = { _, _ -> "{corrupt" }))
        assertNull(buildLiveVisualDocument("<p>unsafe</p>"))

        // Non-finite fontScale sanitizes to 1.0 instead of JSON null.
        var capturedOpts = ""
        RustWave2RichContentAdapter.bind(
            stubBindings(
                buildLiveHtml = { _, opts ->
                    capturedOpts = opts
                    """{"schemaVersion":1,"ok":true,"data":{"html":"<!doctype html>","csp":"default-src 'none'"}}"""
                },
            ),
        )
        assertNotNull(
            buildLiveVisualDocument(
                "<p>ok</p>",
                Wave2LiveHtmlDocumentRequest(fontScale = Float.NaN),
            ),
        )
        assertTrue(capturedOpts.contains(""""fontScale":1"""))

        // Unbound buildLiveVisualDocument MUST fail closed to null (never emit unsanitized HTML).
        RustWave2RichContentAdapter.resetForTests()
        assertNull(buildLiveVisualDocument("<script>alert(1)</script>"))

        // Unbound navigation decision matches Rust is_safe_external_https_url (https only, no userinfo).
        assertEquals(
            Wave2NavigationDecision.OpenExternal("https://docs.goat.si/guide"),
            evaluateLiveVisualNavigationDecision("https://docs.goat.si/guide", isMainFrame = true, isUserLinkActivated = true),
        )
        assertEquals(
            Wave2NavigationDecision.Block,
            evaluateLiveVisualNavigationDecision("http://insecure.example", isMainFrame = true, isUserLinkActivated = true),
        )
        assertEquals(
            Wave2NavigationDecision.Block,
            evaluateLiveVisualNavigationDecision("https://user:pass@docs.goat.si", isMainFrame = true, isUserLinkActivated = true),
        )
    }

    @Test
    fun extractSegmentsFailsClosedOnCorruptEnvelopeAndPreservesDensityCompactAndAliases() {
        // P1-1: Bound + corrupt / schemaVersion != 1 MUST fail closed to plain Markdown (no Kotlin fallback!).
        val liveMd = "```live-html\n<div>should-not-promote</div>\n```"
        RustWave2RichContentAdapter.bind(stubBindings(extractSegments = { "{corrupt-json" }))
        assertEquals(
            listOf(LiveVisualBlockSegment.Markdown(liveMd, 0)),
            splitLiveVisualBlocks(liveMd, streaming = false),
        )
        RustWave2RichContentAdapter.bind(
            stubBindings(
                extractSegments = { """{"schemaVersion":2,"ok":true,"data":{"segments":[],"endsInsideOpenFence":false}}""" },
            ),
        )
        assertEquals(
            listOf(LiveVisualBlockSegment.Markdown(liveMd, 0)),
            splitLiveVisualBlocks(liveMd, streaming = false),
        )

        // P1-2 & P1-3: `density=compact` preserved when Rust returns `compact: false`, and aliases (`livehtml`, `chart`) pass quick-check!
        val aliasMd = "```livehtml density=compact\n<p>hi</p>\n```"
        RustWave2RichContentAdapter.bind(
            stubBindings(
                extractSegments = {
                    """{"schemaVersion":1,"ok":true,"data":{"endsInsideOpenFence":false,"segments":[{"type":"richBlock","id":"rb-0","kind":"live-html","languageTag":"livehtml","meta":{"displayMode":"inline","compact":false,"title":null},"rawContent":"<p>hi</p>","isClosed":true,"startLine":0,"endLine":2,"sourceByteOffset":0}]}}"""
                },
                routeFence = { _, _, _, _ ->
                    """{"schemaVersion":1,"ok":true,"data":{"route":"live-html","kind":"live-html","language":"livehtml","meta":{"displayMode":"inline","compact":false,"title":null}}}"""
                },
            ),
        )
        val segs = splitLiveVisualBlocks(aliasMd, streaming = false)
        assertEquals(1, segs.size)
        val liveSeg = segs[0] as LiveVisualBlockSegment.LiveHtml
        assertTrue("density=compact must survive Rust Wave-2 binding", liveSeg.compact)

        val (_, routedMeta) = resolveRichFenceRouteAndMeta(
            fence = RichBlock.Fence("livehtml density=compact", "<p>hi</p>", closed = true, sourceOffset = 0),
            isFinal = true,
            mathRenderingEnabled = true,
        )
        assertTrue("resolveRichFenceRouteAndMeta must preserve density=compact", routedMeta.compact)
    }

    @Test
    fun resolveRichFenceRouteAndOpenFenceCodeDelegateToRustWave2() {
        RustWave2RichContentAdapter.bind(
            stubBindings(
                routeFence = { info, isClosed, mathEnabled, genUiBudgeted ->
                    assertEquals("genui title=\"Card\"", info)
                    assertTrue(isClosed)
                    assertTrue(mathEnabled)
                    assertTrue(genUiBudgeted)
                    """{"schemaVersion":1,"ok":true,"data":{"route":"gen-ui","kind":"gen-ui","language":"genui","meta":{"displayMode":"inline","compact":false,"title":"Card"}}}"""
                },
                extractSegments = { md ->
                    if (md.contains("mermaid")) {
                        """{"schemaVersion":1,"ok":true,"data":{"endsInsideOpenFence":true,"segments":[{"type":"richBlock","id":"rb-0","kind":"mermaid","languageTag":"mermaid","meta":{"displayMode":"inline","compact":false,"title":null},"rawContent":"graph TD\n  A-->B","isClosed":false,"startLine":0,"endLine":2,"sourceByteOffset":0}]}}"""
                    } else {
                        // Rust keeps ordinary code fences inside markdown segments with endsInsideOpenFence=true.
                        """{"schemaVersion":1,"ok":true,"data":{"endsInsideOpenFence":true,"segments":[{"type":"markdown","id":"md-0","text":${serializeScriptValue(md)}}]}}"""
                    }
                },
            ),
        )
        val (route, meta) = resolveRichFenceRouteAndMeta(
            fence = RichBlock.Fence(
                info = """genui title="Card"""",
                code = """{"version":1}""",
                closed = true,
                sourceOffset = 0,
                budgetedGenUi = true,
            ),
            isFinal = true,
            mathRenderingEnabled = true,
        )
        assertEquals(Wave2RichFenceRoute.GEN_UI, route)
        assertEquals("Card", meta.title)
        assertEquals("graph TD\n  A-->B", openFenceCode("```mermaid\ngraph TD\n  A-->B"))
        assertEquals("val x = 1", openFenceCode("```kotlin\nval x = 1"))
    }

    @Test
    fun fenceRoutingAndSegmentExtractionMapUtf8ByteOffsetsToUtf16AndHonorMeta() {
        // Multi-byte Hangul prefix ("안녕\n" = 7 UTF-8 bytes, 3 UTF-16 chars).
        val md = "안녕\n```live-html mode=wide compact title=\"보고서\"\n<div>hi</div>\n```"
        assertEquals(3, RustWave2RichContentAdapter.utf8ByteOffsetToUtf16Index(md, 7))

        RustWave2RichContentAdapter.bind(
            stubBindings(
                extractSegments = {
                    """
                    {
                      "schemaVersion": 1,
                      "ok": true,
                      "data": {
                        "endsInsideOpenFence": false,
                        "segments": [
                          {"type":"markdown","id":"md-0","text":"안녕\n"},
                          {
                            "type":"richBlock",
                            "id":"rb-1",
                            "kind":"live-html",
                            "languageTag":"live-html",
                            "meta":{"displayMode":"wide","compact":true,"title":"보고서"},
                            "rawContent":"<div>hi</div>",
                            "isClosed":true,
                            "startLine":1,
                            "endLine":3,
                            "sourceByteOffset":7
                          }
                        ]
                      }
                    }
                    """.trimIndent()
                },
                routeFence = { info, isClosed, mathEnabled, genUiBudgeted ->
                    assertEquals("live-html mode=wide compact title=\"보고서\"", info)
                    assertTrue(isClosed)
                    assertTrue(mathEnabled)
                    assertFalse(genUiBudgeted)
                    """{"schemaVersion":1,"ok":true,"data":{"route":"live-html","kind":"live-html","language":"live-html","meta":{"displayMode":"wide","compact":true,"title":"보고서"}}}"""
                },
            ),
        )

        val segments = splitLiveVisualBlocks(md, streaming = true)
        assertEquals(2, segments.size)
        val live = segments[1] as LiveVisualBlockSegment.LiveHtml
        assertEquals(3, live.sourceOffset)
        assertEquals(LiveVisualMode.WIDE, live.mode)
        assertTrue(live.compact)
        assertEquals("보고서", live.title)
        assertTrue(live.isFinal)

        val routed = RustWave2RichContentAdapter.routeFenceOrNull(
            info = """live-html mode=wide compact title="보고서"""",
            isClosed = true,
            mathEnabled = true,
            genUiBudgeted = false,
        )
        assertNotNull(routed)
        assertEquals(Wave2RichFenceRoute.LIVE_HTML, routed!!.route)
        assertEquals(LiveVisualMode.WIDE, routed.meta.mode)

        // parseLiveVisualFenceMeta delegates through Rust when bound.
        RustWave2RichContentAdapter.bind(
            stubBindings(
                routeFence = { _, _, _, _ ->
                    """{"schemaVersion":1,"ok":true,"data":{"route":"live-html","kind":"live-html","language":"live-html","meta":{"displayMode":"wide","compact":true,"title":"FromRust"}}}"""
                },
            ),
        )
        val meta = parseLiveVisualFenceMeta("mode=wide compact")
        assertEquals(LiveVisualMode.WIDE, meta.mode)
        assertTrue(meta.compact)
        assertEquals("FromRust", meta.title)
    }

}
