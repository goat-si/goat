package si.goat.mobile.ui.adaptive

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.adaptive.ThreadCopyTarget
import si.goat.mobile.features.adaptive.resolveThreadCopyTarget
import si.goat.mobile.features.adaptive.threadChipClipHtml
import si.goat.mobile.features.adaptive.threadChipFragment
import si.goat.mobile.features.adaptive.threadChipReference

/**
 * RN threadChipCopyTarget and resolveThreadReferenceCopyTarget (packages/client-runtime/src/threadReference.ts:23-74)
 * with the Android clipboard HTML (GoatComposerClipboard.kt); expected values come from RN's code (JSON.stringify and
 * encodeURIComponent run in Node).
 */
class ThreadReferenceCopyTest {
    private fun chip(threadId: String, title: String) = threadChipReference(GoatThreadRef("env-1", threadId), title)
    private val m3b = GoatThreadRef("env-1", "thread-m3b")
    private val m3bTitle = "M3-B Android 4-screen interactive MVP"

    @Test
    fun copiesTheThreadAsAComposerContextChip() {
        assertEquals("[M3-B Android 4-screen interactive MVP](goat-context://v1/thread/thread_thread-m3b)", chip("thread-m3b", "M3-B Android 4-screen interactive MVP"))
    }

    @Test
    fun labelsDropBracketsAndLineBreaksAndFallBackToTheKind() {
        assertEquals("[Fix the build](goat-context://v1/thread/thread_abc-def-1-5986d2b1e3642390)", chip("abc def/1", "  [Fix] the\nbuild  "))
        assertEquals("[thread](goat-context://v1/thread/thread_x)", chip("x", ""))
    }

    @Test
    fun idsOutsideTheContextAlphabetGetASlugAndAnFnvHash() {
        assertEquals("[Remote work](goat-context://v1/thread/thread_-cd2c53f3d84521e0)", chip("é스레드", "Remote work"))
    }

    @Test
    fun theFragmentCarriesTheSourceMachineAndOneThreadRecord() {
        assertEquals("{\"version\":1,\"source\":{\"environmentId\":\"env-1\"},\"records\":[{\"version\":1,\"kind\":\"thread\",\"contextId\":\"thread_thread-m3b\",\"label\":\"M3-B Android 4-screen interactive MVP\",\"title\":\"M3-B Android 4-screen interactive MVP\",\"environmentId\":\"env-1\",\"threadId\":\"thread-m3b\"}]}", threadChipFragment(m3b, m3bTitle))
    }

    @Test
    fun theClipHtmlWrapsTheChipInAPreWithTheEncodedFragment() {
        assertEquals("<pre data-goat-context-fragment=\"%7B%22version%22%3A1%2C%22source%22%3A%7B%22environmentId%22%3A%22env-1%22%7D%2C%22records%22%3A%5B%7B%22version%22%3A1%2C%22kind%22%3A%22thread%22%2C%22contextId%22%3A%22thread_thread-m3b%22%2C%22label%22%3A%22M3-B%20Android%204-screen%20interactive%20MVP%22%2C%22title%22%3A%22M3-B%20Android%204-screen%20interactive%20MVP%22%2C%22environmentId%22%3A%22env-1%22%2C%22threadId%22%3A%22thread-m3b%22%7D%5D%7D\">[M3-B Android 4-screen interactive MVP](goat-context://v1/thread/thread_thread-m3b)</pre>", threadChipClipHtml(m3b, m3bTitle))
        // Markup in a title is escaped in the element text and percent-encoded in the attribute.
        val html = threadChipClipHtml(GoatThreadRef("env-1", "t1"), "a<b>&\"c\"")
        val attribute = html.substringAfter("data-goat-context-fragment=\"").substringBefore("\"")
        assertEquals("<pre data-goat-context-fragment=\"" + attribute + "\">", html.substringBefore(">") + ">")
        assertEquals("[a&lt;b&gt;&amp;\"c\"](goat-context://v1/thread/thread_t1)</pre>", html.substringAfter("\">"))
        assertEquals(false, attribute.any { it == '<' || it == '>' || it == '&' || it == ' ' })
    }

    @Test
    fun aPullRequestLinkWinsOverTheChip() {
        assertEquals(
            ThreadCopyTarget.PullRequestLink("https://github.com/goat-si/goat/pull/6423"),
            resolveThreadCopyTarget(m3b, m3bTitle, "https://github.com/goat-si/goat/pull/6423"),
        )
        val chip = resolveThreadCopyTarget(m3b, m3bTitle, null)
        assertEquals(ThreadCopyTarget.ThreadChip(threadChipReference(m3b, m3bTitle), threadChipClipHtml(m3b, m3bTitle)), chip)
        assertEquals(chip, resolveThreadCopyTarget(m3b, m3bTitle, " "))
    }
}
