package si.goat.mobile.features.usage

import android.content.Context
import android.content.Intent
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetProvider
import si.goat.mobile.features.usage.widget.SubscriptionUsageWidgetStore

/**
 * Debug only: launches [MainActivity] in the debug demo ([DemoLaunch.EXTRA_DEMO] exists only in the debug
 * source set), so this test lives in src/testDebug and release unit tests still compile.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MainActivityWidgetPublishDebugTest {
    private lateinit var context: Context

    @Before
    fun setUp() {
        context = ApplicationProvider.getApplicationContext()
        SubscriptionUsageWidgetStore.clear(context)
    }

    @After
    fun tearDown() {
        SubscriptionUsageWidgetStore.clear(context)
    }

    @Test
    fun mainActivityPublishesWidgetSnapshotOnLaunchWithoutOpeningUsageScreen() {
        assertNull(SubscriptionUsageWidgetStore.loadSnapshot(context))
        val intent = Intent(context, MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        try {
            shadowOf(Looper.getMainLooper()).idle()

            val published = SubscriptionUsageWidgetStore.loadSnapshot(context)
            assertNotNull("MainActivity must publish a widget snapshot without opening UsageScreen", published)
            assertNotNull(published?.theme)
            assertEquals(SubscriptionUsageWidgetProvider.defaultWidgetDeepLinkUrl(), published?.url)
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idle()
        }
    }
}
