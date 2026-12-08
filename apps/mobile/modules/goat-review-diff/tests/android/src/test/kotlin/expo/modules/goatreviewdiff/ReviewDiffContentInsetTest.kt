package expo.modules.goatreviewdiff

import android.app.Activity
import android.os.Looper
import android.view.View
import expo.modules.kotlin.AppContext
import java.util.concurrent.AbstractExecutorService
import java.util.concurrent.TimeUnit
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], manifest = Config.NONE)
class ReviewDiffContentInsetTest {
  @Test
  fun contentInsetTopShiftsScrollBoundsAndHitTesting() {
    val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
    val appContext = AppContext()
    val view = GoatReviewDiffView(activity, appContext)
    val directExecutor = object : AbstractExecutorService() {
      override fun shutdown() = Unit
      override fun shutdownNow(): MutableList<Runnable> = mutableListOf()
      override fun isShutdown(): Boolean = false
      override fun isTerminated(): Boolean = false
      override fun awaitTermination(timeout: Long, unit: TimeUnit): Boolean = true
      override fun execute(command: Runnable) = command.run()
    }
    view.javaClass.getDeclaredField("payloadDecodeExecutor").apply {
      isAccessible = true
    }.set(view, directExecutor)
    activity.setContentView(view)
    try {
      val rows = JSONArray()
      for (index in 0 until 20) {
        rows.put(
          JSONObject()
            .put("kind", "line")
            .put("id", "line-$index")
            .put("fileId", "file-1")
            .put("filePath", "a.kt")
            .put("changeType", "modified")
            .put("content", "val x = $index")
            .put("change", "context")
            .put("oldLineNumber", index + 1)
            .put("newLineNumber", index + 1),
        )
      }
      view.setRowsJson(rows.toString())
      shadowOf(Looper.getMainLooper()).idle()

      val canvas = view.getChildAt(0)
      canvas.measure(
        View.MeasureSpec.makeMeasureSpec(400, View.MeasureSpec.EXACTLY),
        View.MeasureSpec.makeMeasureSpec(300, View.MeasureSpec.EXACTLY),
      )
      canvas.layout(0, 0, 400, 300)
      val maxOffsetMethod = canvas.javaClass.getDeclaredMethod("maxVerticalOffset").apply {
        isAccessible = true
      }
      val rowHitAtMethod = canvas.javaClass.getDeclaredMethod("rowHitAt", Float::class.java).apply {
        isAccessible = true
      }

      val baseMax = maxOffsetMethod.invoke(canvas) as Int
      assertTrue(baseMax > 0)
      view.setContentInsetTop(48f)
      val expectedInsetPx = (48f * activity.resources.displayMetrics.density).toInt()
      assertEquals(baseMax + expectedInsetPx, maxOffsetMethod.invoke(canvas) as Int)
      assertNull(rowHitAtMethod.invoke(canvas, (expectedInsetPx / 2).toFloat()))
      assertTrue(rowHitAtMethod.invoke(canvas, (expectedInsetPx + 4).toFloat()) != null)
    } finally {
      view.cleanup()
      activity.finish()
      appContext.events.clear()
    }
  }
}
