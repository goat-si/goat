package si.goat.mobile.features.richcontent.markdown

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HeldThreadRef
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.board.encodeRemoteMachineThreadId
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/**
 * Audit N9-101: `goat-thread://v1/<id>` and `t3-thread://v1/<id>` links open the thread in the environment of the
 * message that holds them (RN goatBotMarkdownLinks.ts:33-41, threadLinks.ts:155), as the trunk feed does today
 * (ThreadFeedComponents.kt:91-93). Without an environment or a Thread screen they stay plain text.
 */
class MarkdownThreadLinkTest {
    private val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)

    private fun navigator(vararg registered: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry().apply { registered.forEach { name -> register(name) { } } }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
    }

    private fun scope(environmentId: String = "env-1", threadId: String? = "thr-here") =
        RichContentScope(host = PreviewGoatCoreClient(), environmentId = environmentId, threadId = threadId, machineLabel = "Mac")

    private fun links(markdown: String, canOpen: (String) -> Boolean): List<String> {
        val text = inlineMarkdown(markdown, colors, canOpenThreadLink = canOpen)
        return text.getStringAnnotations(LINK_TAG, 0, text.length).map { it.item }
    }

    @Test
    fun bothSchemesParseToTheIdAsWritten() {
        assertEquals("thr_1", parseThreadLinkHref("goat-thread://v1/thr_1"))
        assertEquals("thr%2F2", parseThreadLinkHref("t3-thread://v1/thr%2F2"))
        assertNull(parseThreadLinkHref("goat-thread://v2/thr_1"))
        assertNull(parseThreadLinkHref("goat-thread://v1/"))
        assertNull(parseThreadLinkHref("https://example.com"))
    }

    @Test
    fun markdownAndBareThreadLinksAreLinksWhenTheThreadCanOpen() {
        val found = links(
            "See [the plan](goat-thread://v1/thr_1), [old](t3-thread://v1/thr_2) and goat-thread://v1/thr_3.",
        ) { true }
        assertEquals(listOf("goat-thread://v1/thr_1", "t3-thread://v1/thr_2", "goat-thread://v1/thr_3"), found)
    }

    @Test
    fun threadLinksStayPlainWhenTheThreadCannotOpen() {
        val text = inlineMarkdown("See [the plan](goat-thread://v1/thr_1) and t3-thread://v1/thr_3", colors)
        assertTrue(text.getStringAnnotations(LINK_TAG, 0, text.length).isEmpty())
        assertEquals("See the plan and t3-thread://v1/thr_3", text.text)
    }

    @Test
    fun theNavigatorCheckNeedsAnEnvironmentAndAThreadScreen() {
        assertTrue(navigator(GoatRouteName.Thread).canOpenThreadLink("thr_1", "env-1"))
        assertEquals(false, navigator(GoatRouteName.Thread).canOpenThreadLink("thr_1", null))
        assertEquals(false, navigator(GoatRouteName.Thread).canOpenThreadLink("thr_1", " "))
        assertEquals(false, navigator().canOpenThreadLink("thr_1", "env-1"))
    }

    @Test
    fun openingAThreadLinkSelectsThatThreadInTheScopesEnvironment() {
        val nav = navigator(GoatRouteName.Thread)
        assertTrue(openInAppMarkdownLink(nav, scope(), "t3-thread://v1/thr_9") { error("not unavailable: \$it") })
        assertEquals(
            GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "thr_9"))),
            nav.stack.last().route,
        )
    }

    @Test
    fun aLinkHeldUnderAMachineScopedIdOpensThatThread() {
        val nav = navigator(GoatRouteName.Thread)
        val relayed = encodeRemoteMachineThreadId("node-cc-03", "thr_9")
        val host = object : GoatRichContentHost {
            override fun heldThreadRefs() = listOf(HeldThreadRef("env-1", relayed))
        }
        val scope = RichContentScope(host = host, environmentId = "env-1", threadId = "thr-here", machineLabel = "Mac")
        assertTrue(openInAppMarkdownLink(nav, scope, "goat-thread://v1/thr_9") { error("not unavailable: \$it") })
        assertEquals(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", relayed))), nav.stack.last().route)
    }

    @Test
    fun anAmbiguousLinkOpensNothingAndSaysWhy() {
        val nav = navigator(GoatRouteName.Thread)
        val host = object : GoatRichContentHost {
            override fun heldThreadRefs() = listOf(
                HeldThreadRef("env-1", encodeRemoteMachineThreadId("node-a", "thr_9")),
                HeldThreadRef("env-1", encodeRemoteMachineThreadId("node-b", "thr_9")),
            )
        }
        val scope = RichContentScope(host = host, environmentId = "env-1", threadId = "thr-here", machineLabel = "Mac")
        val reported = mutableListOf<ThreadLinkTarget>()
        assertFalse(openInAppMarkdownLink(nav, scope, "goat-thread://v1/thr_9") { reported += it })
        assertEquals(listOf<ThreadLinkTarget>(ThreadLinkTarget.Ambiguous), reported)
        assertTrue(nav.stack.isEmpty())
    }
}
