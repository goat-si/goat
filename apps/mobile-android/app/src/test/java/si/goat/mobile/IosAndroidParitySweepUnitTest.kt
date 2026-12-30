package si.goat.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.find.plainFindText

class IosAndroidParitySweepUnitTest {
    @Test
    fun plainFindTextStripsLinksLinearlyWithoutQuadraticBacktracking() {
        assertEquals("See docs and logo", plainFindText("See [docs](https://trygoat.ai) and ![logo](https://trygoat.ai/logo.png)"))
        val pathological = "![".repeat(10_000) + "tail"
        val startNs = System.nanoTime()
        val result = plainFindText(pathological)
        val elapsedMs = (System.nanoTime() - startNs) / 1_000_000L
        assertTrue(result.endsWith("tail"))
        assertTrue("Linear link strip took ${elapsedMs}ms (expected < 250ms)", elapsedMs < 250L)

        // Unmatched "[a](" repetitions must also stay O(N) without scanning to EOF repeatedly.
        val openParenFlood = "[a](".repeat(10_000) + "end"
        val start2Ns = System.nanoTime()
        val result2 = plainFindText(openParenFlood)
        val elapsed2Ms = (System.nanoTime() - start2Ns) / 1_000_000L
        assertTrue(result2.endsWith("end"))
        assertTrue("Linear link strip on [a]( flood took ${elapsed2Ms}ms (expected < 250ms)", elapsed2Ms < 250L)
    }

    @Test
    fun secretScannerRedactDetectedRemovesApiKeysAndPreservesSurroundingText() {
        val raw = "Use token ghp_1234567890abcdefghij1234567890 for deploy"
        assertTrue(si.goat.mobile.features.secrets.ComposerSecretScanner.detect(raw).isNotEmpty())
        val cleaned = si.goat.mobile.features.secrets.ComposerSecretScanner.redactDetected(raw)
        assertFalse("Secret must be stripped: $cleaned", cleaned.contains("ghp_"))
        assertTrue(cleaned.startsWith("Use token "))
        assertTrue(cleaned.endsWith(" for deploy"))
    }
}
