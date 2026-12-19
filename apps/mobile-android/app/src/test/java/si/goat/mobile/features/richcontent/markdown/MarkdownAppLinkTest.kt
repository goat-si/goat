package si.goat.mobile.features.richcontent.markdown

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName

/** A goat2:// link is tappable only when the app can draw the route it opens (audit N7-401). */
class MarkdownAppLinkTest {
    private val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)

    private fun navigator(vararg registered: GoatRouteName): GoatNavigator {
        val registry = GoatDestinationRegistry().apply { registered.forEach { name -> register(name) { } } }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
    }

    @Test
    fun anAppLinkToAnUnregisteredRouteIsPlainText() {
        val nav = navigator(GoatRouteName.Thread)
        val text = inlineMarkdown(
            "See [notes](goat2://notes), [about](goat2://settings/about) and [thread](goat2://threads/env-1/thread-9).",
            colors,
            canOpenAppLink = nav::canOpenLink,
        )
        assertEquals(listOf("goat2://threads/env-1/thread-9"), text.getStringAnnotations(LINK_TAG, 0, text.length).map { it.item })
        val linkColoured = text.spanStyles.filter { it.item.color == Color.Blue }.map { text.text.substring(it.start, it.end) }
        assertEquals(listOf("thread"), linkColoured)
    }

    @Test
    fun theNavigatorCheckMirrorsWhatOpenNeedsForEachLinkKind() {
        val bare = navigator()
        assertTrue(bare.canOpenLink(GoatDeepLink.parse("goat2://threads")!!))
        assertFalse(bare.canOpenLink(GoatDeepLink.parse("goat2://settings")!!))
        assertFalse(bare.canOpenLink(GoatDeepLink.parse("goat2://threads/env-1/thread-9")!!))
        val withSettings = navigator(GoatRouteName.Settings)
        assertTrue(withSettings.canOpenLink(GoatDeepLink.parse("goat2://settings")!!))
        assertFalse(withSettings.canOpenLink(GoatDeepLink.parse("goat2://settings/about")!!))
    }

    @Test
    fun withoutACheckAppLinksAreNeverTappable() {
        val text = inlineMarkdown("[thread](goat2://threads/env-1/thread-9)", colors)
        assertTrue(text.getStringAnnotations(LINK_TAG, 0, text.length).isEmpty())
    }
}
