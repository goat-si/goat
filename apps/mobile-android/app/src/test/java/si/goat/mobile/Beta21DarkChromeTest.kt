package si.goat.mobile

import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.material3.LocalContentColor
import androidx.compose.ui.graphics.Color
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
            applySystemBarAppearance(window, dark)
            val bars = WindowCompat.getInsetsController(window, window.decorView)
            assertEquals("status bar, dark=$dark", !dark, bars.isAppearanceLightStatusBars)
            assertEquals("navigation bar, dark=$dark", !dark, bars.isAppearanceLightNavigationBars)
        }
        controller.pause().stop().destroy()
    }
}
