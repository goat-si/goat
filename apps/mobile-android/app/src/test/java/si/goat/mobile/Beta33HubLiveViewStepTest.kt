package si.goat.mobile

import androidx.compose.runtime.CompositionLocalProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.rpc.ScreenRunMeta
import si.goat.mobile.core.rpc.ScreenStepSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.threads.detail.LocalLiveViewThread
import si.goat.mobile.features.threads.detail.liveViewThreadRef
import si.goat.mobile.features.threads.detail.screenStepLiveView
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient

/** The live view a running step opens, for a thread on a computer behind a Hub. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "en")
class Beta33HubLiveViewStepTest {
    private val bare = GoatThreadRef("node-b", "thr-7")
    private val throughHub = GoatThreadRef("hub", "goat2-remote:node-b:thr-7")
    private var ui: Beta26Ui? = null

    @After
    fun tearDown() { ui?.close() }

    private fun opened(surface: ScreenStepSurface, liveView: (() -> GoatThreadRef)?): GoatRoute? {
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.ThreadBrowserPreview) {}
            register(GoatRouteName.ThreadDevicePreview) {}
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        var open: (() -> Unit)? = null
        ui = Beta26Ui {
            CompositionLocalProvider(LocalGoatNavigator provides navigator, LocalLiveViewThread provides liveView) {
                ProvideRichContent(RichContentScope(PreviewGoatCoreClient(), bare.environmentId, bare.threadId, "macmini")) {
                    open = screenStepLiveView(ScreenRunMeta(surface = surface, running = true))
                }
            }
        }
        requireNotNull(open).invoke()
        ui?.close()
        ui = null
        return navigator.topRoute
    }

    @Test
    fun aRunningStepOpensItsScreenThroughTheHub() {
        assertEquals(GoatRoute.ThreadBrowserPreview(throughHub, surface = RemoteBrowserSurface.BROWSER), opened(ScreenStepSurface.BROWSER) { throughHub })
        assertEquals(GoatRoute.ThreadBrowserPreview(throughHub, surface = RemoteBrowserSurface.DESKTOP), opened(ScreenStepSurface.APP) { throughHub })
        assertEquals("A Hub passes on no device previews", GoatRoute.ThreadDevicePreview(bare), opened(ScreenStepSurface.PHONE) { throughHub })
        assertEquals("Outside a thread page", GoatRoute.ThreadBrowserPreview(bare, surface = RemoteBrowserSurface.BROWSER), opened(ScreenStepSurface.BROWSER, null))
    }

    @Test
    fun theRouteNamesTheHubUnlessNothingDoes() {
        assertEquals(throughHub, liveViewThreadRef(throughHub, bare, runtime = null))
        val inTheId = GoatThreadRef("node-b", "hub::goat2-remote:node-b:thr-7")
        assertEquals(inTheId, liveViewThreadRef(inTheId, bare, runtime = null))
        val here = GoatThreadRef("mac", "thr-1")
        assertEquals("A paired computer", here, liveViewThreadRef(here, here, runtime = null))
    }
}
