package si.goat.mobile.features.richcontent.livehtml

import android.content.Context
import android.webkit.WebSettings
import android.webkit.WebView
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveVisualChromeRobolectricTest {

    @Test
    fun configuresWebViewWithStrictSandboxSecuritySettings() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val webView = WebView(context)
        try {
            configureLiveVisualWebViewSettings(webView, fullscreen = false)
            val settings = webView.settings
            assertTrue(settings.javaScriptEnabled)
            assertFalse(settings.allowFileAccess)
            assertFalse(settings.allowContentAccess)
            assertFalse(settings.domStorageEnabled)
            assertEquals(WebSettings.LOAD_NO_CACHE, settings.cacheMode)
            assertEquals(WebSettings.MIXED_CONTENT_NEVER_ALLOW, settings.mixedContentMode)
            assertFalse(settings.javaScriptCanOpenWindowsAutomatically)
            assertFalse(settings.supportMultipleWindows())
            assertFalse(webView.isVerticalScrollBarEnabled)

            configureLiveVisualWebViewSettings(webView, fullscreen = true)
            assertTrue(webView.isVerticalScrollBarEnabled)
            assertTrue(webView.isHorizontalScrollBarEnabled)
        } finally {
            webView.destroy()
        }
    }

    @Test
    fun packagesOfflineChartRuntimeAssetWithZeroUnsafePrimitives() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val runtimeJs = loadOfflineChartRuntimeAsset(context)
        assertTrue("chart_runtime.js must not be empty", runtimeJs.isNotBlank())
        assertTrue(runtimeJs.contains("GoatViz"))
        assertTrue(runtimeJs.contains("Chart"))
        assertFalse(runtimeJs.contains("eval("))
        assertFalse(runtimeJs.contains("new Function"))
        assertFalse(runtimeJs.contains("MutationObserver"))
    }

    @Test
    fun resolvesCardCopyAndAccessibilityLabelsMatchingRn() {
        val resources = ApplicationProvider.getApplicationContext<Context>().resources
        assertEquals("Live Visual", resolveLiveVisualTitle(null, resources))
        assertEquals("Live Visual", resolveLiveVisualTitle("   ", resources))
        assertEquals("Sales KPI", resolveLiveVisualTitle("  Sales KPI  ", resources))

        assertEquals("Sales KPI", formatLiveVisualHeaderText("Sales KPI", LiveVisualMode.INLINE, resources))
        assertEquals("Sales KPI (Wide)", formatLiveVisualHeaderText("Sales KPI", LiveVisualMode.WIDE, resources))
        assertEquals("Expand Sales KPI", liveVisualExpandContentDescription("Sales KPI", resources))
        assertEquals("Restore Sales KPI", liveVisualRestoreContentDescription("Sales KPI", resources))
        assertEquals("Close Sales KPI", liveVisualCloseContentDescription("Sales KPI", resources))
        assertEquals("Visual error: Boom", formatLiveVisualErrorMessage("Boom", resources))
    }
}
