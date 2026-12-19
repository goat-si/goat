package si.goat.mobile.features.richcontent.media

import android.graphics.Bitmap
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.util.concurrent.atomic.AtomicInteger
import java.util.zip.Deflater

@OptIn(ExperimentalCoroutinesApi::class)
class PdfLinkAnnotationReaderTest {

    @Test
    fun extractPdfPageLinks_plainObjects_extractsUriLinkAndConvertsCoordinatesToTopLeft() {
        val pdf = buildClassicPdf(
            objects = listOf(
                1 to "<< /Type /Catalog /Pages 2 0 R >>",
                2 to "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                3 to "<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>",
                4 to "<< /Type /Annot /Subtype /Link /Rect [100 692 300 722] /A << /S /URI /URI (https://example.com/docs) >> >>",
            ),
            rootObjNum = 1,
        )

        val linksByPage = extractPdfPageLinks(pdf)
        assertEquals(setOf(0), linksByPage.keys)
        val links = linksByPage[0].orEmpty()
        assertEquals(1, links.size)
        assertEquals("https://example.com/docs", links[0].uri)
        assertEquals(1, links[0].bounds.size)
        val rect = links[0].bounds[0]
        assertEquals(100f, rect.left, 0.01f)
        assertEquals(70f, rect.top, 0.01f)
        assertEquals(300f, rect.right, 0.01f)
        assertEquals(100f, rect.bottom, 0.01f)
    }

    @Test
    fun extractPdfPageLinks_flateObjectStream_extractsCompressedLinkAndActionObjects() {
        val annotObj = "<< /Type /Annot /Subtype /Link /Rect [50 700 250 740] /A 5 0 R >>"
        val actionObj = "<< /S /URI /URI (https://goat.si/guide_(v2)) >>"
        val header = "4 0 5 ${annotObj.length + 1} "
        val rawObjStm = (header + annotObj + "\n" + actionObj).toByteArray(Charsets.ISO_8859_1)
        val compressed = deflateZlib(rawObjStm)

        val out = ByteArrayOutputStream()
        fun writeAscii(s: String) = out.write(s.toByteArray(Charsets.ISO_8859_1))

        writeAscii("%PDF-1.5\n")
        writeAscii("1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n")
        writeAscii("2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n")
        writeAscii("3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Annots [4 0 R] >>\nendobj\n")
        writeAscii(
            "6 0 obj\n<< /Type /ObjStm /N 2 /First ${header.length} /Filter /FlateDecode /Length ${compressed.size} >>\nstream\n",
        )
        out.write(compressed)
        writeAscii("\nendstream\nendobj\n")
        writeAscii("trailer\n<< /Root 1 0 R >>\n%%EOF\n")

        val linksByPage = extractPdfPageLinks(out.toByteArray())
        val page0 = linksByPage[0].orEmpty()
        assertEquals(1, page0.size)
        assertEquals("https://goat.si/guide_(v2)", page0[0].uri)
        val rect = page0[0].bounds.single()
        assertEquals(50f, rect.left, 0.01f)
        assertEquals(60f, rect.top, 0.01f)
        assertEquals(250f, rect.right, 0.01f)
        assertEquals(100f, rect.bottom, 0.01f)
    }

