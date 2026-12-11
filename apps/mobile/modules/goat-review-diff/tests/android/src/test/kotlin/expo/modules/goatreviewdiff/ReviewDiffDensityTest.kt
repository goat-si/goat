package expo.modules.goatreviewdiff

import android.app.Activity
import android.content.res.Configuration
import android.util.DisplayMetrics
import android.view.View
import expo.modules.kotlin.AppContext
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], manifest = Config.NONE)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ReviewDiffDensityTest {
  @Test
  fun repeatedDensityAndFontScaleChangesRebuildStyleInsetsDrawingAndHitGeometry() {
    val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
    val initMetrics = DisplayMetrics().apply {
      setTo(activity.resources.displayMetrics)
      density = 2f
      scaledDensity = 2f
    }
    val initConfig = Configuration(activity.resources.configuration).apply {
      fontScale = 1f
      densityDpi = 320
    }
    @Suppress("DEPRECATION")
    activity.resources.updateConfiguration(initConfig, initMetrics)

    val view = GoatReviewDiffView(activity, AppContext())
    activity.setContentView(view)
    val canvas = view.getChildAt(0)
    val spec = View.MeasureSpec.makeMeasureSpec(600, View.MeasureSpec.EXACTLY)
    canvas.measure(spec, spec)
    canvas.layout(0, 0, 600, 800)

    try {
      view.setStyleJson("{\"codeFontSize\":12,\"gutterWidth\":60,\"fileHeaderHeight\":40}")
      view.setRowHeight(20f)
      view.setContentInsetTop(10f)
      view.setContentInsetBottom(8f)

      val fileRow = DiffRow(
        kind = "file", id = "f1", fileId = "f1", filePath = "a.kt", previousPath = null,
        changeType = "modified", additions = 1, deletions = 0, text = "", content = "",
        change = "context", oldLineNumber = null, newLineNumber = null,
        wordDiffRanges = emptyList(), commentText = "", commentRangeLabel = "",
        commentSectionTitle = "",
      )
      val lineRow = DiffRow(
        kind = "line", id = "l1", fileId = "f1", filePath = "a.kt", previousPath = null,
        changeType = "modified", additions = 1, deletions = 0, text = "", content = "val x = 1",
        change = "add", oldLineNumber = null, newLineNumber = 1,
        wordDiffRanges = emptyList(), commentText = "", commentRangeLabel = "",
        commentSectionTitle = "",
      )
      val noticeRow = DiffRow(
        kind = "notice", id = "n1", fileId = "f1", filePath = "a.kt", previousPath = null,
        changeType = "modified", additions = 0, deletions = 0, text = "Binary file", content = "",
        change = "context", oldLineNumber = null, newLineNumber = null,
        wordDiffRanges = emptyList(), commentText = "", commentRangeLabel = "",
        commentSectionTitle = "",
      )
      val commentRow = DiffRow(
        kind = "comment", id = "c1", fileId = "f1", filePath = "a.kt", previousPath = null,
        changeType = "modified", additions = 0, deletions = 0, text = "", content = "",
        change = "context", oldLineNumber = null, newLineNumber = null,
        wordDiffRanges = emptyList(), commentText = "Check bounds", commentRangeLabel = "L1",
        commentSectionTitle = "",
      )
      call(canvas, "setRows", listOf(fileRow, lineRow, noticeRow, commentRow))

      fun canvasStyle(): DiffStyle = field(canvas, "style") as DiffStyle
      fun drawingDensity(): Float = (field(canvas, "drawing") as ReviewDiffCanvasDrawing).density
      fun canvasDensity(): Float = field(canvas, "density") as Float
      fun rowTop(index: Int): Int = call(canvas, "rowTop", index) as Int
      fun rowSpan(index: Int): Int {
        val offsets = field(canvas, "rowOffsets") as IntArray
        return offsets[index + 1] - offsets[index]
      }

      assertEquals(2f, canvasDensity(), 0.001f)
      assertEquals(2f, drawingDensity(), 0.001f)
      assertEquals(24f, canvasStyle().codeFontSizePx, 0.01f)
      assertEquals(120f, canvasStyle().gutterWidthPx, 0.01f)
      assertEquals(40f, canvasStyle().rowHeightPx, 0.01f)
      assertEquals(80f, canvasStyle().fileHeaderHeightPx, 0.01f)
      assertEquals(20, canvas.paddingTop)
      assertEquals(16, canvas.paddingBottom)
      assertEquals(80, rowTop(1))
      assertEquals(40, rowSpan(1))
      assertEquals(88, rowSpan(2))
      assertEquals(248, rowSpan(3))

      // Transition to density 3.0, fontScale 1.5 (scaledDensity = 4.5):
      // rowHeight, fileHeaderHeight, gutterWidth, notice, and comment heights all scale
      // consistently with fontScale so text is never clipped vertically.
      val hiMetrics = DisplayMetrics().apply {
        setTo(activity.resources.displayMetrics)
        density = 3f
        scaledDensity = 4.5f
      }
      val hiConfig = Configuration(activity.resources.configuration).apply {
        fontScale = 1.5f
        densityDpi = 480
      }
      @Suppress("DEPRECATION")
      activity.resources.updateConfiguration(hiConfig, hiMetrics)
      view.dispatchConfigurationChanged(hiConfig)

      assertEquals(3f, canvasDensity(), 0.001f)
      assertEquals(3f, drawingDensity(), 0.001f)
      assertEquals(12f * 4.5f, canvasStyle().codeFontSizePx, 0.01f)
      assertEquals(60f * 4.5f, canvasStyle().gutterWidthPx, 0.01f)
      assertEquals(20f * 4.5f, canvasStyle().rowHeightPx, 0.01f)
      assertEquals(40f * 4.5f, canvasStyle().fileHeaderHeightPx, 0.01f)
      assertTrue(canvasStyle().rowHeightPx > canvasStyle().codeFontSizePx * 1.4f)
      assertTrue(canvasStyle().fileHeaderHeightPx > canvasStyle().fileHeaderFontSizePx * 1.8f)
      assertEquals(30, canvas.paddingTop)
      assertEquals(24, canvas.paddingBottom)
      assertEquals(180, rowTop(1))
      assertEquals(90, rowSpan(1))
      assertEquals((44f * 4.5f).toInt(), rowSpan(2))
      assertEquals((124f * 4.5f).toInt(), rowSpan(3))

      val drawing = field(canvas, "drawing") as ReviewDiffCanvasDrawing
      val hiCheckbox = drawing.fileHeaderCheckboxRect(0, 180, 600, canvasStyle())
      val hiHit = drawing.fileHeaderCheckboxHitRect(0, 180, 600, canvasStyle())
      assertEquals(60f, hiCheckbox.width(), 0.01f)
      assertTrue(hiHit.contains(hiCheckbox.left - 13f * 3f, 90f))

      // Transition to large accessibility fontScale 2.0 at density 2.0 (scaledDensity = 4.0)
      val xxlMetrics = DisplayMetrics().apply {
        setTo(activity.resources.displayMetrics)
        density = 2f
        scaledDensity = 4f
      }
      val xxlConfig = Configuration(activity.resources.configuration).apply {
        fontScale = 2f
        densityDpi = 320
      }
      @Suppress("DEPRECATION")
      activity.resources.updateConfiguration(xxlConfig, xxlMetrics)
      view.dispatchConfigurationChanged(xxlConfig)

      assertEquals(12f * 4f, canvasStyle().codeFontSizePx, 0.01f)
      assertEquals(20f * 4f, canvasStyle().rowHeightPx, 0.01f)
      assertEquals(40f * 4f, canvasStyle().fileHeaderHeightPx, 0.01f)
      assertTrue(canvasStyle().rowHeightPx >= canvasStyle().codeFontSizePx * 1.45f)
      assertEquals(80, rowSpan(1))

      // Transition back to density 2.0, fontScale 1.0
      @Suppress("DEPRECATION")
      activity.resources.updateConfiguration(initConfig, initMetrics)
      view.dispatchConfigurationChanged(initConfig)

      assertEquals(2f, canvasDensity(), 0.001f)
      assertEquals(2f, drawingDensity(), 0.001f)
      assertEquals(24f, canvasStyle().codeFontSizePx, 0.01f)
      assertEquals(40f, canvasStyle().rowHeightPx, 0.01f)
      assertEquals(80f, canvasStyle().fileHeaderHeightPx, 0.01f)
      assertEquals(120f, canvasStyle().gutterWidthPx, 0.01f)
      assertEquals(20, canvas.paddingTop)
      assertEquals(16, canvas.paddingBottom)
      assertEquals(80, rowTop(1))
      assertEquals(40, rowSpan(1))
    } finally {
      view.cleanup()
      activity.finish()
    }
  }

  private fun call(target: Any, name: String, vararg args: Any): Any? = target.javaClass
    .declaredMethods.single { it.name == name && it.parameterCount == args.size }
    .apply { isAccessible = true }.invoke(target, *args)

  private fun field(target: Any, name: String): Any? = target.javaClass.getDeclaredField(name)
    .apply { isAccessible = true }.get(target)
}
