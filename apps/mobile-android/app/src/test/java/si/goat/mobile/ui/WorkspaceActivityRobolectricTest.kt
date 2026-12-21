package si.goat.mobile.ui

import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.rpc.UnboundGoatCoreClient

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class WorkspaceActivityRobolectricTest {

    @Test
    @Config(qualifiers = "w390dp-h844dp-xxhdpi")
    fun compactPhoneLaunchesWithHonestUnboundCoreAndSafePrivacyDefault() {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        val activity = controller.get()
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()

        assertNotNull(activity.window.decorView)
        assertTrue(app.coreClient is UnboundGoatCoreClient)
        assertTrue(app.coreClient.workspace.value.connectionState is CoreConnectionState.Unbound)
        assertEquals(
            NotificationPrivacyMode.SAFE_GENERIC,
            app.coreClient.preferences.value.notificationPrivacy,
        )
        controller.pause().stop().destroy()
        // Drain the destroyed composition's pending frame; see DemoLaunchDebugTest.
        shadowOf(Looper.getMainLooper()).idle()
    }

    @Test
    @Config(qualifiers = "w720dp-h900dp-xxhdpi")
    fun mediumFoldableActivityLifecycleCompletesCleanly() {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        assertNotNull(controller.get().window.decorView)
        controller.pause().stop().destroy()
        // Drain the destroyed composition's pending frame; see DemoLaunchDebugTest.
        shadowOf(Looper.getMainLooper()).idle()
    }

    @Test
    @Config(qualifiers = "w1024dp-h768dp-xxhdpi")
    fun expandedTabletActivityLifecycleCompletesCleanly() {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        assertNotNull(controller.get().window.decorView)
        controller.pause().stop().destroy()
        // Drain the destroyed composition's pending frame; see DemoLaunchDebugTest.
        shadowOf(Looper.getMainLooper()).idle()
    }
}
