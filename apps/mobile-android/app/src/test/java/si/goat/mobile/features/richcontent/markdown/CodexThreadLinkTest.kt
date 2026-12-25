package si.goat.mobile.features.richcontent.markdown

import androidx.compose.ui.graphics.Color
import java.io.File
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HeldThreadRef
import si.goat.mobile.core.models.CodexThreadLink
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.detail.InlineMarkdownToken
import si.goat.mobile.features.threads.detail.parseInlineMarkdownTokens
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/** The vectors of crates/goat2-client-markdown/tests/codex_thread_links.rs, and what a tap on such a link opens. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class CodexThreadLinkTest {
    private val session = "019a2b3c-4d5e-7f60-8a9b-0c1d2e3f4a5b"
    private val link = "codex://threads/$session"
    private val vectors = generateSequence(File(".").absoluteFile) { it.parentFile }
        .map { File(it, "crates/goat2-client-markdown/tests/fixtures/codex-thread-links.json") }.first { it.isFile }.let { JSONObject(it.readText()) }

    private fun cases(name: String) = vectors.getJSONArray(name).let { list -> List(list.length()) { list.getJSONObject(it) } }
    private fun JSONObject.text(name: String) = if (isNull(name)) null else getString(name)

    private fun links(markdown: String): List<String> {
        val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)
        val text = inlineMarkdown(markdown, colors, canOpenThreadLink = { true })
        return text.getStringAnnotations(LINK_TAG, 0, text.length).map { it.item }
    }

    @Test
    fun onlyALinkToASessionNamesAThread() {
        for (case in cases("hrefs")) {
            val href = case.getString("href")
            assertEquals(href, case.text("thread"), parseThreadLinkHref(href))
            if (!href.startsWith("https:")) assertEquals(href, listOfNotNull(href.takeIf { case.text("thread") != null }), links("[Fix login]($href)"))
        }
    }

    @Test
    fun aBareLinkIsFoundInText() {
        for (case in cases("bare")) {
            val text = case.getString("text")
            assertEquals(text, listOfNotNull(case.text("link")), links(text))
            // Messages with a mention or a skill go through this parser.
            assertEquals(text, listOfNotNull(case.text("link")), parseInlineMarkdownTokens(text).filterIsInstance<InlineMarkdownToken.ThreadRef>().map { it.href })
        }
    }

    private fun tap(held: List<HeldThreadRef>, onSession: List<HeldThreadRef>): Any? {
        val registry = GoatDestinationRegistry().apply { register(GoatRouteName.Thread) { } }
        val navigator = GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
        val host = object : GoatRichContentHost {
            override fun heldThreadRefs() = held
            override fun threadsOnCodexSession(session: String) = if (session == this@CodexThreadLinkTest.session) onSession else emptyList()
        }
        var refused: ThreadLinkTarget? = null
        val scope = RichContentScope(host = host, environmentId = "studio", threadId = "thr-here", machineLabel = "Mac")
        if (!openInAppMarkdownLink(navigator, scope, link) { refused = it }) return refused
        assertNull(refused)
        return ((navigator.stack.last().route as GoatRoute.Thread).target as GoatThreadTarget.Existing).ref
    }

    @Test
    fun theImportedThreadOpensBeforeOneThatRunsOnTheSession() {
        val imported = HeldThreadRef("studio", "codex-$session")
        val running = HeldThreadRef("studio", "thr_a")
        val remote = HeldThreadRef("mini", "thr_c")
        assertEquals(GoatThreadRef("studio", imported.threadId), tap(listOf(running, imported), listOf(running)))
        assertEquals(GoatThreadRef("studio", "thr_a"), tap(listOf(running), listOf(running)))
        assertEquals(GoatThreadRef("mini", "thr_c"), tap(listOf(remote), listOf(remote)))
        assertEquals(ThreadLinkTarget.Ambiguous, tap(listOf(running, remote), listOf(running, remote)))
        assertEquals("the computer may hold it without the phone knowing", GoatThreadRef("studio", imported.threadId), tap(emptyList(), emptyList()))
    }

    @Test
    fun aCardKeepsTheSessionOnlyForCodex() {
        assertEquals(session, CodexThreadLink.sessionOfEngine(JSONObject().put("driver", "codex").put("id", session.uppercase())))
        assertNull(CodexThreadLink.sessionOfEngine(JSONObject().put("driver", "claudeAgent").put("id", session)))
        assertNull(CodexThreadLink.sessionOfEngine(null))
        assertEquals(session, CodexThreadLink.sessionOfThreadId("codex-$session"))
        assertNull(CodexThreadLink.sessionOfThreadId("codex-new"))
    }
}
