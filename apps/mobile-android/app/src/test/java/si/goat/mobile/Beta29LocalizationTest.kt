package si.goat.mobile

import java.io.File
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** No web page can end the app when its renderer is gone. */
class Beta29LocalizationTest {
    private val sources = root("src/main/java")

    private fun root(path: String): File =
        listOf(File(path), File("app/$path"), File("apps/mobile-android/app/$path")).first { it.isDirectory }

    /** All pages share one renderer process. Android ends the app when any page does not answer for its loss. */
    @Test
    fun everyWebPageAnswersWhenItsRendererIsGone() {
        var clients = 0
        sources.walkTopDown().filter { it.extension == "kt" }.forEach { file ->
            val code = file.readText()
            WEB_CLIENT.findAll(code).forEach { match ->
                clients++
                val body = block(code, code.indexOf('{', match.range.last))
                val answer = body.indexOf("override fun onRenderProcessGone(")
                assertTrue("${file.name} has a page that ends the app with its renderer", answer >= 0)
                val answerBody = block(body, body.indexOf('{', answer))
                assertTrue("${file.name} must return true", Regex("return true\\s*\\}$").containsMatchIn(answerBody))
                assertFalse("${file.name} must always return true", "return false" in answerBody || "super.onRenderProcessGone" in answerBody)
            }
            if (WEB_VIEW.containsMatchIn(code)) assertTrue("${file.name} opens a page without a client", "webViewClient = " in code)
        }
        assertTrue("The scan found $clients clients", clients >= 6)
    }

    private fun block(code: String, open: Int): String {
        var depth = 0
        for (index in open until code.length) {
            if (code[index] == '{') depth++
            if (code[index] == '}' && --depth == 0) return code.substring(open, index + 1)
        }
        error("Unclosed block")
    }

    private companion object {
        val LOCALES = listOf("ko", "ja", "zh", "es", "fr", "de", "pt-rBR", "ru")
        val WEB_CLIENT = Regex(":\\s*WebViewClient\\(\\)")
        val WEB_VIEW = Regex("(?<![A-Za-z])WebView\\((?!\\))")
    }
}
