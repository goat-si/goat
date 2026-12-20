package si.goat.mobile.features.richcontent.chart

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.preview.PreviewArtifactFixtures

/**
 * Port of `packages/shared/src/chartJson.test.ts` verifying parsing, normalization,
 * security bounds, streaming O(n) partial-JSON repair, nice ticks, value formatting,
 * and deterministic layout geometry across all 8 chart types.
 */
class ChartJsonTest {

    @Test
    fun parsesCanonicalBarDonutHorizontalBarAndScatterCharts() {
        val bar = parseChartJson(
            """{"type":"bar","title":"Quarterly Revenue","unit":"$","labels":["Q1","Q2","Q3","Q4"],"values":[120,180,150,240]}""",
        )
        assertTrue(bar is ChartJsonParseResult.Ok)
        val barOk = bar as ChartJsonParseResult.Ok
        assertFalse(barOk.repaired)
        assertEquals(ChartJsonType.BAR, barOk.spec.type)
        assertEquals(ChartOrientation.VERTICAL, barOk.spec.orientation)
        assertEquals("Quarterly Revenue", barOk.spec.title)
        assertEquals(listOf(120.0, 180.0, 150.0, 240.0), barOk.spec.series[0].values)

        val donut = parseChartJson(
            """{"type":"doughnut","labels":["Web","iOS","Android"],"values":[50,30,20]}""",
        )
        assertTrue(donut is ChartJsonParseResult.Ok)
        assertEquals(ChartJsonType.DONUT, (donut as ChartJsonParseResult.Ok).spec.type)

        val hbar = parseChartJson(
            """{"type":"horizontal-bar","labels":["Rust","TypeScript"],"values":[92,85]}""",
        )
        assertTrue(hbar is ChartJsonParseResult.Ok)
        val hbarOk = hbar as ChartJsonParseResult.Ok
        assertEquals(ChartJsonType.BAR, hbarOk.spec.type)
        assertEquals(ChartOrientation.HORIZONTAL, hbarOk.spec.orientation)

        val scatter = parseChartJson(
            """{"type":"scatter","series":[{"name":"Latency vs Load","points":[{"x":10,"y":12,"label":"Low"},[50,34],{"x":100,"y":95,"label":"Peak"}]}]}""",
        )
        assertTrue(scatter is ChartJsonParseResult.Ok)
        val scatterOk = scatter as ChartJsonParseResult.Ok
        val pts = scatterOk.spec.series[0].points
        assertNotNull(pts)
        assertEquals(3, pts!!.size)
        assertEquals(NormalizedChartPoint(x = 50.0, y = 34.0, label = null), pts[1])
        assertEquals("Peak", pts[2].label)
    }

    @Test
    fun supportsChartsWidgetV2Aliases() {
        val res = parseChartJson(
            """
            {
              "chartType": "bar",
              "layout": "vertical",
              "meta": {
                "title": "Latency P95",
                "description": "Milliseconds by endpoint",
                "footer": "Source: telemetry"
              },
              "xKey": "endpoint",
              "xAxisLabel": "Endpoint",
              "yAxisLabel": "Latency",
              "series": [
                {"dataKey": "p50", "label": "P50", "valueSuffix": "ms", "color": "#2dd4bf"},
                {"dataKey": "p95", "label": "P95", "valueSuffix": "ms", "color": "#fb7185"}
              ],
              "data": [
                {"endpoint": "/chat", "p50": 42, "p95": 118},
                {"endpoint": "/search", "p50": 19, "p95": 65}
              ]
            }
            """.trimIndent(),
        )
        assertTrue(res is ChartJsonParseResult.Ok)
        val spec = (res as ChartJsonParseResult.Ok).spec
        assertEquals(ChartJsonType.BAR, spec.type)
        assertEquals(ChartOrientation.HORIZONTAL, spec.orientation)
        assertEquals("Latency P95", spec.title)
        assertEquals("Milliseconds by endpoint", spec.subtitle)
        assertEquals("Source: telemetry", spec.footer)
        assertEquals("Endpoint", spec.xLabel)
        assertEquals("Latency", spec.yLabel)
        assertEquals(listOf("/chat", "/search"), spec.labels)
        assertEquals(2, spec.series.size)
        assertEquals(listOf(42.0, 19.0), spec.series[0].values)
        assertEquals("#fb7185", spec.series[1].color)
    }

