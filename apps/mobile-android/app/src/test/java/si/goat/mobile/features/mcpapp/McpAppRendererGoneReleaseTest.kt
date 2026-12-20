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
import si.goat.mobile.features.devtools.mcpapp.McpAppWebViewController

/** A WebView whose renderer died is destroyed once on release, without loading anything first (review round 5). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class McpAppRendererGoneReleaseTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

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
