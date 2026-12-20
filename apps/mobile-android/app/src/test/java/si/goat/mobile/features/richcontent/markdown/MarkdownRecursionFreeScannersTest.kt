package si.goat.mobile.features.richcontent.markdown

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.random.Random

/**
 * Review 10: java.util.regex recurses once per repetition of a group, so these patterns overflowed a thread stack on a
 * long line (20,000 '*' for the thematic break). Their replacements are iterative; each is compared with the old
 * pattern on random input and run on 200,000-character lines on a 1 MiB stack.
 */
class MarkdownRecursionFreeScannersTest {
    private val oldRule = Regex("^ {0,3}((?:\\*[ \\t]*){3,}|(?:-[ \\t]*){3,}|(?:_[ \\t]*){3,})$")
    private val oldOpenDetails = Regex("^ {0,3}<details\\b(?:[^>\"']|\"[^\"]*\"|'[^']*')*>", RegexOption.IGNORE_CASE)
    private val oldOpenDetailsTag = Regex("^<details\\b(?:[^>\"']|\"[^\"]*\"|'[^']*')*>", RegexOption.IGNORE_CASE)
    private val oldFilePath = Regex(
        "^(?:[\\p{L}\\p{M}\\p{N}._$+@()\\[\\]-]+(?: +[\\p{L}\\p{M}\\p{N}._$+@()\\[\\]-]+)*/)+" +
            "(?:[\\p{L}\\p{M}\\p{N}._$+@()\\[\\]-]+(?: +[\\p{L}\\p{M}\\p{N}._$+@()\\[\\]-]+)*(?::\\d+(?::\\d+|-\\d+)?)?)?$",
    )
    private val oldFileName = Regex(
        "^[\\p{L}\\p{M}\\p{N}._$+()\\[\\]-]+(?: +[\\p{L}\\p{M}\\p{N}._$+()\\[\\]-]+)*\\.[\\p{L}\\p{M}\\p{N}_-]+(?::\\d+(?::\\d+|-\\d+)?)?$",
    )

    private fun randomText(random: Random, alphabet: List<String>, maxLen: Int): String {
        val len = random.nextInt(maxLen + 1)
        return buildString { repeat(len) { append(alphabet[random.nextInt(alphabet.size)]) } }
    }

    @Test
    fun scannersMatchTheOldPatternsOnRandomInput() {
        val random = Random(7)
        val ruleAlphabet = listOf(" ", "\t", "*", "-", "_", "x", "\r")
        val detailsAlphabet = listOf(" ", "<", ">", "d", "e", "t", "a", "i", "l", "s", "D", "\"", "'", "x", "_", "1", "\u00e9")
        val pathAlphabet = listOf("a", "Z", "1", " ", "/", ":", ".", "-", "@", "$", "(", "]", "_", "+", "#", "\u00e9", "\u0301", "\uD835\uDC00", "\u4e2d", "\u2163", "%", "\t")
        repeat(60_000) {
            val line = randomText(random, ruleAlphabet, 10)
            assertEquals(line, oldRule.matches(line), isThematicBreakLine(line))
            val details = (if (random.nextBoolean()) "<details" else "") + randomText(random, detailsAlphabet, 10)
            assertEquals(details, oldOpenDetails.find(details) != null, openDetailsTagEnd(details, allowIndent = true) >= 0)
            assertEquals(details, oldOpenDetailsTag.find(details)?.range?.last?.plus(1) ?: -1, openDetailsTagEnd(details, allowIndent = false))
            val path = randomText(random, pathAlphabet, 9)
            assertEquals(path, oldFilePath.matches(path), looksLikeRelativeFilePath(path))
            assertEquals(path, oldFileName.matches(path), looksLikeRelativeFileName(path))
        }
    }

    private fun onSmallStack(block: () -> Unit) {
        var error: Throwable? = null
        val thread = Thread(null, { try { block() } catch (e: Throwable) { error = e } }, "small-stack", 1L shl 20)
        thread.start()
        thread.join()
        error?.let { throw AssertionError("failed on a 1 MiB stack", it) }
    }

    @Test
    fun longLinesNeedNoDeepStack() {
        val n = 200_000
        onSmallStack {
            assertTrue(isThematicBreakLine("*".repeat(n)))
            assertTrue(!isThematicBreakLine("*".repeat(n) + "x"))
            assertTrue(isThematicBreakLine("- ".repeat(n / 2)))
            assertTrue(openDetailsTagEnd("<details " + "a".repeat(n) + ">", allowIndent = true) > 0)
            assertEquals(-1, openDetailsTagEnd("<details " + "\"a\" ".repeat(n / 4), allowIndent = false))
            assertTrue(looksLikeRelativeFilePath("a- ".repeat(n / 3) + "b/c.kt"))
            assertTrue(!looksLikeRelativeFilePath("a- ".repeat(n / 3) + "b"))
            assertTrue(looksLikeRelativeFileName("a- ".repeat(n / 3) + "b.kt:12"))
            assertTrue(!looksLikeRelativeFileName("a- ".repeat(n / 3)))
            assertNull(null)
        }
    }
}