    @Test
    fun stripsBannedKeysDropsUnsafeColorsAndEnforcesBounds() {
        val poisoned =
            """{"type":"bar","__proto__":{"polluted":true},"constructor":{"bad":1},"prototype":{"x":1},"labels":["A","B"],"series":[{"name":"S1","color":"url(https://evil.example)","values":[10,20]},{"name":"S2","color":"#10b981","values":[5,15]}]}"""
        val res = parseChartJson(poisoned)
        assertTrue(res is ChartJsonParseResult.Ok)
        val ok = res as ChartJsonParseResult.Ok
        assertNull(ok.spec.series[0].color)
        assertEquals("#10b981", ok.spec.series[1].color)

        // 64 KiB byte cap
        val huge = """{"type":"bar","labels":["A"],"values":[1],"title":"${"x".repeat(CHART_JSON_MAX_BYTES)}"}"""
        assertFalse(parseChartJson(huge).ok)

        // Series, points, primitives & string clamping
        val manySeriesJson = (0 until MAX_SERIES + 5).joinToString(",") { s ->
            val values = (1..(MAX_POINTS + 50)).joinToString(",")
            """{"name":"Series-${"n".repeat(MAX_LABEL_CHARS + 10)}-$s","values":[$values]}"""
        }
        val manyLabelsJson = (0 until MAX_POINTS + 50).joinToString(",") { "\"L$it\"" }
        val clamped = parseChartJson(
            """{"type":"line","title":"${"T".repeat(MAX_TITLE_CHARS + 40)}","labels":[$manyLabelsJson],"series":[$manySeriesJson]}""",
        )
        assertTrue(clamped is ChartJsonParseResult.Ok)
        val clampedSpec = (clamped as ChartJsonParseResult.Ok).spec
        assertEquals(MAX_TITLE_CHARS, clampedSpec.title?.length)
        assertEquals(MAX_SERIES, clampedSpec.series.size)
        assertEquals(MAX_LABEL_CHARS, clampedSpec.series[0].name.length)
        assertTrue(clampedSpec.series.size * clampedSpec.series[0].values.size <= MAX_TOTAL_PRIMITIVES)

        // Pie slice cap (> 24 merges tail into "Other") & negative clamping
        val pieLabels = (0 until MAX_PIE_SLICES + 6).joinToString(",") { "\"Item $it\"" }
        val pieValues = (0 until MAX_PIE_SLICES + 6).joinToString(",") { if (it == 0) "-5" else "${it + 1}" }
        val pieRes = parseChartJson("""{"type":"pie","labels":[$pieLabels],"values":[$pieValues]}""")
        assertTrue(pieRes is ChartJsonParseResult.Ok)
        val pieSpec = (pieRes as ChartJsonParseResult.Ok).spec
        assertEquals(MAX_PIE_SLICES, pieSpec.labels.size)
        assertEquals("Other", pieSpec.labels[MAX_PIE_SLICES - 1])
        assertEquals(0.0, pieSpec.series[0].values[0])
    }

    @Test
    fun repairsStreamingPartialJsonAndRejectsWhenNotStreaming() {
        val partial1 = """{"type":"bar","title":"Sales","labels":["Jan","Feb"],"values":[120, 18"""
        assertNotNull(tryRepairPartialJson(partial1))
        val parsed1 = parseChartJson(partial1, streaming = true)
        assertTrue(parsed1 is ChartJsonParseResult.Ok)
        val ok1 = parsed1 as ChartJsonParseResult.Ok
        assertTrue(ok1.repaired)
        assertEquals(listOf(120.0, 18.0), ok1.spec.series[0].values)

        val partial2 = """{"type":"line","labels":["Mon","Tue"],"values":[10,20],"subti"""
        val parsed2 = parseChartJson(partial2, streaming = true)
        assertTrue(parsed2 is ChartJsonParseResult.Ok)
        val ok2 = parsed2 as ChartJsonParseResult.Ok
        assertTrue(ok2.repaired)
        assertEquals(listOf("Mon", "Tue"), ok2.spec.labels)

        val partialExponent = """{"type":"bar","labels":["A","B"],"values":[10, 1e+"""
        val parsedExp = parseChartJson(partialExponent, streaming = true)
        assertTrue(parsedExp is ChartJsonParseResult.Ok)

        // Non-streaming rejects partial JSON cleanly
        assertFalse(parseChartJson(partial1, streaming = false).ok)
    }

