package si.goat.mobile.contactsheet

import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.WorkspaceTab

/**
 * Pass-4 N5-106: without a paired hub the split's empty detail offers Scan QR code, which opens Add environment
 * (RN HomeRouteScreen.tsx:301-306), whether or not the Settings list is registered.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AdaptiveAddConnectionRobolectricTest {
    private val support = AdaptiveTestSupport()

    @After
    fun closeWindows() = support.closeWindows()

    @Test
    fun withoutAHubScanQrCodeOpensAddEnvironment() {
        val h = AdaptiveWorkspaceHarness(UnboundGoatCoreClient(), DpSize(700.dp, 800.dp))
        support.launch(h)
        h.navigator.selectTab(WorkspaceTab.THREADS)
        support.ui.settle()
        support.ui.assertShows("Connect your computer")
        support.ui.click("Scan QR code")
        assertEquals(GoatRouteName.SettingsEnvironmentNew, h.navigator.topRoute?.name)
    }
}