    @Test
    fun extractPdfPageLinks_twoPageNestedTree_preservesPageTreeOrderAndIgnoresUnsafeActions() {
        // Deliberately order Page 2 (obj 4) before Page 1 (obj 5) in file bytes while /Kids puts 5 then 4.
        val pdf = buildClassicPdf(
            objects = listOf(
                1 to "<< /Type /Catalog /Pages 2 0 R >>",
                2 to "<< /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 /MediaBox [0 0 600 800] >>",
                3 to "<< /Type /Pages /Parent 2 0 R /Kids [5 0 R] /Count 1 >>",
                4 to "<< /Type /Page /Parent 2 0 R /Annots [8 0 R] >>",
                5 to "<< /Type /Page /Parent 3 0 R /Annots [6 0 R 7 0 R 9 0 R 10 0 R 11 0 R] >>",
                6 to "<< /Type /Annot /Subtype /Link /Rect [10 750 110 780] /A << /S /URI /URI (../second.pdf#page=2) >> >>",
                7 to "<< /Type /Annot /Subtype /Link /Rect [10 700 110 730] /A << /S /JavaScript /JS (app.alert(1)) >> >>",
                8 to "<< /Type /Annot /Subtype /Link /Rect [20 100 220 140] /A << /S /URI /URI <68747470733A2F2F6578616D706C652E636F6D2F7032> >> >>",
                9 to "<< /Type /Annot /Subtype /Link /Rect [10 650 110 680] /A << /S /Launch /F (cmd.exe) >> >>",
                10 to "<< /Type /Annot /Subtype /Link /Rect [10 600 110 630] /A << /S /GoTo /D [4 0 R /Fit] >> >>",
                11 to "<< /Type /Annot /Subtype /Text /Rect [10 550 110 580] /Contents (Note) >>",
            ),
            rootObjNum = 1,
        )

        val linksByPage = extractPdfPageLinks(pdf)
        assertEquals(setOf(0, 1), linksByPage.keys)

        val page0 = linksByPage[0].orEmpty()
        assertEquals(1, page0.size)
        assertEquals("../second.pdf#page=2", page0[0].uri)
        assertEquals(PdfPageRect(10f, 20f, 110f, 50f), page0[0].bounds.single())

        val page1 = linksByPage[1].orEmpty()
        assertEquals(1, page1.size)
        assertEquals("https://example.com/p2", page1[0].uri)
        assertEquals(PdfPageRect(20f, 660f, 220f, 700f), page1[0].bounds.single())
    }

    @Test
    fun extractPdfPageLinks_encryptedDocument_returnsEmptyMap() {
        val classicEncrypted = buildClassicPdf(
            objects = listOf(
                1 to "<< /Type /Catalog /Pages 2 0 R >>",
                2 to "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 600 800] >>",
                3 to "<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>",
                4 to "<< /Type /Annot /Subtype /Link /Rect [10 10 100 50] /A << /S /URI /URI (https://example.com) >> >>",
                5 to "<< /Filter /Standard /V 2 /R 3 >>",
            ),
            rootObjNum = 1,
            extraTrailerEntries = "/Encrypt 5 0 R",
        )
        assertTrue(extractPdfPageLinks(classicEncrypted).isEmpty())

        val xrefEncrypted = (
            "%PDF-1.5\n" +
                "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n" +
                "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 600 800] >>\nendobj\n" +
                "3 0 obj\n<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>\nendobj\n" +
                "4 0 obj\n<< /Type /Annot /Subtype /Link /Rect [10 10 100 50] /A << /S /URI /URI (https://example.com) >> >>\nendobj\n" +
                "9 0 obj\n<< /Type /XRef /Root 1 0 R /Encrypt 5 0 R /Length 0 >>\nstream\n\nendstream\nendobj\n" +
                "%%EOF\n"
            ).toByteArray(Charsets.ISO_8859_1)
        assertTrue(extractPdfPageLinks(xrefEncrypted).isEmpty())
    }

    @Test
    fun extractPdfPageLinks_truncatedOrGarbageInput_returnsEmptyMapWithoutThrowing() {
        val samples = listOf(
            ByteArray(0),
            "not a pdf at all".toByteArray(),
            "%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages".toByteArray(),
            "%PDF-1.7\n1 0 obj\n<<<<<<<<<<<".toByteArray(),
            ByteArray(256) { (it * 31).toByte() },
        )
        for (sample in samples) {
            assertTrue(extractPdfPageLinks(sample).isEmpty())
        }
    }

