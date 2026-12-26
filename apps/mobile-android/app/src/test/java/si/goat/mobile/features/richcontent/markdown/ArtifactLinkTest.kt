package si.goat.mobile.features.richcontent.markdown

import androidx.compose.ui.graphics.Color
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.features.artifacts.parseArtifactViewerRoute
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.preview.PreviewGoatCoreClient
import java.io.File

/** `goat-artifact://v1/<id>` links open an artifact another thread made in the phone's own artifact viewer. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ArtifactLinkTest {
    private val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)
    private val id = "art_0123456789abcdef0123456789abcdef"

    /** The vectors every client reads (packages/shared/src/artifactLinks.test.ts). */
    private val vectors: JSONObject by lazy {
        val file = generateSequence(File("").absoluteFile) { it.parentFile }
            .map { File(it, "packages/shared/src/artifactLinks.vectors.json") }
            .first { it.isFile }
        JSONObject(file.readText())
    }

    private fun navigator(vararg registered: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry().apply { registered.forEach { name -> register(name) { } } }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
    }

    private fun scope() = RichContentScope(host = PreviewGoatCoreClient(), environmentId = "env-1", threadId = "thr-here", machineLabel = "Mac")

    private fun opened(nav: GoatNavigator) = parseArtifactViewerRoute(nav.stack.last().route as GoatRoute.ArtifactViewer)!!

    @Test
    fun linksFollowTheSharedVectors() {
        val links = vectors.getJSONArray("links")
        for (i in 0 until links.length()) {
            val link = links.getJSONObject(i)
            val version = if (link.isNull("version")) null else link.getInt("version")
            val host = if (link.isNull("host")) null else link.getString("host")
            assertEquals(ArtifactLink(id, version, host), parseArtifactLinkHref(link.getString("href")))
        }
        val refused = vectors.getJSONArray("refused")
        for (i in 0 until refused.length()) assertNull(refused.getString(i), parseArtifactLinkHref(refused.getString(i)))
    }

    @Test
    fun aTapOpensTheViewerOnTheMessagesMachineAtTheNamedVersion() {
        val nav = navigator(GoatRouteName.ArtifactViewer)
        assertTrue(openInAppMarkdownLink(nav, scope(), "goat-artifact://v1/$id?version=3") { error("no thread link") })
        assertEquals("env-1" to 3, opened(nav).let { it.environmentId to it.version })
        assertEquals(id, opened(nav).artifactId)
    }

    @Test
    fun aNamedMachineIsTheOneThisPhonePaired() {
        val nav = navigator(GoatRouteName.ArtifactViewer)
        nav.machineOf = { if (it == "mac-studio-1") "env-studio" else null }
        assertTrue(openInAppMarkdownLink(nav, scope(), "goat-artifact://v1/$id?host=mac-studio-1") { })
        assertEquals("env-studio", opened(nav).environmentId)
        // A machine this phone does not know never falls back to the message's own.
        assertTrue(openInAppMarkdownLink(nav, scope(), "goat-artifact://v1/$id?host=stranger") { })
        assertEquals("stranger", opened(nav).environmentId)
    }

    @Test
    fun aMalformedLinkOpensNothingAndStaysWords() {
        val nav = navigator(GoatRouteName.ArtifactViewer)
        val href = "goat-artifact://v1/$id?token=x"
        assertFalse(openInAppMarkdownLink(nav, scope(), href) { })
        assertTrue(nav.stack.isEmpty())
        val text = inlineMarkdown("See [the plan]($href).", colors, canOpenAppLink = nav::canOpenLink)
        assertTrue(text.getStringAnnotations(LINK_TAG, 0, text.length).isEmpty())
        assertEquals("See the plan.", text.text)
    }

    @Test
    fun theChipShowsTheLinksWordsUntilThePhoneKnowsTheArtifact() {
        val nav = navigator(GoatRouteName.ArtifactViewer)
        fun chip(query: String = ""): ReferenceChip {
            val text = inlineMarkdown("See [an old title](goat-artifact://v1/$id$query).", colors, canOpenAppLink = nav::canOpenLink)
            assertEquals(listOf("goat-artifact://v1/$id$query"), text.getStringAnnotations(LINK_TAG, 0, text.length).map { it.item })
            return decodeReferenceChip(text.getStringAnnotations(THREAD_CHIP_TAG, 0, text.length).single().item)
        }
        // Other tests in this process list the same sample id.
        KnownArtifacts.forget(id)
        assertEquals(ReferenceChip("an old title", ""), chip())
        KnownArtifacts.remember(ArtifactRecord(id, "Release plan", "html", 2, "v2", 2, 1))
        assertEquals(ReferenceChip("Release plan", "html"), chip())
        assertEquals(ReferenceChip("Release plan", "html", 1), chip("?version=1"))
        KnownArtifacts.forget(id)
        assertEquals(ReferenceChip("an old title", ""), chip())
        assertEquals(ReferenceChip("A thread", null), decodeReferenceChip("A thread"))
    }

    /** P0-12: a link without words, to an artifact this phone does not know yet, names no raw id on its chip. */
    @Test
    fun aChipWithoutWordsNeverShowsTheArtifactId() {
        val nav = navigator(GoatRouteName.ArtifactViewer)
        KnownArtifacts.forget(id)
        val text = inlineMarkdown("See [](goat-artifact://v1/$id).", colors, canOpenAppLink = nav::canOpenLink)
        val chip = decodeReferenceChip(text.getStringAnnotations(THREAD_CHIP_TAG, 0, text.length).single().item)
        assertEquals(ReferenceChip("", ""), chip)
        assertFalse("the drawn text holds the id: undefined", text.text.contains(id))
    }

    /** A code span keeps control characters, so a thread's label can hold the mark of an artifact's chip. */
    @Test
    fun aThreadLabelWithTheChipMarkStaysAThreadChip() {
        for (label in listOf("\u0001x", "\u0001html\u0001x", "\u0001html\u00011\u0001Fake")) {
            decodeReferenceChip(label)
            val text = inlineMarkdown("[`$label`](goat-thread://v1/thr_1)", colors, canOpenThreadLink = { true })
            val item = text.getStringAnnotations(THREAD_CHIP_TAG, 0, text.length).single().item
            assertEquals(ReferenceChip(label.replace("\u0001", ""), null), decodeReferenceChip(item))
        }
        assertNull(parseThreadLinkHref("goat-thread://v1/\u0001html\u00011\u0001Fake"))
    }
}
