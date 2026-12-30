package si.goat.mobile.features.richcontent.genui

import java.io.File
import java.security.MessageDigest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/**
 * The contract's shared zero-egress vectors (crates/goat2-contracts/src/genui/text_vectors.json at goat2 6c9e189b4f,
 * #6768), copied byte for byte to app/src/test/resources/genui/text_vectors.json. The Rust and TypeScript suites pin the
 * same SHA-256 and counts, so a later contract change shows up here as a failure.
 */
class GenUiContractTextVectorsTest {
    private val pinnedSha256 = "6aacdcd8957cc78a13c9fa1bb8d0e597f82a321e1b453732dc47975252c0ae72"

    private fun vectorFile(): File = listOf(
        File("src/test/resources/genui/text_vectors.json"),
        File("app/src/test/resources/genui/text_vectors.json"),
        File("apps/mobile-android/app/src/test/resources/genui/text_vectors.json"),
    ).firstOrNull { it.isFile } ?: error("text_vectors.json not found from user.dir=" + System.getProperty("user.dir"))

    private fun vectors(): GenUiJsonValue.Obj =
        parseStrictGenUiJson(vectorFile().readText(Charsets.UTF_8), maxBytes = Int.MAX_VALUE) as GenUiJsonValue.Obj

    private fun items(name: String): List<GenUiJsonValue> = (vectors().entries.getValue(name) as GenUiJsonValue.Arr).items

    private fun jsonString(value: String): String = buildString {
        append('"')
        for (c in value) {
            when {
                c == '"' -> append("\\\"")
                c == '\\' -> append("\\\\")
                c.code < 0x20 -> append("\\u" + c.code.toString(16).padStart(4, '0'))
                else -> append(c)
            }
        }
        append('"')
    }

    private fun cardWithTitle(title: String) =
        parseGenUiCard("{\"version\":1,\"cardId\":\"c\",\"title\":" + jsonString(title) + ",\"root\":{\"type\":\"divider\",\"id\":\"d\"}}")

    @Test
    fun theVectorFileIsThePinnedOne() {
        val digest = MessageDigest.getInstance("SHA-256").digest(vectorFile().readBytes())
        assertEquals(pinnedSha256, digest.joinToString("") { "%02x".format(it) })
        assertEquals(52, items("text").size)
        assertEquals(12, items("paths").size)
        assertEquals(25, items("whitespace").size)
    }

    @Test
    fun textVectorsMatchTheContract() {
        for (vector in items("text")) {
            val entries = (vector as GenUiJsonValue.Obj).entries
            val text = (entries.getValue("text") as GenUiJsonValue.Str).value
            val blocked = (entries.getValue("blocked") as GenUiJsonValue.Bool).value
            val result = cardWithTitle(text)
            if (blocked) {
                assertTrue("must be blocked: " + text, result is GenUiParseResult.Failure)
                assertEquals(text, "egress_or_script_blocked", (result as GenUiParseResult.Failure).code)
            } else {
                assertTrue("must pass: " + text + " got " + result, result is GenUiParseResult.Ok)
            }
        }
    }

    @Test
    fun pathVectorsMatchTheContract() {
        for (vector in items("paths")) {
            val entries = (vector as GenUiJsonValue.Obj).entries
            val path = (entries.getValue("path") as GenUiJsonValue.Str).value
            val ok = (entries.getValue("ok") as GenUiJsonValue.Bool).value
            val accepted = try {
                validateGenUiRelativePath(path)
                true
            } catch (e: GenUiValidationException) {
                false
            }
            assertEquals(path, ok, accepted)
        }
        validateGenUiRelativePath("\u00e9".repeat(256))
        try {
            validateGenUiRelativePath("\u00e9".repeat(257))
            fail("257 two-byte characters exceed 512 UTF-8 bytes")
        } catch (expected: GenUiValidationException) {
        }
    }

    @Test
    fun textLengthCountsCharacters() {
        val smile = String(Character.toChars(0x1F642))
        assertTrue(cardWithTitle(smile.repeat(MAX_STRING_CHARS)) is GenUiParseResult.Ok)
        assertEquals("string_too_long", (cardWithTitle(smile.repeat(MAX_STRING_CHARS + 1)) as GenUiParseResult.Failure).code)
    }

    @Test
    fun everyUnicodeWhiteSpaceScalarIsAProtocolRelativeBoundary() {
        val listed = items("whitespace").map { (it as GenUiJsonValue.Num).exactInt!!.toInt() }
        assertEquals(listed, GENUI_WHITE_SPACE_SCALARS.sorted())
        for (scalar in listed) {
            val ws = String(Character.toChars(scalar))
            val blocked = cardWithTitle(ws + "//evil.example")
            assertEquals("U+" + scalar.toString(16), "egress_or_script_blocked", (blocked as? GenUiParseResult.Failure)?.code)
            assertTrue("U+" + scalar.toString(16), cardWithTitle("note" + ws + "// comment") is GenUiParseResult.Ok)
        }
    }

    /** Read from the contract itself, so a new vector of the Rust and TypeScript suites also runs here. */
    @Test
    fun repeatedIdentifiersMatchTheContract() {
        val path = "crates/goat2-contracts/src/genui/unique_vectors.json"
        val file = generateSequence(File("").absoluteFile) { it.parentFile }.map { File(it, path) }.first { it.isFile }
        val vectors = (parseStrictGenUiJson(file.readText(Charsets.UTF_8), maxBytes = Int.MAX_VALUE) as GenUiJsonValue.Arr).items.map { (it as GenUiJsonValue.Obj).entries }
        assertTrue(vectors.isNotEmpty())
        for (vector in vectors) {
            val refused = runCatching { parseGenUiNode(vector.getValue("root"), 1, NodeCounter(), emptyMap()) }.exceptionOrNull()
            assertEquals(vector["name"].toString(), (vector["code"] as? GenUiJsonValue.Str)?.value, refused?.let { (it as GenUiValidationException).code })
        }
    }
}
