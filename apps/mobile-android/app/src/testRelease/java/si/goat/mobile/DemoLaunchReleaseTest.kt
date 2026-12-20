package si.goat.mobile

import android.content.Intent
import android.os.Looper
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.MainActivity

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class DemoLaunchReleaseTest {

    /** The extra name the debug build listens to. Release must ignore it. */
    private val debugDemoExtra = "si.goat.mobile.DEMO"

    @Test
    fun releaseIgnoresTheDemoExtra() {
        val intent = Intent().putExtra(debugDemoExtra, true)
        val app = androidx.test.core.app.ApplicationProvider
            .getApplicationContext<GoatNativeApplication>()

        assertNull(DemoLaunch.clientFor(intent, app.coreClient.penChannel))
    }

    @Test
    fun releaseDemoLaunchHasNoDemoExtraConstant() {
        val fieldNames = DemoLaunch::class.java.declaredFields.map { it.name }
        assertTrue(fieldNames.none { it == "EXTRA_DEMO" })
    }

    @Test
    fun releaseActivityStartedWithDemoExtraStaysOnTheUnboundCore() {
        val intent = Intent(
            androidx.test.core.app.ApplicationProvider.getApplicationContext(),
            MainActivity::class.java,
        ).putExtra(debugDemoExtra, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val app = controller.get().application as GoatNativeApplication

        assertTrue(app.coreClient is UnboundGoatCoreClient)
        assertTrue(controller.get().activeCoreClient is UnboundGoatCoreClient)
        controller.pause().stop().destroy()
        // Drain the destroyed composition's pending frame; see DemoLaunchDebugTest.
        shadowOf(Looper.getMainLooper()).idle()
    }
}
