package si.goat.mobile.features.richcontent.genui

import java.io.File
import java.security.MessageDigest
import org.junit.Assert.assertEquals
import org.junit.Assert.fail
import org.junit.Test

/**
 * The contract's shared zero-egress vectors (crates/goat2-contracts/src/genui/text_vectors.json at goat2 6c9e189b4f,
 * #6768), copied byte for byte to app/src/test/resources/genui/text_vectors.json. The Rust and TypeScript suites pin the
 * same SHA-256 and counts, so a later contract change shows up here as a failure. The app checks only paths itself.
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

    @Test
    fun theVectorFileIsThePinnedOne() {
        val digest = MessageDigest.getInstance("SHA-256").digest(vectorFile().readBytes())
        assertEquals(pinnedSha256, digest.joinToString("") { "%02x".format(it) })
        assertEquals(52, items("text").size)
        assertEquals(12, items("paths").size)
        assertEquals(25, items("whitespace").size)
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
}
