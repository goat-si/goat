package si.goat.mobile.features.richcontent.livehtml

import android.content.Context
import android.webkit.WebSettings
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.ui.Modifier
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatNativeTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveVisualChromeRobolectricTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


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

    @Test
    fun composesCardHeaderPlaceholderErrorBannerAndCardChromeWithoutWebViewDrawing() {
        val pool = WidgetWebViewLruPool()
        pool.setCachedHeight("evicted-card", 310)
        // Saturate pool with two active slots so "evicted-card" renders the restore placeholder.
        pool.updateSlot("active-1", WidgetWebViewSlotRegistration(visible = true, streaming = true))
        pool.updateSlot("active-2", WidgetWebViewSlotRegistration(visible = true, streaming = true))

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        try {
            val activity = controller.get()
            activity.setContent {
                GoatNativeTheme(darkTheme = false) {
                    Column {
                        LiveVisualCardHeader(
                            resolvedTitle = "Sales KPI",
                            mode = LiveVisualMode.WIDE,
                            onExpand = {},
                        )
                        LiveVisualRestorePlaceholder(
                            resolvedTitle = "Sales KPI",
                            onRestore = {},
                        )
                        LiveVisualErrorBanner(
                            errorMessage = "ReferenceError: chart is not defined",
                            onRequestFix = {},
                            onDismiss = {},
                        )
                        LiveVisualErrorBanner(
                            errorMessage = "No fix callback",
                            onRequestFix = null,
                            onDismiss = {},
                        )
                        LiveVisualCardInternal(
                            id = "evicted-card",
                            html = "<div>Chart</div>",
                            isFinal = true,
                            mode = LiveVisualMode.WIDE,
                            title = "Evicted Chart",
                            pool = pool,
                            visibleOverride = true,
                            surfaceRenderer = { _, _, _, _, _, _ -> Box(Modifier.fillMaxSize()) },
                        )
                    }
                }
            }
            assertNotNull(activity.window.decorView)
        } finally {
            controller.pause().stop().destroy()
            // Same teardown as the trunk's Compose tests: run pending frames so none is left scheduled.
            org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
        }
    }
}
