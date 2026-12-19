package si.goat.mobile.features.richcontent.media

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class DelimitedPreviewParserTest {

    @Test
    fun attachmentDelimiter_detectsCsvAndTsvRespectingDefiniteMime() {
        assertEquals(',', attachmentDelimiter("data.csv", "text/csv"))
        assertEquals(',', attachmentDelimiter("data.csv", "text/plain"))
        assertEquals(',', attachmentDelimiter("export", "text/csv; charset=utf-8"))
        assertEquals('\t', attachmentDelimiter("rows.tsv", "text/tab-separated-values"))
        assertEquals('\t', attachmentDelimiter("rows.TSV", "application/octet-stream"))
        assertNull(attachmentDelimiter("fake.csv", "application/json"))
        assertNull(attachmentDelimiter("notes.txt", "text/plain"))
    }

    @Test
    fun parseDelimitedPreview_handlesQuotesEscapesBomAndCrlf() {
        val raw = "\uFEFFName,Note\r\n\"Ada, Lovelace\",\"Said \"\"hello\"\"\"\r\nBob,Plain"
        val table = parseDelimitedPreview(raw, ',')
        assertFalse(table.truncated)
        assertEquals(
            listOf(
                listOf("Name", "Note"),
                listOf("Ada, Lovelace", "Said \"hello\""),
                listOf("Bob", "Plain"),
            ),
            table.rows,
        )
    }

    @Test
    fun parseDelimitedPreview_enforcesRowColumnAndCellLimits() {
        val rowsText = (1..5).joinToString("\n") { i -> "c1_$i,c2_$i,c3_$i" }
        val table = parseDelimitedPreview(
            text = rowsText,
            delimiter = ',',
            maxRows = 3,
            maxColumns = 2,
            maxCellLength = 4,
        )
        assertTrue(table.truncated)
        assertEquals(3, table.rows.size)
        assertEquals(listOf("c1_1", "c2_1"), table.rows[0])
    }

    @Test
    fun parseDelimitedPreview_marksUnclosedQuoteAsTruncated() {
        val table = parseDelimitedPreview("a,b\n1,\"unclosed", ',')
        assertTrue(table.truncated)
        assertEquals(2, table.rows.size)
        assertEquals(listOf("1", "unclosed"), table.rows[1])
    }

    @Test
    fun decodeTextPreview_truncatesCleanlyWithoutSplittingUtf8Sequence() {
        val shortBytes = "hello world".toByteArray(Charsets.UTF_8)
        val shortPreview = decodeTextPreview(shortBytes, maxBytes = 64)
        assertFalse(shortPreview.truncated)
        assertEquals("hello world", shortPreview.text)

        // Each Korean Hangul syllable is 3 UTF-8 bytes ("가나다" = 9 bytes).
        val koreanBytes = "가나다".toByteArray(Charsets.UTF_8)
        val cutPreview = decodeTextPreview(koreanBytes, maxBytes = 5)
        assertTrue(cutPreview.truncated)
        // Must cleanly cut at byte 3 ("가"), not produce a replacement char U+FFFD.
        assertEquals("가", cutPreview.text)
    }
}
