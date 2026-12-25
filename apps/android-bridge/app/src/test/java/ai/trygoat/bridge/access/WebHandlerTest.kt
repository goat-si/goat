package ai.trygoat.bridge.access

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf

@RunWith(RobolectricTestRunner::class)
class WebHandlerTest {
    private val context = ApplicationProvider.getApplicationContext<Context>()
    private val service = Robolectric.buildService(DeviceControlAccessibilityService::class.java).get()

    private fun install(name: ComponentName, scheme: String) {
        val packages = shadowOf(context.packageManager)
        packages.addActivityIfNotPresent(name)
        packages.addIntentFilterForActivity(
            name,
            IntentFilter(Intent.ACTION_VIEW).apply {
                addCategory(Intent.CATEGORY_DEFAULT)
                addCategory(Intent.CATEGORY_BROWSABLE)
                addDataScheme(scheme)
            },
        )
    }

    @Test
    fun theOneAppThatOpensTheAddressIsNamed() {
        assertNull(service.handlerOf("https://example.com"))
        install(ComponentName("com.example.browser", "com.example.browser.Main"), "https")
        assertEquals("com.example.browser", service.handlerOf("https://example.com"))
        assertNull(service.handlerOf("http://example.com"))
    }

    @Test
    fun theChooserOfAndroidIsNoApp() {
        install(ComponentName("com.example.one", "com.example.one.Main"), "https")
        install(ComponentName("com.example.two", "com.example.two.Main"), "https")
        shadowOf(context.packageManager).setShouldShowActivityChooser(true)
        assertNull(service.handlerOf("https://example.com"))
    }
}
