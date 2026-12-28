package ai.trygoat.bridge.access

import android.accessibilityservice.AccessibilityService
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.graphics.Rect
import android.view.accessibility.AccessibilityNodeInfo
import android.view.accessibility.AccessibilityWindowInfo
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.annotation.Config
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowAccessibilityService

private const val LAUNCHER = "com.example.launcher"

/** The windows that Android hands to the real service. */
@RunWith(RobolectricTestRunner::class)
@Config(shadows = [CountingService::class], qualifiers = "w360dp-h800dp-mdpi")
class ServiceWindowsTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val service = Robolectric.buildService(DeviceControlAccessibilityService::class.java).create().get()
    private val counting: CountingService = Shadow.extract(service)
    private val unhurried = PassDeadline(1) { 0 }

    private fun window(app: String?, type: Int, area: Rect = Rect(0, 0, 360, 800), active: Boolean = false): AccessibilityWindowInfo {
        val window = AccessibilityWindowInfo()
        val shadow = shadowOf(window)
        shadow.setType(type)
        shadow.setBoundsInScreen(area)
        shadow.setActive(active)
        if (app != null) shadow.setRoot(AccessibilityNodeInfo().apply { packageName = app })
        return window
    }

    private fun installLauncher() {
        val name = ComponentName(LAUNCHER, "$LAUNCHER.Main")
        val packages = shadowOf(context.packageManager)
        packages.addActivityIfNotPresent(name)
        packages.addIntentFilterForActivity(
            name,
            IntentFilter(Intent.ACTION_MAIN).apply {
                addCategory(Intent.CATEGORY_HOME)
                addCategory(Intent.CATEGORY_DEFAULT)
            },
        )
    }

    @Test
    fun onePassAsksForTheWindowsOnce() = runTest {
        val app = AccessibilityWindowInfo.TYPE_APPLICATION
        shadowOf(service).setWindows(listOf(window("com.example.notes", app, active = true), window("com.example.other", app)))
        val read = service.readScreen(checkSecure = false, unhurried)
        assertEquals(listOf("com.example.notes", "com.example.other"), read.windows.map { it.packageName })
        assertEquals(1, counting.asked)
    }

    @Test
    fun theServiceTellsHomeFromHomeBelowAnOverlay() = runTest {
        installLauncher()
        val home = window(LAUNCHER, AccessibilityWindowInfo.TYPE_APPLICATION, active = true)
        val overlay = AccessibilityWindowInfo.TYPE_ACCESSIBILITY_OVERLAY
        val card = Rect(10, 100, 300, 400)
        shadowOf(service).setWindows(listOf(window(context.packageName, overlay, card), home))
        assertTrue("only the bar of this app", service.isHomeInFront(unhurried))
        shadowOf(service).setWindows(listOf(window("com.example.reader", overlay, card), home))
        assertFalse("an overlay of another service", service.isHomeInFront(unhurried))
        assertTrue("which the other reads leave out", service.readScreen(false, unhurried).windows.single().packageName == LAUNCHER)
        shadowOf(service).setWindows(listOf(window(null, overlay, card), home))
        assertFalse("an overlay nobody owns", service.isHomeInFront(unhurried))
    }
}

@Implements(AccessibilityService::class)
class CountingService : ShadowAccessibilityService() {
    var asked = 0

    @Implementation
    public override fun getWindows(): MutableList<AccessibilityWindowInfo> {
        asked++
        return super.getWindows()
    }
}
