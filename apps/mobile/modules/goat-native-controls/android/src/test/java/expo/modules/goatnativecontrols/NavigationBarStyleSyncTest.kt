package expo.modules.goatnativecontrols

import android.app.Activity
import android.os.Build
import android.view.WindowManager
import androidx.core.view.WindowCompat
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [28])
class NavigationBarStyleSyncTest {
  @Test
  fun api24And25ForceDarkSurfaceAndDarkBarAppearanceSoLightIconsStayLegible() {
    for (sdk in listOf(Build.VERSION_CODES.N, Build.VERSION_CODES.N_MR1)) {
      val lightTheme = resolveNavigationBarStyle(light = true, sdkInt = sdk)
      assertNull(lightTheme.enforceContrast)
      assertFalse(lightTheme.lightNavigationBar)
      assertEquals(RECESSED_DARK_NAV_BAR_COLOR, lightTheme.backgroundColor)

      val darkTheme = resolveNavigationBarStyle(light = false, sdkInt = sdk)
      assertNull(darkTheme.enforceContrast)
      assertFalse(darkTheme.lightNavigationBar)
      assertEquals(RECESSED_DARK_NAV_BAR_COLOR, darkTheme.backgroundColor)
    }
  }

  @Test
  fun api26Through28SyncLightAndDarkSurfaceWithMatchingBarAppearance() {
    for (sdk in listOf(Build.VERSION_CODES.O, Build.VERSION_CODES.O_MR1, Build.VERSION_CODES.P)) {
      val lightTheme = resolveNavigationBarStyle(light = true, sdkInt = sdk)
      assertNull(lightTheme.enforceContrast)
      assertTrue(lightTheme.lightNavigationBar)
      assertEquals(RECESSED_LIGHT_NAV_BAR_COLOR, lightTheme.backgroundColor)

      val darkTheme = resolveNavigationBarStyle(light = false, sdkInt = sdk)
      assertNull(darkTheme.enforceContrast)
      assertFalse(darkTheme.lightNavigationBar)
      assertEquals(RECESSED_DARK_NAV_BAR_COLOR, darkTheme.backgroundColor)
    }
  }

  @Test
  fun api29PlusDisablesContrastScrimAndDelegatesBarSurfaceToEdgeToEdge() {
    val lightTheme = resolveNavigationBarStyle(light = true, sdkInt = Build.VERSION_CODES.Q)
    assertEquals(false, lightTheme.enforceContrast)
    assertTrue(lightTheme.lightNavigationBar)
    assertNull(lightTheme.backgroundColor)

    val darkTheme = resolveNavigationBarStyle(light = false, sdkInt = 34)
    assertEquals(false, darkTheme.enforceContrast)
    assertFalse(darkTheme.lightNavigationBar)
    assertNull(darkTheme.backgroundColor)
  }

  @Test
  @Suppress("DEPRECATION")
  fun applyNavigationBarStyleUpdatesFlagsSurfaceAndAppearanceOnApi28AndApi24() {
    val activity = Robolectric.buildActivity(Activity::class.java).create().get()
    val window = activity.window
    val controller = WindowCompat.getInsetsController(window, window.decorView)
    window.addFlags(WindowManager.LayoutParams.FLAG_TRANSLUCENT_NAVIGATION)

    applyNavigationBarStyle(window, light = true, sdkInt = Build.VERSION_CODES.P)

    assertEquals(0, window.attributes.flags and WindowManager.LayoutParams.FLAG_TRANSLUCENT_NAVIGATION)
    assertTrue((window.attributes.flags and WindowManager.LayoutParams.FLAG_DRAWS_SYSTEM_BAR_BACKGROUNDS) != 0)
    assertEquals(RECESSED_LIGHT_NAV_BAR_COLOR, window.navigationBarColor)
    assertTrue(controller.isAppearanceLightNavigationBars)

    applyNavigationBarStyle(window, light = false, sdkInt = Build.VERSION_CODES.P)
    assertEquals(RECESSED_DARK_NAV_BAR_COLOR, window.navigationBarColor)
    assertFalse(controller.isAppearanceLightNavigationBars)

    applyNavigationBarStyle(window, light = true, sdkInt = Build.VERSION_CODES.N)
    assertEquals(RECESSED_DARK_NAV_BAR_COLOR, window.navigationBarColor)
    assertFalse(controller.isAppearanceLightNavigationBars)
  }
}
