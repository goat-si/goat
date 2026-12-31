package si.goat.mobile.features.secrets

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

/** What Kotlin adds to the shared scanner. Its rules are tested in composer_subagent/secret_scan.rs. */
class ComposerSecretScannerTest {
    private val key = "s" + "k-" + "Ab1".repeat(8)

    @Test
    fun aKeyIsCutOutByUtf16OffsetsAlsoNextToHalfAnEmoji() {
        for (before in listOf("🐐 가 ", "\uD83D 가 ")) {
            val text = before + key + " 끝"
            val found = ComposerSecretScanner.detect(text).single()
            assertEquals(key, found.value)
            assertEquals(before.length, found.start)
            assertFalse(found.toString().contains(key))
            assertEquals(before + " 끝", ComposerSecretScanner.redactDetected(text))
        }
        assertEquals("a  b ", ComposerSecretScanner.redactDetected("a $key b $key"))
    }

    @Test
    fun maskAndNames() {
        assertEquals("s" + "k-••••1Ab1", ComposerSecretScanner.mask(key))
        assertEquals("••••", ComposerSecretScanner.mask("short-value"))
        assertEquals("••••long", ComposerSecretScanner.mask("my-own password is long"))
        assertEquals("API_KEY_2", ComposerSecretScanner.uniqueName("API_KEY", setOf("API_KEY")))
        val long = "A".repeat(64)
        assertEquals("A".repeat(62) + "_2", ComposerSecretScanner.uniqueName(long, setOf(long)))
        assertFalse(ComposerSecretScanner.isValidSecretName("MY_hunter2_KEY", "hunter2"))
    }
}
