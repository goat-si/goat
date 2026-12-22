package si.goat.mobile

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.material3.LocalContentColor
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.core.view.WindowCompat
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.applySystemBarAppearance

/** In Dark, the back arrow of the settings pages and the status bar icons were black on black. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta21DarkChromeTest {
    @Test
    fun anIconWithoutItsOwnTintUsesTheThemesForeground() {
        for ((dark, expected) in listOf(true to GoatTokens.DarkColors.foreground, false to GoatTokens.LightColors.foreground)) {
            var tint: Color? = null
            val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
            controller.get().setContent { GoatNativeTheme(darkTheme = dark) { tint = LocalContentColor.current } }
            assertEquals("dark=$dark", expected, tint)
            controller.pause().stop().destroy()
        }
    }

    @Test
    fun systemBarIconsFollowTheAppsTheme() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val window = controller.get().window
        for (dark in listOf(true, false)) {
            controller.get().applySystemBarAppearance(dark)
            val bars = WindowCompat.getInsetsController(window, window.decorView)
            assertEquals("status bar, dark=$dark", !dark, bars.isAppearanceLightStatusBars)
            assertEquals("navigation bar, dark=$dark", !dark, bars.isAppearanceLightNavigationBars)
        }
        controller.pause().stop().destroy()
    }

    /** Android 8 and 9 paint the navigation bar, so its colour has to change together with the icons. */
    @Test
    @Config(sdk = [28])
    fun theNavigationBarOfAndroid9ContrastsWithItsIcons() {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val window = controller.get().window
        controller.get().enableEdgeToEdge() // As MainActivity does first, with the phone in Light.
        for (dark in listOf(true, false)) {
            controller.get().applySystemBarAppearance(dark)
            val darkIcons = WindowCompat.getInsetsController(window, window.decorView).isAppearanceLightNavigationBars
            @Suppress("DEPRECATION") val barIsLight = Color(window.navigationBarColor).copy(alpha = 1f).luminance() > 0.5f
            assertEquals("dark=$dark", !dark, darkIcons)
            assertEquals("dark=$dark", darkIcons, barIsLight)
        }
        controller.pause().stop().destroy()
    }
}
