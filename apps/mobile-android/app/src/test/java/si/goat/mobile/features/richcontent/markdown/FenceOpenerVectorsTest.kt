package si.goat.mobile.features.richcontent.markdown

import java.security.MessageDigest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.features.richcontent.code.openFenceCode
import si.goat.mobile.features.richcontent.genui.GenUiJsonValue
import si.goat.mobile.features.richcontent.genui.card.budgetedGenUiFenceOffsets
import si.goat.mobile.features.richcontent.genui.parseStrictGenUiJson
import si.goat.mobile.features.richcontent.livehtml.LiveVisualBlockSegment
import si.goat.mobile.features.richcontent.livehtml.splitLiveVisualBlocks

/** RN linearFenceScan.test.ts and packages/goat2-client/src/shared/fenceOpenerVectors.json at 262794c8b540. */
class FenceOpenerVectorsTest {
    private fun expand(text: GenUiJsonValue): String = when (text) {
        is GenUiJsonValue.Str -> text.value
        is GenUiJsonValue.Arr -> text.items.joinToString("") { part ->
            if (part is GenUiJsonValue.Str) part.value else {
                val (chunk, count) = (part as GenUiJsonValue.Arr).items
                (chunk as GenUiJsonValue.Str).value.repeat((count as GenUiJsonValue.Num).rawToken.toInt())
            }
        }
        else -> error("Expected string or repeat list")
    }

    @Test
    fun sharedOpenersPreserveRawInfoAndDistinguishCodeFromCommonMark() {
        val bytes = checkNotNull(javaClass.getResourceAsStream("/fenceOpenerVectors.json")).use { it.readBytes() }
        assertEquals(
            "81003f587bebc6707fc1eb2e2bb7fe7f0e0965404d8bb198f590af1c35c44437",
            MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) },
        )
        val root = parseStrictGenUiJson(bytes.decodeToString(), maxBytes = bytes.size) as GenUiJsonValue.Obj
        val vectors = (root.entries.getValue("vectors") as GenUiJsonValue.Arr).items
        assertEquals(15, vectors.size)
        for ((index, vector) in vectors.withIndex()) {
            val fields = (vector as GenUiJsonValue.Obj).entries
            val line = expand(fields.getValue("line"))
            val opener = fields.getValue("opener")
            val label = "vector $index"
            val match = MARKDOWN_FENCE_OPEN.matchEntire(line)
            if (opener == GenUiJsonValue.Null) {
                assertNull(label, match)
            } else {
                val expected = (opener as GenUiJsonValue.Obj).entries
                assertEquals(label, expand(expected.getValue("fence")), match?.groupValues?.get(1))
                assertEquals(label, expand(expected.getValue("info")), match?.groupValues?.get(2))
            }
            val opens = (fields.getValue("opens") as GenUiJsonValue.Bool).value
            val crlf = line.endsWith("\r")
            assertEquals("$label: a CRLF line end is no part of the opener", if (opens || crlf) "body" else null, openFenceCode("$line\nbody"))
            // The live parser strips CR from CRLF. A genui opener is itself the card.
            val markdown = "$line\n```genui\n{}\n```"
            val expectedOffsets = when {
                line == "```genui\r" || match?.groupValues?.get(2)?.trim() == "genui" -> listOf(0)
                opens -> emptyList()
                else -> listOf(line.length + 1)
            }
            val cards = splitLiveVisualBlocks(markdown).filterIsInstance<LiveVisualBlockSegment.GenUi>()
            val fences = parseRichBlocks(markdown).filterIsInstance<RichBlock.Fence>()
            assertEquals(label, expectedOffsets, cards.map { it.sourceOffset })
            // A lone CR ends the line for the core, so the card is code in the block of the opener.
            val loneCr = '\r' in line.dropLast(1)
            assertEquals(label, if (loneCr) emptyList() else expectedOffsets, fences.filter { it.budgetedGenUi }.map { it.sourceOffset })
            assertEquals(label, expectedOffsets.toSet(), budgetedGenUiFenceOffsets(markdown))
        }
    }

    @Test
    fun streamingCodeUsesJavaScriptLineTerminatorsAndTrim() {
        for (marker in listOf("```", "~~~")) {
            assertEquals("body", openFenceCode("${marker}a\u0085b\nbody"))
            assertEquals("body\n$marker\u0085", openFenceCode("$marker\nbody\n$marker\u0085"))
            assertNull(openFenceCode("$marker\nbody\n$marker\uFEFF"))
            for (separator in "\r\n\u2028\u2029") {
                val line = "${marker}a${separator}b"
                // RN splits the document at LF before testing each opener line.
                assertEquals(if (separator == '\n') "b\nbody" else null, openFenceCode("$line\nbody"))
            }
        }
    }
}
