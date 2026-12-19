package si.goat.mobile.features.richcontent.livehtml

import org.junit.Assert.assertEquals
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
}
