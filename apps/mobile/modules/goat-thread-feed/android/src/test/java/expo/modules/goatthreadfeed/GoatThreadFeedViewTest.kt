package expo.modules.goatthreadfeed

import android.app.Activity
import android.content.Context
import android.os.Looper
import android.view.View
import android.widget.FrameLayout
import androidx.recyclerview.widget.RecyclerView
import com.facebook.react.bridge.BridgeReactContext
import com.facebook.react.bridge.NativeModule
import com.facebook.react.uimanager.ThemedReactContext
import expo.modules.kotlin.AppContext
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/**
 * #5914: on Android the native feed kept its full size but showed no rows, because React Native drops the
 * requestLayout() a RecyclerView makes after its adapter changes. These tests mount the view the way React Native
 * does (a parent that ignores requestLayout, one layout pass from Yoga) and check that rows are bound afterwards.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], manifest = Config.NONE)
class GoatThreadFeedViewTest {
  /**
   * Like React Native's ReactViewGroup: Yoga sets the children's frames, so requestLayout() from below goes nowhere
   * and the parent's own measure and layout leave its children alone.
   */
  private class ReactManagedParent(context: Context) : FrameLayout(context) {
    override fun requestLayout() = Unit
    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) =
      setMeasuredDimension(MeasureSpec.getSize(widthMeasureSpec), MeasureSpec.getSize(heightMeasureSpec))
    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) = Unit
  }

  /** No JS runtime: events find no module proxy and are dropped, as before the bridge is up. */
  private class NoRuntimeReactContext(base: Context) : BridgeReactContext(base) {
    override fun isBridgeless() = true
    override fun getNativeModules(): Collection<NativeModule> = emptyList()
  }

  private fun appContext(): AppContext {
    val unsafeClass = Class.forName("sun.misc.Unsafe")
    val theUnsafe = unsafeClass.getDeclaredField("theUnsafe").apply { isAccessible = true }.get(null)
    return unsafeClass.getMethod("allocateInstance", Class::class.java).invoke(theUnsafe, AppContext::class.java) as AppContext
  }

  private fun mountFeed(): Pair<GoatThreadFeedView, RecyclerView> {
    val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
    val context = ThemedReactContext(NoRuntimeReactContext(activity), activity, null, -1)
    val parent = ReactManagedParent(activity)
    activity.setContentView(parent)
    val feed = GoatThreadFeedView(context, appContext())
    parent.addView(feed)
    // Yoga's one layout pass for the view's frame, while it holds no rows yet.
    feed.measure(View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(2000, View.MeasureSpec.EXACTLY))
    feed.layout(0, 0, 1080, 2000)
    idle()
    val list = feed.getChildAt(0) as RecyclerView
    assertEquals(0, list.childCount)
    return feed to list
  }

  private fun idle() = shadowOf(Looper.getMainLooper()).idle()

  private fun apply(feed: GoatThreadFeedView, json: String): Map<String, Any> {
    val result = feed.apply(JsonValue.parse(json))
    idle()
    return result
  }

  private fun row(id: String, kind: String, text: String) =
    """{"id":"$id","kind":"$kind","text":{"base":0,"value":"$text"}}"""

  @Test
  fun firstInsertBatchBindsRowsUnderAParentThatIgnoresRequestLayout() {
    val (feed, list) = mountFeed()
    val result = apply(feed, """{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[${row("u1", "user", "Hi")},${row("a1", "assistant", "Hello")}]}]}""")
    assertEquals(true, result["accepted"])
    assertEquals(2, list.childCount)
    assertEquals(2000, list.height)
  }

  @Test
  fun resetWindowBindsRowsAndLaterBatchesKeepBinding() {
    val (feed, list) = mountFeed()
    val first = apply(feed, """{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"resetWindow","rows":[${row("u1", "user", "Hi")},${row("a1", "assistant", "Hello")}]}]}""")
    assertEquals(true, first["accepted"])
    assertEquals(2, list.childCount)
    val second = apply(feed, """{"fromRevision":1,"revision":2,"hasMore":false,"ops":[{"op":"insert","afterId":"a1","rows":[${row("u2", "user", "Again")}]}]}""")
    assertEquals(true, second["accepted"])
    assertEquals(3, list.childCount)
  }

  @Test
  fun applyRowBatchSettlesOnceForAcceptedAndInvalidBatches() {
    val (feed, list) = mountFeed()
    val answers = mutableListOf<String>()
    feed.applyRowBatch(
      """{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[${row("u1", "user", "Hi")}]}]}""",
      resolve = { answers += "resolve:" + it["accepted"] },
      reject = { code, _ -> answers += "reject:" + code },
    )
    feed.applyRowBatch("{not json", resolve = { answers += "resolve:" + it["accepted"] }, reject = { code, _ -> answers += "reject:" + code })
    val deadline = System.currentTimeMillis() + 10_000
    while (answers.size < 2 && System.currentTimeMillis() < deadline) {
      idle()
      Thread.sleep(5) // discipline-allow: test-fixed-sleep bounded 10 s poll for the real decoder thread, then main
    }
    assertEquals(listOf("resolve:true", "resolve:false"), answers)
    assertEquals(1, list.childCount)
  }

  @Test
  fun applyRowBatchAfterCleanupRejectsInsteadOfHanging() {
    val (feed, _) = mountFeed()
    feed.cleanup()
    val answers = mutableListOf<String>()
    feed.applyRowBatch("{}", resolve = { answers += "resolve" }, reject = { code, _ -> answers += code })
    assertEquals(listOf("ERR_FEED_GONE"), answers)
  }

  @Test
  fun runRowBatchRejectsEveryFailureExactlyOnce() {
    val direct: (Runnable) -> Unit = { it.run() }
    val post: (Runnable) -> Boolean = { it.run(); true }
    val ok: (JsonValue?) -> Map<String, Any> = { mapOf("accepted" to true, "revision" to 1) }
    fun outcome(
      decoder: (Runnable) -> Unit = direct,
      main: (Runnable) -> Boolean = post,
      parse: (String) -> JsonValue? = { null },
      apply: (JsonValue?) -> Map<String, Any> = ok,
    ): List<String> {
      val answers = mutableListOf<String>()
      val logs = mutableListOf<String>()
      runRowBatch("{}", decoder, main, parse, apply, BatchSettlement({ answers += "resolve" }, { code, _ -> answers += code }), { logs += it })
      assertTrue(logs.none { it.contains("{}") })
      return answers
    }
    assertEquals(listOf("resolve"), outcome())
    assertEquals(listOf("ERR_FEED_GONE"), outcome(decoder = { throw java.util.concurrent.RejectedExecutionException() }))
    assertEquals(listOf("ERR_FEED_DECODE"), outcome(parse = { throw IllegalStateException("bad") }))
    assertEquals(listOf("ERR_FEED_MAIN"), outcome(main = { false }))
    assertEquals(listOf("ERR_FEED_APPLY"), outcome(apply = { throw IndexOutOfBoundsException() }))
    // A throw after the answer (a listener of the resolve) does not answer twice.
    val answers = mutableListOf<String>()
    runRowBatch("{}", direct, post, { null }, ok, BatchSettlement({ answers += "resolve"; throw IllegalStateException() }, { code, _ -> answers += code }), {})
    assertEquals(listOf("resolve"), answers)
  }
}