    @Test
    fun extractPdfPageLinks_hugeDeclaredLengthAndZipBombAndCycles_stayBoundedAndDoNotThrow() {
        // 1. Huge declared /Length (999_999_999) on a stream: must never allocate or crash.
        val hugeLengthPdf = (
            "%PDF-1.5\n" +
                "1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n" +
                "2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 600 800] >>\nendobj\n" +
                "3 0 obj\n<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>\nendobj\n" +
                "4 0 obj\n<< /Type /Annot /Subtype /Link /Rect [10 700 100 740] /A << /S /URI /URI (https://safe.example/after) >> >>\nendobj\n" +
                "5 0 obj\n<< /Type /ObjStm /N 1 /First 4 /Filter /FlateDecode /Length 999999999 >>\nstream\nnot-valid-zlib\nendstream\nendobj\n" +
                "trailer\n<< /Root 1 0 R >>\n%%EOF\n"
            ).toByteArray(Charsets.ISO_8859_1)
        val hugeLengthLinks = extractPdfPageLinks(hugeLengthPdf)
        assertEquals(listOf("https://safe.example/after"), hugeLengthLinks[0].orEmpty().map { it.uri })

        // 2. Truncated huge declared /Length with no endstream at all: must terminate cleanly.
        val truncatedHugeLength = (
            "%PDF-1.5\n" +
                "5 0 obj\n<< /Type /ObjStm /N 1 /First 4 /Filter /FlateDecode /Length 999999999 >>\nstream\nabcdef"
            ).toByteArray(Charsets.ISO_8859_1)
        assertTrue(extractPdfPageLinks(truncatedHugeLength).isEmpty())

        // 3. Flate zip bomb expanding past PDF_LINK_MAX_STREAM_INFLATED_BYTES (tiny compressed payload).
        val bombRaw = ByteArray(PDF_LINK_MAX_STREAM_INFLATED_BYTES + 65_536) { ' '.code.toByte() }
        val bombCompressed = deflateZlib(bombRaw)
        assertTrue("compressed bomb should be tiny", bombCompressed.size < 32_768)
        val bombOut = ByteArrayOutputStream()
        fun writeBomb(s: String) = bombOut.write(s.toByteArray(Charsets.ISO_8859_1))
        writeBomb("%PDF-1.5\n")
        writeBomb("1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n")
        writeBomb("2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 600 800] >>\nendobj\n")
        writeBomb("3 0 obj\n<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>\nendobj\n")
        writeBomb(
            "6 0 obj\n<< /Type /ObjStm /N 1 /First 4 /Filter /FlateDecode /Length ${bombCompressed.size} >>\nstream\n",
        )
        bombOut.write(bombCompressed)
        writeBomb("\nendstream\nendobj\n")
        writeBomb("trailer\n<< /Root 1 0 R >>\n%%EOF\n")
        assertTrue(extractPdfPageLinks(bombOut.toByteArray()).isEmpty())

        // 4. Cyclic page tree: must terminate without StackOverflowError.
        val cyclicPdf = buildClassicPdf(
            objects = listOf(
                1 to "<< /Type /Catalog /Pages 2 0 R >>",
                2 to "<< /Type /Pages /Kids [2 0 R] /Count 1 >>",
            ),
            rootObjNum = 1,
        )
        assertTrue(extractPdfPageLinks(cyclicPdf).isEmpty())

        // 5. Deeply nested arrays exceeding PDF_LINK_MAX_DEPTH: must not throw StackOverflowError.
        val deepNest = "[".repeat(PDF_LINK_MAX_DEPTH + 40) + "]".repeat(PDF_LINK_MAX_DEPTH + 40)
        val deepPdf = buildClassicPdf(
            objects = listOf(
                1 to "<< /Type /Catalog /Pages 2 0 R /Extra $deepNest >>",
                2 to "<< /Type /Pages /Kids [] /Count 0 >>",
            ),
            rootObjNum = 1,
        )
        assertTrue(extractPdfPageLinks(deepPdf).isEmpty())
    }

    @Test
    fun sessionHolder_usesFallbackLinkReaderBelowApi35_onIoDispatcher() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val pdf = buildClassicPdf(
            objects = listOf(
                1 to "<< /Type /Catalog /Pages 2 0 R >>",
                2 to "<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 612 792] >>",
                3 to "<< /Type /Page /Parent 2 0 R /Annots [4 0 R] >>",
                4 to "<< /Type /Annot /Subtype /Link /Rect [50 692 250 742] /A << /S /URI /URI (https://example.com/fallback) >> >>",
            ),
            rootObjNum = 1,
        )
        val fallbackCalls = AtomicInteger(0)
        val holder = PdfSessionHolder(
            createTempFile = {
                object : PdfTempFile {
                    override fun writeBytes(bytes: ByteArray) = Unit
                    override fun delete() = Unit
                }
            },
            openDescriptor = {
                object : PdfDescriptor {
                    override fun close() = Unit
                }
            },
            openEngine = {
                object : PdfEngine {
                    override val pageCount: Int = 1
                    override fun openPage(index: Int): PdfPageResource = object : PdfPageResource {
                        override val width: Int = 612
                        override val height: Int = 792
                        override fun renderToBitmap(bitmap: Bitmap) = Unit
                        override fun extractLinks(): List<PdfPageLink> = emptyList()
                        override fun close() = Unit
                    }
                    override fun close() = Unit
                }
            },
            ioDispatcher = dispatcher,
            extractFallbackLinks = { bytes ->
                fallbackCalls.incrementAndGet()
                scanPdfPageLinks(bytes)
            },
        )

