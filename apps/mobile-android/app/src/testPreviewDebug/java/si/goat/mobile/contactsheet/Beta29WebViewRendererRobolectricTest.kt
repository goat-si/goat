package si.goat.mobile.contactsheet

import android.view.View
import android.view.ViewGroup
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowWebView
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.richcontent.media.LockedDownHtmlView
import si.goat.mobile.features.settings.SettingsActions
import si.goat.mobile.features.settings.about.SettingsLegalScreen

/** The system can end the renderer that all pages share. Each page lets its view go and offers a way back. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi", shadows = [Beta29WebViewRendererRobolectricTest.CountingWebView::class])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class Beta29WebViewRendererRobolectricTest {
    /** Counts how often a view is destroyed. A second time is an error on a real phone. */
    @Implements(WebView::class)
    class CountingWebView : ShadowWebView() {
        @Implementation
        override fun destroy() {
            super.destroy()
            destroyed++
        }
    }

    private val ui = ComposeWindowDriver()
    private lateinit var controller: ActivityController<ComponentActivity>
    private val gone = object : RenderProcessGoneDetail() {
        override fun didCrash() = false
        override fun rendererPriorityAtExit() = 0
    }

    @Before
    fun reset() {
        destroyed = 0
    }

    @After
    fun close() {
        controller.pause().stop().destroy()
    }

    private fun show(content: @Composable () -> Unit) {
        controller = Robolectric.buildActivity(ComponentActivity::class.java).create()
        controller.get().setContent { GoatNativeTheme(darkTheme = false) { content() } }
        controller.start().resume().visible()
        ui.settle()
    }

    private fun pages(view: View = controller.get().window.decorView): List<WebView> = when (view) {
        is WebView -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { pages(view.getChildAt(it)) }
        else -> emptyList()
    }

    private fun lose(page: WebView) {
        val before = destroyed
        assertTrue("Android ends the app otherwise", page.webViewClient.onRenderProcessGone(page, gone))
        ui.settle()
        assertNull("The dead view leaves the screen", page.parent)
        assertEquals("The dead view is destroyed once", before + 1, destroyed)
    }

    /** One test, because Compose keeps its frame clock for the whole process and only the first test gets frames. */
    @Test
    fun everyPageLetsItsViewGoAndOffersAWayBack() {
        aLostPreviewComesBackAndThenOffersToReload()
        close()
        destroyed = 0
        aLostLegalPageOffersToTryAgain()
    }

    private fun aLostPreviewComesBackAndThenOffersToReload() {
        var html by mutableStateOf("<p>Report</p>")
        show { LockedDownHtmlView(html = html) }
        // The files of a page can arrive after its view was made.
        html = "<p>Report</p><img src=\"data:image/png;base64,AA\">"
        ui.settle()
        lose(pages().single())
        val healthy = pages().single()
        html = "<p>Report 2</p>"
        ui.settle()
        assertSame("A new page loads into the view that is there", healthy, pages().single())
        assertEquals(1, destroyed)
        repeat(2) {
            val page = pages().single()
            lose(page)
            assertNotSame("A new view shows the page", page, pages().single())
        }
        lose(pages().single())
        assertEquals("No endless reload", emptyList<WebView>(), pages())
        ui.click("Preview unavailable. Tap to reload.")
        ui.settle()
        assertEquals(1, pages().size)
    }

    private fun aLostLegalPageOffersToTryAgain() {
        show { SettingsLegalScreen(actions = SettingsActions(canOpen = { true }, open = {}, back = {})) }
        val page = pages().single()
        lose(page)
        assertEquals(emptyList<WebView>(), pages())
        ui.click("Try again")
        ui.settle()
        assertNotSame(page, pages().single())
        assertEquals("Leaving the error state destroys nothing again", 1, destroyed)
    }

    private companion object {
        var destroyed = 0
    }
}
