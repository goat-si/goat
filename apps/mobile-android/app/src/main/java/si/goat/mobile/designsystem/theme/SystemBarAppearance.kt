package si.goat.mobile.designsystem.theme

import android.view.Window
import androidx.core.view.WindowCompat

/** Status and navigation bar icons follow the app's own Light or Dark choice, which can differ from the phone's. */
internal fun applySystemBarAppearance(window: Window, darkTheme: Boolean) {
    WindowCompat.getInsetsController(window, window.decorView).run {
        isAppearanceLightStatusBars = !darkTheme
        isAppearanceLightNavigationBars = !darkTheme
    }
}
