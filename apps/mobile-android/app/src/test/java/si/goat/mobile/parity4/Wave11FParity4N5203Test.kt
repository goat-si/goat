package si.goat.mobile.parity4

import androidx.compose.ui.ExperimentalComposeUiApi
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef

/** N5-203: browser links carry an optional `tabId` and `surface`. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave11FParity4N5203Test {
    @Before fun useAndroidMain() = Dispatchers.resetMain()
    @After fun clearTrace() = ShadowTrace.reset()

    private val ref = GoatThreadRef("env-1", "thr-9")

    @Test
    fun deepLinkParsesDesktopSurfaceTabIdAndDefaults() {
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadBrowserPreview(ref, tabId = null, surface = RemoteBrowserSurface.DESKTOP)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/browser?surface=desktop"),
        )
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadBrowserPreview(ref, tabId = "tab-2", surface = RemoteBrowserSurface.BROWSER)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/browser?tabId=tab-2"),
        )
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadBrowserPreview(ref, tabId = "tab-2", surface = RemoteBrowserSurface.DESKTOP)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/browser?surface=desktop&tabId=tab-2"),
        )
        // RN BrowserPreviewRouteScreen.tsx:87: any value other than "desktop" resolves to "browser".
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadBrowserPreview(ref, tabId = null, surface = RemoteBrowserSurface.BROWSER)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/browser?surface=other"),
        )
        assertEquals(
            GoatDeepLink.Route(GoatRoute.ThreadBrowserPreview(ref)),
            GoatDeepLink.parse("goat2://threads/env-1/thr-9/browser"),
        )
    }
}
