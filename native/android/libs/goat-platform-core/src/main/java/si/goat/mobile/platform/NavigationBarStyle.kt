package si.goat.mobile.platform

import android.os.Build
import android.view.Window
import android.view.WindowManager
import androidx.core.view.WindowCompat

const val RECESSED_LIGHT_NAV_BAR_COLOR = 0xFFF1F2F4.toInt()
const val RECESSED_DARK_NAV_BAR_COLOR = 0xFF0B0B0D.toInt()

data class NavigationBarStyleSpec(
  val enforceContrast: Boolean?,
  /** Maps directly to `WindowInsetsControllerCompat.isAppearanceLightNavigationBars` (true = light bar with dark icons). */
  val lightNavigationBar: Boolean,
  val backgroundColor: Int?,
)

fun resolveNavigationBarStyle(light: Boolean, sdkInt: Int): NavigationBarStyleSpec =
  when {
    sdkInt >= Build.VERSION_CODES.Q -> NavigationBarStyleSpec(
      enforceContrast = false,
      lightNavigationBar = light,
      backgroundColor = null,
    )
    sdkInt >= Build.VERSION_CODES.O -> NavigationBarStyleSpec(
      enforceContrast = null,
      lightNavigationBar = light,
      backgroundColor = if (light) RECESSED_LIGHT_NAV_BAR_COLOR else RECESSED_DARK_NAV_BAR_COLOR,
    )
    else -> NavigationBarStyleSpec(
      // API 24-25 cannot render dark system nav icons; keep a dark Recessed Precision bar so always-light icons stay legible.
      enforceContrast = null,
      lightNavigationBar = false,
      backgroundColor = RECESSED_DARK_NAV_BAR_COLOR,
    )
  }

fun applyNavigationBarStyle(
  window: Window,
  light: Boolean,
  sdkInt: Int = Build.VERSION.SDK_INT,
) {
  val spec = resolveNavigationBarStyle(light, sdkInt)
  if (spec.enforceContrast != null && sdkInt >= Build.VERSION_CODES.Q) {
    window.isNavigationBarContrastEnforced = spec.enforceContrast
  }
  if (spec.backgroundColor != null) {
    @Suppress("DEPRECATION")
    window.clearFlags(WindowManager.LayoutParams.FLAG_TRANSLUCENT_NAVIGATION)
    window.addFlags(WindowManager.LayoutParams.FLAG_DRAWS_SYSTEM_BAR_BACKGROUNDS)
    @Suppress("DEPRECATION")
    window.navigationBarColor = spec.backgroundColor
  }
  val controller = WindowCompat.getInsetsController(window, window.decorView)
  controller.isAppearanceLightNavigationBars = spec.lightNavigationBar
}
