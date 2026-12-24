package si.goat.mobile.terminal

import android.content.res.Configuration
import android.util.DisplayMetrics
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], manifest = Config.NONE)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class TerminalCanvasViewConfigTest {
  @Suppress("DEPRECATION")
  @Test
  fun configurationChangeRefreshesDensityScaledDensityPaddingAndCellMetrics() {
    val context = RuntimeEnvironment.getApplication()
    val baseMetrics = DisplayMetrics().apply {
      setTo(context.resources.displayMetrics)
      density = 2f
      scaledDensity = 2f
    }
    val baseConfig = Configuration(context.resources.configuration).apply {
      fontScale = 1f
      densityDpi = 320
    }
    @Suppress("DEPRECATION")
    context.resources.updateConfiguration(baseConfig, baseMetrics)

    val view = TerminalCanvasView(context)
    view.layout(0, 0, 600, 800)
    val initialWidth = view.cellWidthPx
    val initialHeight = view.cellHeightPx
    val initialUsableWidth = view.usableWidth()
    var metricsChangedCalls = 0
    view.onCellMetricsChanged = { metricsChangedCalls += 1 }

    val nextMetrics = DisplayMetrics().apply {
      setTo(context.resources.displayMetrics)
      density = 3f
      scaledDensity = 4.5f
    }
    val nextConfig = Configuration(context.resources.configuration).apply {
      fontScale = 1.5f
      densityDpi = 480
    }
    @Suppress("DEPRECATION")
    context.resources.updateConfiguration(nextConfig, nextMetrics)
    view.dispatchConfigurationChanged(nextConfig)

    assertEquals(1, metricsChangedCalls)
    assertEquals(600f - 2f * (8f * 3f), view.usableWidth(), 0.01f)
    assertTrue(view.usableWidth() < initialUsableWidth)
    assertTrue(view.cellWidthPx > initialWidth)
    assertTrue(view.cellHeightPx > initialHeight)
  }
}
