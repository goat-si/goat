package si.goat.mobile.features.richcontent.livehtml

import java.util.Locale
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LiveVisualBlocksTest {

    @Test
    fun parseLiveVisualFenceMetaMatchesAllCoreParityCases() {
        val cases: List<Pair<String, LiveVisualFenceMeta>> = listOf(
            "" to LiveVisualFenceMeta(LiveVisualMode.INLINE, compact = false, title = null),
            "   " to LiveVisualFenceMeta(LiveVisualMode.INLINE, compact = false, title = null),
            "wide" to LiveVisualFenceMeta(LiveVisualMode.WIDE, compact = false, title = null),
            "mode=wide density=compact" to LiveVisualFenceMeta(LiveVisualMode.WIDE, compact = true, title = null),
            "widescreen compactness" to LiveVisualFenceMeta(LiveVisualMode.INLINE, compact = false, title = null),
            """compact title="Sales by region"""" to LiveVisualFenceMeta(
                LiveVisualMode.INLINE,
                compact = true,
                title = "Sales by region",
            ),
            "title='Q4 plan' WIDE" to LiveVisualFenceMeta(
                LiveVisualMode.WIDE,
                compact = false,
                title = "Q4 plan",
            ),
            "title=Report" to LiveVisualFenceMeta(LiveVisualMode.INLINE, compact = false, title = "Report"),
            """title="  Padded  """" to LiveVisualFenceMeta(
                LiveVisualMode.INLINE,
                compact = false,
                title = "Padded",
            ),
            """title="   """" to LiveVisualFenceMeta(LiveVisualMode.INLINE, compact = false, title = null),
        )
        for ((meta, expected) in cases) {
            assertEquals("meta=<$meta>", expected, parseLiveVisualFenceMeta(meta))
        }
    }

    @Test
    fun returnsSingleMarkdownSegmentWhenNoLiveVisualFenceExists() {
        val md = "Hello **world**\n\n```ts\nconst x = 1;\n```"
        assertEquals(
            listOf(LiveVisualBlockSegment.Markdown(markdown = md, sourceOffset = 0)),
            splitLiveVisualBlocks(md, streaming = true),
        )
    }

    @Test
    fun extractsStreamingUnclosedAndClosedLiveHtmlFencesWithExactOffsets() {
        val streamingMd = "Intro text\n\n```live-html wide title=\"Sales KPI\"\n<div class=\"card\">42"
        val streamingSegments = splitLiveVisualBlocks(streamingMd, streaming = true)
        assertEquals(
            listOf(
                LiveVisualBlockSegment.Markdown(markdown = "Intro text\n\n", sourceOffset = 0),
                LiveVisualBlockSegment.LiveHtml(
                    html = "<div class=\"card\">42",
                    mode = LiveVisualMode.WIDE,
                    compact = false,
                    title = "Sales KPI",
                    closed = false,
                    isFinal = false,
                    sourceOffset = 12,
                ),
            ),
            streamingSegments,
        )

        val finalizedUnclosed = splitLiveVisualBlocks(streamingMd, streaming = false)
        assertEquals(
            LiveVisualBlockSegment.LiveHtml(
                html = "<div class=\"card\">42",
                mode = LiveVisualMode.WIDE,
                compact = false,
                title = "Sales KPI",
                closed = false,
                isFinal = true,
                sourceOffset = 12,
            ),
            finalizedUnclosed[1],
        )

        val closedMd = "Before\n```live-html mode=wide title=\"Chart\"\n<svg></svg>\n```\nAfter text"
        val closedSegments = splitLiveVisualBlocks(closedMd, streaming = true)
        assertEquals(
            listOf(
                LiveVisualBlockSegment.Markdown(markdown = "Before\n", sourceOffset = 0),
                LiveVisualBlockSegment.LiveHtml(
                    html = "<svg></svg>",
                    mode = LiveVisualMode.WIDE,
                    compact = false,
                    title = "Chart",
                    closed = true,
                    isFinal = true,
                    sourceOffset = 7,
                ),
                LiveVisualBlockSegment.Markdown(
                    markdown = "After text",
                    sourceOffset = closedMd.indexOf("After text"),
                ),
            ),
            closedSegments,
        )
    }

    @Test
    fun doesNotSplitLiveHtmlNestedInsideOuterCodeFence() {
        val md = "````markdown\n```live-html\n<div>example</div>\n```\n````"
        assertEquals(
            listOf(LiveVisualBlockSegment.Markdown(markdown = md, sourceOffset = 0)),
            splitLiveVisualBlocks(md, streaming = false),
        )
    }

    @Test
    fun parsesCompactFenceModifierAlongsideWideAndTitle() {
        val md = listOf(
            """```live-html wide compact title="Metrics"""",
            """<div class="stat-grid"><div class="stat-card">OK</div></div>""",
            "```",
        ).joinToString("\n")
        val segments = splitLiveVisualBlocks(md, streaming = false)
        assertEquals(
            listOf(
                LiveVisualBlockSegment.LiveHtml(
                    html = """<div class="stat-grid"><div class="stat-card">OK</div></div>""",
                    mode = LiveVisualMode.WIDE,
                    compact = true,
                    title = "Metrics",
                    closed = true,
                    isFinal = true,
                    sourceOffset = 0,
                ),
            ),
            segments,
        )
    }

    @Test
    fun extractsChartJsonBlocksBothStreamingAndClosed() {
        val md = "Lead\n```chart-json title=\"Revenue\"\n{\"type\":\"bar\"}\n```\nTail"
        assertEquals(
            listOf(
                LiveVisualBlockSegment.Markdown("Lead\n", 0),
                LiveVisualBlockSegment.ChartJson(
                    rawJson = "{\"type\":\"bar\"}",
                    title = "Revenue",
                    closed = true,
                    isFinal = true,
                    sourceOffset = 5,
                ),
                LiveVisualBlockSegment.Markdown("Tail", md.indexOf("Tail")),
            ),
            splitLiveVisualBlocks(md, streaming = true),
        )

        val unclosed = "```chart-json\n{\"type\":\"line\""
        assertEquals(
            listOf(
                LiveVisualBlockSegment.ChartJson(
                    rawJson = "{\"type\":\"line\"",
                    title = null,
                    closed = false,
                    isFinal = false,
                    sourceOffset = 0,
                ),
            ),
            splitLiveVisualBlocks(unclosed, streaming = true),
        )
    }

    @Test
    fun respectsCommonMarkTildeFencesLeadingSpacesBacktickInfoRuleAndCrlf() {
        // CommonMark forbids backticks in a backtick fence's info string.
        val badBacktickInfo = "```live-html `bad`\n<div>no</div>\n```"
        assertEquals(
            listOf(LiveVisualBlockSegment.Markdown(badBacktickInfo, 0)),
            splitLiveVisualBlocks(badBacktickInfo, streaming = false),
        )

        // Tilde fence with up to 3 leading spaces and CRLF line endings.
        val tildeMd = "   ~~~live-html title=Stats\r\n<p>ok</p>\r\n   ~~~~  \t\r\nDone"
        val segments = splitLiveVisualBlocks(tildeMd, streaming = false)
        assertEquals(
            listOf(
                LiveVisualBlockSegment.LiveHtml(
                    html = "<p>ok</p>",
                    mode = LiveVisualMode.INLINE,
                    compact = false,
                    title = "Stats",
                    closed = true,
                    isFinal = true,
                    sourceOffset = 0,
                ),
                LiveVisualBlockSegment.Markdown(
                    markdown = "Done",
                    sourceOffset = tildeMd.indexOf("Done"),
                ),
            ),
            segments,
        )
    }

    private fun genUiFence(code: String, language: String = "genui", title: String? = null): String {
        val titleAttr = if (title != null) """ title="$title"""" else ""
        return "```$language$titleAttr\n$code\n```"
    }

    // RN liveVisualBlocks.test.ts: "matches both web fence names and keeps streaming and source-offset metadata"
    @Test
    fun extractsGenUiAndInteractiveCardFencesWithStreamingAndOffsets() {
        val input = "Before\n${genUiFence("""{"version":1}""", "interactive-card", "Release")}\nAfter"
        assertEquals(
            listOf(
                LiveVisualBlockSegment.Markdown(markdown = "Before\n", sourceOffset = 0),
                LiveVisualBlockSegment.GenUi(
                    code = """{"version":1}""",
                    language = "interactive-card",
                    title = "Release",
                    closed = true,
                    isFinal = true,
                    sourceOffset = 7,
                ),
                LiveVisualBlockSegment.Markdown(markdown = "After", sourceOffset = input.length - 5),
            ),
            splitLiveVisualBlocks(input, streaming = true),
        )

        val streaming = "```genui\n{\"version\":1"
        assertEquals(
            listOf(
                LiveVisualBlockSegment.GenUi(
                    code = "{\"version\":1",
                    language = "genui",
                    title = null,
                    closed = false,
                    isFinal = false,
                    sourceOffset = 0,
                ),
            ),
            splitLiveVisualBlocks(streaming, streaming = true),
        )

        val finalized = splitLiveVisualBlocks(streaming, streaming = false)
        assertEquals(
            LiveVisualBlockSegment.GenUi(
                code = "{\"version\":1",
                language = "genui",
                title = null,
                closed = false,
                isFinal = true,
                sourceOffset = 0,
            ),
            finalized[0],
        )

        // Case-insensitive language + tilde fence + up to 3 leading spaces
        val upper = "   ~~~GENUI title=Summary\n{\"version\":1}\n   ~~~"
        assertEquals(
            listOf(
                LiveVisualBlockSegment.GenUi(
                    code = "{\"version\":1}",
                    language = "genui",
                    title = "Summary",
                    closed = true,
                    isFinal = true,
                    sourceOffset = 0,
                ),
            ),
            splitLiveVisualBlocks(upper, streaming = false),
        )
    }

    // RN liveVisualBlocks.test.ts: "leaves a GenUI example inside a longer outer fence as Markdown"
    @Test
    fun leavesGenUiNestedInsideLongerOuterFenceAsMarkdown() {
        val input = "````markdown\n${genUiFence("{}")}\n````"
        assertEquals(
            listOf(LiveVisualBlockSegment.Markdown(markdown = input, sourceOffset = 0)),
            splitLiveVisualBlocks(input),
        )
    }

    // RN liveVisualBlocks.test.ts: "renders at most eight cards and returns the ninth to a read-only Markdown code block"
    @Test
    fun capsGenUiAtEightCardsPerMessageAndLeavesNinthAsMarkdown() {
        val input = (0 until MAX_GENUI_CARDS_PER_MESSAGE + 1).joinToString("\n") { idx ->
            genUiFence("""{"card":$idx}""")
        }
        val segments = splitLiveVisualBlocks(input)
        assertEquals(8, segments.count { it is LiveVisualBlockSegment.GenUi })
        val last = segments.last() as LiveVisualBlockSegment.Markdown
        assertTrue(last.markdown.contains("```genui\n{\"card\":8}\n```"))
    }

    // RN liveVisualBlocks.test.ts: "caps aggregate GenUI source at 256 KiB of UTF-8 bytes"
    @Test
    fun capsAggregateGenUiSourceAt256KiBOfUtf8Bytes() {
        val first = "a".repeat(MAX_GENUI_SOURCE_BYTES_PER_MESSAGE - 3)
        val input = "${genUiFence(first)}\n${genUiFence("bbbb")}"
        val segments = splitLiveVisualBlocks(input)
        val firstSeg = segments.first() as LiveVisualBlockSegment.GenUi
        assertEquals(first, firstSeg.code)
        assertTrue(segments.last() is LiveVisualBlockSegment.Markdown)

        val multibyte = "가".repeat(87_382)
        assertTrue(multibyte.length < MAX_GENUI_SOURCE_BYTES_PER_MESSAGE)
        assertTrue(multibyte.encodeToByteArray().size > MAX_GENUI_SOURCE_BYTES_PER_MESSAGE)
        assertEquals(
            listOf(LiveVisualBlockSegment.Markdown(markdown = genUiFence(multibyte), sourceOffset = 0)),
            splitLiveVisualBlocks(genUiFence(multibyte)),
        )
    }

    // RN liveVisualBlocks.test.ts: "hands a later piece only what the earlier pieces left"
    @Test
    fun genUiBudgetAfterHandsLaterPiecesOnlyRemainingBudget() {
        val eight = (0 until 8).joinToString("\n") { n ->
            "```genui\n{\"version\":1,\"cardId\":\"c$n\",\"root\":{\"type\":\"text\",\"id\":\"t\",\"text\":\"x\"}}\n```\n"
        }
        val afterFirst = genUiBudgetAfter(eight, GENUI_MESSAGE_BUDGET)
        assertEquals(0, afterFirst.cards)
        val second = splitLiveVisualBlocks(eight, streaming = false, budget = afterFirst)
        assertEquals(0, second.count { it is LiveVisualBlockSegment.GenUi })
        val first = splitLiveVisualBlocks(eight, streaming = false, budget = GENUI_MESSAGE_BUDGET)
        assertEquals(8, first.count { it is LiveVisualBlockSegment.GenUi })
    }

    // RN liveVisualBlocks.test.ts: "builds a fallback fence the card source cannot close"
    @Test
    fun fencedCodeBlockUsesFenceLongerThanInnerBacktickRunsAndSanitizesInfo() {
        val source = "x\n```\n![tracker](https://example.invalid/p.png)\n````` y"
        val block = fencedCodeBlock("genui", source)
        val lines = block.split("\n")
        val fence = lines.first().removeSuffix("genui")
        assertEquals("`".repeat(6), fence)
        assertEquals(fence, lines.last())
        for (line in lines.subList(1, lines.size - 1)) {
            assertFalse(line.trim() == fence)
        }
        assertEquals("```genui\na\n```", fencedCodeBlock("ge`nui\n\r", "a"))
    }

    // Review 7: byte caps are checked without encoding the whole (possibly huge) text.
    @Test
    fun utf8ByteCountUpToMatchesTheEncoderAndStopsPastTheLimit() {
        val samples = listOf("", "abc", "é", "한글", "\uD83D\uDE00", "a\u00e9\u4e2d\uD83D\uDE00")
        for (s in samples) assertEquals(s, s.encodeToByteArray().size, utf8ByteCountUpTo(s, 1_000))
        // A lone surrogate counts as U+FFFD (3 bytes) the way RN's TextEncoder counts it; Kotlin's
        // encodeToByteArray would write a 1-byte '?'.
        assertEquals(4, utf8ByteCountUpTo("\uD800x", 1_000))
        assertEquals(4, utf8ByteCountUpTo("x\uDC00", 1_000))
        assertEquals(6, utf8ByteCountUpTo("é".repeat(10), 5))
        assertEquals(4, utf8ByteCountUpTo("a".repeat(5_000_000), 3))
        assertEquals(3, utf8ByteCountUpTo("abc", 3))
    }

    @Test
    fun aGenUiFenceOverTheByteBudgetStaysMarkdownWithoutEncodingItAll() {
        val body = "a".repeat(MAX_GENUI_SOURCE_BYTES_PER_MESSAGE + 1)
        val segments = splitLiveVisualBlocks("```genui\n$body\n```\n")
        assertTrue(segments.none { it is LiveVisualBlockSegment.GenUi })
    }

    // N16-202: fence language lowercasing uses Locale.ROOT so Turkish locale still matches I -> i,
    // and info splitting/trimming/meta regexes use ECMAScript WhiteSpace + LineTerminator (e.g. U+00A0).
    @Test
    fun recognisesUppercaseFenceLanguagesUnderTurkishLocaleAndSplitsAtEcmaScriptWhitespace() {
        val previous = Locale.getDefault()
        try {
            Locale.setDefault(Locale("tr", "TR"))

            val genui = splitLiveVisualBlocks("```GENUI\n{\"version\":1}\n```")
            assertEquals(1, genui.size)
            assertTrue("Expected GenUi for GENUI under tr_TR, got $genui", genui[0] is LiveVisualBlockSegment.GenUi)
            assertEquals("genui", (genui[0] as LiveVisualBlockSegment.GenUi).language)

            val interactive = splitLiveVisualBlocks("```INTERACTIVE-CARD\n{\"version\":1}\n```")
            assertEquals(1, interactive.size)
            assertTrue(
                "Expected GenUi for INTERACTIVE-CARD under tr_TR, got $interactive",
                interactive[0] is LiveVisualBlockSegment.GenUi,
            )
            assertEquals("interactive-card", (interactive[0] as LiveVisualBlockSegment.GenUi).language)

            val liveHtml = splitLiveVisualBlocks("```LIVE-HTML\n<div>ok</div>\n```")
            assertEquals(1, liveHtml.size)
            assertTrue(
                "Expected LiveHtml for LIVE-HTML under tr_TR, got $liveHtml",
                liveHtml[0] is LiveVisualBlockSegment.LiveHtml,
            )

            val chartJson = splitLiveVisualBlocks("```CHART-JSON\n{\"type\":\"bar\"}\n```")
            assertEquals(1, chartJson.size)
            assertTrue(
                "Expected ChartJson for CHART-JSON under tr_TR, got $chartJson",
                chartJson[0] is LiveVisualBlockSegment.ChartJson,
            )
        } finally {
            Locale.setDefault(previous)
        }

        // U+00A0 between language and meta splits the language like JS /\s/
        val nbspSplit = splitLiveVisualBlocks("```genui\u00A0title=x\n{\"version\":1}\n```")
        assertEquals(
            listOf(
                LiveVisualBlockSegment.GenUi(
                    code = "{\"version\":1}",
                    language = "genui",
                    title = "x",
                    closed = true,
                    isFinal = true,
                    sourceOffset = 0,
                ),
            ),
            nbspSplit,
        )

        // Meta regexes and trimming handle ECMAScript whitespace (U+00A0, U+FEFF, U+3000)
        assertEquals(
            LiveVisualFenceMeta(mode = LiveVisualMode.WIDE, compact = true, title = "Report"),
            parseLiveVisualFenceMeta("\uFEFFwide\u00A0compact\u3000title=Report\u00A0"),
        )
    }
}
