package si.goat.mobile.features.mcpapp

import android.webkit.WebView
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** A WebView whose renderer died is destroyed once on release, without loading anything first (review round 5). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class McpAppRendererGoneReleaseTest {
    private fun webView() = WebView(ApplicationProvider.getApplicationContext())

    @Test
    fun aRendererGoneViewIsDestroyedOnReleaseWithoutTouchingItsDeadRenderer() {
        val controller = McpAppWebViewController()
        val view = webView()
        controller.attach(view)
        controller.detachGoneRenderer(view)
        controller.releaseView(view)
        assertTrue(shadowOf(view).wasDestroyCalled())
        assertFalse(shadowOf(view).lastLoadedUrl == "about:blank")
    }

    @Test
    fun aLiveViewIsStillTornDownOnRelease() {
        val controller = McpAppWebViewController()
        val view = webView()
        controller.attach(view)
        controller.releaseView(view)
        assertTrue(shadowOf(view).wasDestroyCalled())
    }
}
