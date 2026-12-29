package si.goat.mobile.ui.features.thread

import android.os.Looper
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.After
import org.junit.Before
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.features.richcontent.livehtml.GenUiBudget
import si.goat.mobile.features.richcontent.markdown.RichMarkdownBlockCache
import si.goat.mobile.features.richcontent.markdown.StreamingRichMarkdownParser
import si.goat.mobile.features.richcontent.markdown.parseRichBlocks
import si.goat.mobile.features.threads.detail.onThreadFeedListComposeForTests
import si.goat.mobile.features.threads.detail.onWorkLabelLineComposeForTests

/** A streamed Markdown document reads the same as the whole one, and its cache stays bounded. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ThreadPerfE120HzTest {

    @Before
    fun resetMainDispatcher() {
        Dispatchers.resetMain()
    }

    @After
    fun cleanup() {
        onThreadFeedListComposeForTests = null
        onWorkLabelLineComposeForTests = null
        Dispatchers.resetMain()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
    }

    @Test
    fun richMarkdownDocumentCrossScrollLruAndAppendOnlyStreamingPrefixFreeze() {
        // 1. Cross-scroll LRU cache hits in O(1) across 120 recycles and stays bounded.
        RichMarkdownBlockCache.clearForTests()
        val doc = """
            ## Release Summary
            Paragraph with **bold** and `code`.

            - First bullet
            - Second bullet

            ```kotlin
            fun run() = 42
            ```
        """.trimIndent()
        val first = RichMarkdownBlockCache.getOrParse(doc)
        repeat(120) {
            assertEquals(first, RichMarkdownBlockCache.getOrParse(doc))
        }
        assertEquals(1L, RichMarkdownBlockCache.parseCount)

        repeat(RichMarkdownBlockCache.MAX_ENTRIES + 40) { i ->
            RichMarkdownBlockCache.getOrParse("Unique cached paragraph #$i")
        }
        assertTrue(
            "RichMarkdownBlockCache must stay bounded to <= ${RichMarkdownBlockCache.MAX_ENTRIES}",
            RichMarkdownBlockCache.cachedEntryCountForTests() <= RichMarkdownBlockCache.MAX_ENTRIES,
        )

        // 2. Append-only streaming prefix freeze matches parseRichBlocks identically in O(L) work.
        val fullStreamingMarkdown = buildString {
            repeat(30) { idx ->
                append("## Section $idx\n\n")
                append("Paragraph $idx explaining streaming optimization with `inline` and **bold** text.\n\n")
                if (idx == 5) {
                    append("```kotlin\nfun partA() {\n\n    println(\"blank line inside fence\")\n}\n```\n\n")
                }
                if (idx == 10) {
                    append("$$\n\\frac{a}{b}\n\n+ c\n$$\n\n")
                }
                if (idx == 15) {
                    append("<details>\n<summary>Logs</summary>\n\nClose with `</details>`.\n\n<!-- </details> -->\n\nInside fold paragraph\n\n</details>\n\n")
                }
                if (idx == 18) {
                    append("<details><!--\nmultiline comment\n-->\n<summary>Commented</summary>\n\nStill inside fold\n\n</details>\n\n")
                }
                if (idx == 20) {
                    append("::artifact-template{artifact_kind=\"document\" display_name=\"Spec\" skill_directory=\"/skills/doc\" skill_name=\"artifact-template-doc\"}\n\n")
                }
                if (idx == 22 || idx == 24 || idx == 26) {
                    append("```genui\n{\"title\":\"Card $idx\"}\n```\n\n")
                }
            }
            append("Final active streaming tail line")
        }

        val testBudget = GenUiBudget(cards = 2, bytes = 4_096)
        val parser = StreamingRichMarkdownParser(initialBudget = testBudget)
        val chunkCount = 80
        var naiveTotalChars = 0L
        var latestDoc = parser.update("")
        for (step in 1..chunkCount) {
            val end = ((fullStreamingMarkdown.length.toLong() * step) / chunkCount).toInt()
            val prefix = fullStreamingMarkdown.substring(0, end)
            naiveTotalChars += prefix.length
            latestDoc = parser.update(prefix)
        }

        val expectedBlocks = parseRichBlocks(fullStreamingMarkdown, streaming = true, genUiBudget = testBudget)
        assertEquals(
            "Streaming prefix freeze must produce identical blocks, sourceOffsets & GenUiBudget to full parseRichBlocks",
            expectedBlocks,
            latestDoc.blocks,
        )
        assertTrue(
            "Streaming prefix freeze must advance frozenLength past completed blocks",
            parser.frozenLengthForTests > fullStreamingMarkdown.length / 2,
        )
        assertTrue(
            "Streaming prefix freeze must eliminate O(L^2) re-parsing (parsed=${parser.totalParsedCharsForTests}, naive=$naiveTotalChars)",
            parser.totalParsedCharsForTests * 4 < naiveTotalChars,
        )

        // Non-append edit resets cleanly and stays exact.
        val replaced = "# Replaced\n\nFresh body"
        assertEquals(parseRichBlocks(replaced, streaming = true), parser.update(replaced).blocks)
    }
}