        var extracted: List<PdfPageLink> = emptyList()
        var incomplete = true
        holder.runWithSession(pdf) { session ->
            extracted = session.withPage(0) { page -> page.extractLinks() }.orEmpty()
            incomplete = session.linksIncomplete
        }
        assertEquals(1, fallbackCalls.get())
        assertEquals(false, incomplete)
        assertEquals(1, extracted.size)
        assertEquals("https://example.com/fallback", extracted[0].uri)
        assertEquals(PdfPageRect(50f, 50f, 250f, 100f), extracted[0].bounds.single())
    }

    @Test
    fun extractPdfPageLinks_arrayFilterIndirectLengthCropBoxRotateAndScanCap() {
        val annotObj = "<< /Type /Annot /Subtype /Link /Rect [10 20 110 60] /A << /S /URI /URI (https://example.com/rotated) >> >>"
        val header = "4 0 "
        val compressed = deflateZlib((header + annotObj).toByteArray(Charsets.ISO_8859_1))

        val out = ByteArrayOutputStream()
        fun writeAscii(s: String) = out.write(s.toByteArray(Charsets.ISO_8859_1))
        writeAscii("%PDF-1.5\n")
        writeAscii("1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n")
        writeAscii("2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 /MediaBox [0 0 600 800] >>\nendobj\n")
        writeAscii("3 0 obj\n<< /Type /Page /Parent 2 0 R /CropBox [0 0 400 500] /Rotate 90 /Annots [4 0 R] >>\nendobj\n")
        writeAscii("7 0 obj\n${compressed.size}\nendobj\n")
        writeAscii(
            "6 0 obj\n<< /Type /ObjStm /N 1 /First ${header.length} /Filter [/FlateDecode] /Length 7 0 R >>\nstream\n",
        )
        out.write(compressed)
        writeAscii("\nendstream\nendobj\n")
        writeAscii("trailer\n<< /Root 1 0 R >>\n%%EOF\n")
        val pdfBytes = out.toByteArray()

        val links = extractPdfPageLinks(pdfBytes)[0].orEmpty()
        assertEquals(1, links.size)
        assertEquals("https://example.com/rotated", links[0].uri)
        // Rotate 90 clockwise maps (ux0=10, ux1=110, uy0=20, uy1=60) -> left=20, top=10, right=60, bottom=110.
        assertEquals(PdfPageRect(20f, 10f, 60f, 110f), links[0].bounds.single())

        // Payload exceeding maxScanBytes returns empty immediately.
        assertTrue(extractPdfPageLinks(pdfBytes, maxScanBytes = pdfBytes.size - 1).isEmpty())
    }

    @Test
    fun sessionHolder_keepsPlatformLinkExtractionWhenFallbackDisabledForApi35Plus() = runTest {
        val dispatcher = StandardTestDispatcher(testScheduler)
        val platformLink = PdfPageLink(
            uri = "https://example.com/api35",
            bounds = listOf(PdfPageRect(1f, 2f, 30f, 40f)),
        )
        val holder = PdfSessionHolder(
            createTempFile = {
                object : PdfTempFile {
                    override fun writeBytes(bytes: ByteArray) = Unit
                    override fun delete() = Unit
                }
            },
            openDescriptor = {
                object : PdfDescriptor {
                    override fun close() = Unit
                }
            },
            openEngine = {
                object : PdfEngine {
                    override val pageCount: Int = 1
                    override fun openPage(index: Int): PdfPageResource = object : PdfPageResource {
                        override val width: Int = 612
                        override val height: Int = 792
                        override fun renderToBitmap(bitmap: Bitmap) = Unit
                        override fun extractLinks(): List<PdfPageLink> = listOf(platformLink)
                        override fun close() = Unit
                    }
                    override fun close() = Unit
                }
            },
            ioDispatcher = dispatcher,
            extractFallbackLinks = null,
        )

        var extracted: List<PdfPageLink> = emptyList()
        holder.runWithSession("%PDF-1.4\n%%EOF\n".toByteArray()) { session ->
            extracted = session.withPage(0) { it.extractLinks() }.orEmpty()
        }
        assertEquals(listOf(platformLink), extracted)
    }

    @Test
    fun extractPdfPageLinks_objectStreamEntriesSharingOneOffset_parseItOnceWithinTheDocumentBudget() {
        // 20,000 entries all pointing at one 4,096-item array: parsing each entry separately would build
        // about 82 million values from a small file.
        val bigArray = (0 until PDF_LINK_MAX_COLLECTION_ITEMS).joinToString(" ", prefix = "[", postfix = "]") { "0" }
        val header = (1..20_000).joinToString(" ") { "${it + 10} 0" } + " "
        val compressed = deflateZlib((header + bigArray).toByteArray(Charsets.ISO_8859_1))
        val out = ByteArrayOutputStream()
        fun writeAscii(s: String) = out.write(s.toByteArray(Charsets.ISO_8859_1))
        writeAscii("%PDF-1.5\n")
        writeAscii("1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n")
        writeAscii("2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n")
        writeAscii("3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] >>\nendobj\n")
        writeAscii(
            "6 0 obj\n<< /Type /ObjStm /N 20000 /First ${header.length} /Filter /FlateDecode /Length ${compressed.size} >>\nstream\n",
        )
        out.write(compressed)
        writeAscii("\nendstream\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n")

        val budget = PdfParseBudget()
        val links = extractPdfPageLinks(out.toByteArray(), budget = budget)

        assertTrue(links.isEmpty())
        // The array is parsed once: its items plus the few page objects, far below one copy per entry.
        assertTrue("parsed ${budget.values} values", budget.values < 2 * PDF_LINK_MAX_COLLECTION_ITEMS)
    }

    @Test
    fun parseBudget_stopsParsingOnceTheDocumentWideValueOrByteCapIsReached() {
        val values = PdfParseBudget(maxValues = 3, maxTokenBytes = 1_000)
        val parsedValues = runCatching { PdfByteCursor("[1 2 3 4]".toByteArray(), budget = values).readValue() }
        assertTrue(parsedValues.exceptionOrNull() is PdfBudgetExceeded)
        val bytes = PdfParseBudget(maxValues = 100, maxTokenBytes = 4)
        val parsedBytes = runCatching { PdfByteCursor("(hello)".toByteArray(), budget = bytes).readValue() }
        assertTrue(parsedBytes.exceptionOrNull() is PdfBudgetExceeded)
    }

    @Test
    fun scanPdfPageLinks_saysWhenItCouldNotReadTheWholeFile() {
        val plain = buildClassicPdf(
            listOf(
                1 to "<< /Type /Catalog /Pages 2 0 R >>",
                2 to "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
                3 to "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] >>",
            ),
            rootObjNum = 1,
        )
        // A readable file without links is complete: no notice.
        assertTrue(scanPdfPageLinks(plain).complete)
        // Encrypted, over the scan cap, or with an object stream in a filter the reader does not decode.
        assertEquals(false, scanPdfPageLinks(buildClassicPdf(listOf(1 to "<< /Type /Catalog /Pages 2 0 R >>"), 1, "/Encrypt 9 0 R")).complete)
        assertEquals(false, scanPdfPageLinks(plain, maxScanBytes = plain.size - 1).complete)
        val lzw = plain.toString(Charsets.ISO_8859_1).replace(
            "trailer",
            "6 0 obj\n<< /Type /ObjStm /N 1 /First 4 /Filter /LZWDecode /Length 8 >>\nstream\n12345678\nendstream\nendobj\ntrailer",
        ).toByteArray(Charsets.ISO_8859_1)
        assertEquals(false, scanPdfPageLinks(lzw).complete)
    }

    private fun buildClassicPdf(
        objects: List<Pair<Int, String>>,
        rootObjNum: Int,
        extraTrailerEntries: String = "",
    ): ByteArray {
        val sb = StringBuilder()
        sb.append("%PDF-1.4\n")
        for ((num, body) in objects) {
            sb.append("$num 0 obj\n$body\nendobj\n")
        }
        sb.append("trailer\n<< /Root $rootObjNum 0 R")
        if (extraTrailerEntries.isNotBlank()) {
            sb.append(' ').append(extraTrailerEntries)
        }
        sb.append(" >>\n%%EOF\n")
        return sb.toString().toByteArray(Charsets.ISO_8859_1)
    }

    private fun deflateZlib(input: ByteArray): ByteArray {
        val deflater = Deflater()
        deflater.setInput(input)
        deflater.finish()
        val out = ByteArrayOutputStream()
        val buf = ByteArray(4096)
        while (!deflater.finished()) {
            val n = deflater.deflate(buf)
            if (n > 0) out.write(buf, 0, n)
        }
        deflater.end()
        return out.toByteArray()
    }
}
