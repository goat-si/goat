package si.goat.mobile.crash

import android.app.Application
import android.view.View
import android.view.ViewGroup
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebView
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.Beta33TouchScreen
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.livehtml.LiveVisualSafeAreaInsets
import si.goat.mobile.features.richcontent.livehtml.LiveVisualWebViewSurface
import si.goat.mobile.features.richcontent.livehtml.MobileHtmlRenderTheme
import si.goat.mobile.features.richcontent.mermaid.MermaidPeleAssetLoader
import si.goat.mobile.features.richcontent.mermaid.MermaidPeleWebView
import si.goat.mobile.features.richcontent.mermaid.MermaidThemePalette

/**
 * All pages of the app share one renderer process. Android ends the app unless every page that loses it is taken off the screen and
 * destroyed in onRenderProcessGone, and takes no call afterwards (MediaBitmapDecoding does the same).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class, qualifiers = "w400dp-h860dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class WebPageRendererLossTest {
    private object Gone : RenderProcessGoneDetail() {
        override fun didCrash() = false
        override fun rendererPriorityAtExit() = 0
    }

    private fun page(view: View): WebView? = when (view) {
        is WebView -> view
        is ViewGroup -> (0 until view.childCount).firstNotNullOfOrNull { page(view.getChildAt(it)) }
        else -> null
    }

    /** Ends the renderer until the page stays away, and returns how often that took. */
    private fun loseEveryPage(content: @Composable () -> Unit): Int {
        val screen = Beta33TouchScreen { Box(Modifier.size(300.dp)) { content() } }
        try {
            fun shown() = page(screen.activity.window.decorView)
            var losses = 0
            var view = checkNotNull(shown()) { "no page on screen" }
            while (true) {
                assertTrue("Android ends the app otherwise", shadowOf(view).webViewClient.onRenderProcessGone(view, Gone))
                losses++
                assertTrue("page $losses was still there after its renderer", shadowOf(view).wasDestroyCalled())
                assertNull(view.parent)
                assertTrue("A late second word about the same page", shadowOf(view).webViewClient.onRenderProcessGone(view, Gone))
                screen.settle()
                val next = shown() ?: return losses
                assertFalse("the dead page came back", next === view)
                check(losses < 10) { "the page never stays away" }
                view = next
            }
        } finally {
            screen.close()
        }
    }

    @Test
    fun aLiveVisual() {
        val errors = mutableListOf<String>()
        val losses = loseEveryPage {
            LiveVisualWebViewSurface(
                html = "<p>hello</p>", isFinal = true, title = "Chart",
                theme = MobileHtmlRenderTheme("light", "light", false, false, 1f, LiveVisualSafeAreaInsets(), emptyMap()),
                fullscreen = false, compact = false, visible = true, onError = { errors += it.message },
            )
        }
        assertEquals(4, losses)
        assertEquals("The caller says it once, when the page stays away", 1, errors.size)
    }

    @Test
    fun aMermaidDiagram() {
        assertNotNull(MermaidPeleAssetLoader.loadSync(RuntimeEnvironment.getApplication()))
        val errors = mutableListOf<String>()
        val losses = loseEveryPage {
            MermaidPeleWebView(
                source = "pie\n\"a\" : 1", theme = MermaidThemePalette.from(GoatTokens.LightColors), isDark = false, fullscreen = false,
                reportedDimensions = null, onDimensionsReported = { _, _ -> }, onError = { errors += it },
            )
        }
        assertEquals(3, losses)
        assertEquals(1, errors.size)
    }
}
