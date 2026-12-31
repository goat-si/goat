package si.goat.mobile.features.richcontent.markdown

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.random.Random

/**
 * Review 10: java.util.regex recurses once per repetition of a group, so these patterns overflowed a thread stack on a
 * long line. Their replacements are iterative; each is compared with the old
 * pattern on random input and run on 200,000-character lines on a 1 MiB stack.
 */
class MarkdownRecursionFreeScannersTest {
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
        val pathAlphabet = listOf("a", "Z", "1", " ", "/", ":", ".", "-", "@", "$", "(", "]", "_", "+", "#", "\u00e9", "\u0301", "\uD835\uDC00", "\u4e2d", "\u2163", "%", "\t")
        repeat(60_000) {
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
            assertTrue(looksLikeRelativeFilePath("a- ".repeat(n / 3) + "b/c.kt"))
            assertTrue(!looksLikeRelativeFilePath("a- ".repeat(n / 3) + "b"))
            assertTrue(looksLikeRelativeFileName("a- ".repeat(n / 3) + "b.kt:12"))
            assertTrue(!looksLikeRelativeFileName("a- ".repeat(n / 3)))
        }
    }
}