    @Test
    fun computesNiceTicksFormattedValuesAndDeterministicLayoutGeometry() {
        val ticks = computeNiceTicks(0.0, 93.0, 5)
        assertEquals(0.0, ticks.min, 1e-9)
        assertTrue(ticks.max >= 93.0)
        assertTrue(ticks.values.size >= 2)

        assertEquals("$1,500", formatChartValue(1500.0, "$"))
        assertEquals("-$1,500", formatChartValue(-1500.0, "$"))
        assertEquals("$2.5M", formatChartValue(2_500_000.0, "$"))
        assertEquals("42.5%", formatChartValue(42.5, "%"))
        assertEquals("42K", formatChartValue(42_000.0))
        assertEquals("\u2014", formatChartValue(Double.NaN))
        assertEquals("\u2014", formatChartValue(Double.POSITIVE_INFINITY))

        val parsed = parseChartJson(
            """{"type":"stacked-bar","title":"Stacked","labels":["A","B","C"],"series":[{"name":"Alpha","values":[10,20,30]},{"name":"Beta","values":[5,15,25]}]}""",
        ) as ChartJsonParseResult.Ok

        val layout = computeChartLayout(parsed.spec, 520)
        assertEquals(520, layout.width)
        assertEquals(260, layout.height)
        assertEquals("0 0 520 260", layout.viewBox)
        assertEquals(6, layout.bars.size)
        assertEquals(3, layout.hitTargets.size)
        assertEquals(2, layout.legend.size)

        // Hiding series 1 recomputes bars cleanly
        val hiddenLayout = computeChartLayout(parsed.spec, 520, ChartLayoutOptions(hiddenSeries = setOf(1)))
        assertEquals(3, hiddenLayout.bars.size)

        // Area chart produces both strokePath and areaPath, respecting null gaps
        val areaParsed = parseChartJson(
            """{"type":"area","labels":["1","2","3","4"],"values":[10,null,25,40]}""",
        ) as ChartJsonParseResult.Ok
        val areaLayout = computeChartLayout(areaParsed.spec, 480)
        assertEquals(1, areaLayout.lines.size)
        assertTrue(areaLayout.lines[0].strokePath.contains("M"))
        assertTrue(areaLayout.lines[0].areaPath?.contains("Z") == true)
        assertEquals(3, areaLayout.lines[0].points.size)
        assertEquals(2, areaLayout.lines[0].segments.size)

        // Donut chart computes slices + center total
        val donutParsed = parseChartJson(
            """{"type":"donut","labels":["Desktop","Mobile"],"values":[65,35],"unit":"%"}""",
        ) as ChartJsonParseResult.Ok
        val donutLayout = computeChartLayout(donutParsed.spec, 400)
        assertEquals(2, donutLayout.slices.size)
        assertEquals(100.0, donutLayout.donutCenter?.total ?: 0.0, 1e-9)
        assertEquals("100%", donutLayout.donutCenter?.formattedTotal)

        // Horizontal bar layout computes row hit targets & horizontal orientation
        val hbarParsed = parseChartJson(
            """{"type":"horizontal-bar","labels":["Alpha","Beta","Gamma"],"values":[30,60,90]}""",
        ) as ChartJsonParseResult.Ok
        val hbarLayout = computeChartLayout(hbarParsed.spec, 360)
        assertEquals(ChartOrientation.HORIZONTAL, hbarLayout.orientation)
        assertEquals(3, hbarLayout.bars.size)
        assertEquals(3, hbarLayout.hitTargets.size)
        assertEquals("row-0", hbarLayout.hitTargets[0].id)
    }

    @Test
    fun repairs32KiBEscapedQuotePartialJsonLinearlyAndRejects5Or7DigitHex() {
        val escapedQuotes = "\\\"".repeat(16_000)
        val partialPayload = """{"type":"bar","labels":["A","B"],"values":[10,20],"title":"$escapedQuotes"""
        assertTrue(partialPayload.length > 30_000)

        val repaired = tryRepairPartialJson(partialPayload)
        val parsed = parseChartJson(partialPayload, streaming = true)
        assertTrue(repaired?.endsWith("}") == true)
        assertTrue(parsed.ok)

        val partialKeyColon = """{"type":"bar","labels":["A"],"values":[1],"$escapedQuotes":"""
        val parsedKeyColon = parseChartJson(partialKeyColon, streaming = true)
        assertTrue(parsedKeyColon.ok)

        val hexParsed = parseChartJson(
            """
            {
              "type": "bar",
              "labels": ["A", "B", "C", "D"],
              "series": [
                {"name": "Valid3", "values": [1, 2, 3, 4], "color": "#abc"},
                {"name": "Valid4", "values": [1, 2, 3, 4], "color": "#abcd"},
                {"name": "Valid6", "values": [1, 2, 3, 4], "color": "#aabbcc"},
                {"name": "Valid8", "values": [1, 2, 3, 4], "color": "#aabbccdd"},
                {"name": "Invalid5", "values": [1, 2, 3, 4], "color": "#12345"},
                {"name": "Invalid7", "values": [1, 2, 3, 4], "color": "#1234567"}
              ]
            }
            """.trimIndent(),
        ) as ChartJsonParseResult.Ok
        assertEquals("#abc", hexParsed.spec.series[0].color)
        assertEquals("#abcd", hexParsed.spec.series[1].color)
        assertEquals("#aabbcc", hexParsed.spec.series[2].color)
        assertEquals("#aabbccdd", hexParsed.spec.series[3].color)
        assertNull(hexParsed.spec.series[4].color)
        assertNull(hexParsed.spec.series[5].color)
    }

    @Test
    fun previewArtifactDemoChartSpecParsesAsWeeklyTokenUseBarChart() {
        val demoJson = PreviewArtifactFixtures.texts()["art_demochart_v1"]
        assertNotNull("Expected art_demochart_v1 demo fixture", demoJson)
        val parsed = parseChartJson(demoJson!!, streaming = false)
        assertTrue("Demo CHART_JSON must parse cleanly", parsed is ChartJsonParseResult.Ok)
        val spec = (parsed as ChartJsonParseResult.Ok).spec
        assertEquals(ChartJsonType.BAR, spec.type)
        assertEquals("Weekly token use", spec.title)
        assertEquals(listOf("Mon", "Tue", "Wed", "Thu", "Fri"), spec.labels)
        assertEquals(listOf(42000.0, 51000.0, 38000.0, 64000.0, 57000.0), spec.series[0].values)
    }
}
