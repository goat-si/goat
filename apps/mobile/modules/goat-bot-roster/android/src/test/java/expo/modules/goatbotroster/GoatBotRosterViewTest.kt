package expo.modules.goatbotroster

import android.app.Activity
import android.content.Context
import android.os.Looper
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.view.accessibility.AccessibilityNodeInfo
import android.widget.FrameLayout
import com.facebook.react.bridge.BridgeReactContext
import com.facebook.react.bridge.NativeModule
import com.facebook.react.uimanager.ThemedReactContext
import expo.modules.kotlin.AppContext
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.io.File

/**
 * The native roster mounted as React Native mounts it (a parent that ignores requestLayout, frames from Yoga):
 * layout, height requests in dp, accessibility, taps with their epoch, reuse, refusal and photo limits.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], manifest = Config.NONE)
class GoatBotRosterViewTest {
  private class ReactManagedParent(context: Context) : FrameLayout(context) {
    override fun requestLayout() = Unit
    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) =
      setMeasuredDimension(MeasureSpec.getSize(widthMeasureSpec), MeasureSpec.getSize(heightMeasureSpec))
    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) = Unit
  }

  private class NoRuntimeReactContext(base: Context) : BridgeReactContext(base) {
    override fun isBridgeless() = true
    override fun getNativeModules(): Collection<NativeModule> = emptyList()
  }

  private class Recording(context: Context, appContext: AppContext) : GoatBotRosterView(context, appContext) {
    val events = ArrayList<Pair<String, Map<String, Any>>>()
    val heights = ArrayList<Double>()
    override fun emit(name: String, payload: Map<String, Any>) { events.add(name to payload) }
    override fun requestHeight(heightDp: Double) { heights.add(heightDp) }
  }

  private fun appContext(): AppContext {
    val unsafeClass = Class.forName("sun.misc.Unsafe")
    val theUnsafe = unsafeClass.getDeclaredField("theUnsafe").apply { isAccessible = true }.get(null)
    return unsafeClass.getMethod("allocateInstance", Class::class.java).invoke(theUnsafe, AppContext::class.java) as AppContext
  }

  private fun frame(size: Double, fill: String = "#F2F2F2") =
    JSONObject().put("radius", size / 2).put("fill", fill).put("inset", JSONObject.NULL).put("ring", JSONObject.NULL)

  private fun picture(size: Double, text: String, photo: String? = null) = JSONObject()
    .put("size", size)
    .put("frame", frame(size, "#3366FF"))
    .put("content", JSONObject().put("kind", "picture").put("text", text).put("fontSize", size / 2).put("color", "#FFFFFF").put("opacity", 1))
    .put("photo", photo?.let { JSONObject().put("uri", it).put("frame", frame(size).put("radius", 5)) } ?: JSONObject.NULL)

  private fun art(size: Double) = JSONObject()
    .put("size", size)
    .put("frame", frame(size))
    .put(
      "content",
      JSONObject().put("kind", "art").put(
        "art",
        JSONObject().put("viewBox", JSONArray(listOf(2, 2, 20, 20))).put("scale", 0.86).put(
          "paths",
          JSONArray()
            .put(JSONObject().put("d", "M4 4 H20 V20 H4 Z").put("fill", "#111111"))
            .put(JSONObject().put("d", "M8 10 a1 1 0 0 1 2 0").put("stroke", "#FFFFFF").put("strokeWidth", 1.35).put("round", true))
            .put(JSONObject().put("d", "M16.8 4.2 H18.7").put("stroke", "#111111").put("strokeWidth", 1).put("transform", JSONArray(listOf(2, 0, 0, 2, -4, 0)))),
        ),
      ),
    )
    .put("photo", JSONObject.NULL)

  private fun row(
    id: String, section: String, name: String, avatar: JSONObject, status: String = "plain",
    subtitle: String = "Member bot", pin: Boolean? = null, unpin: Boolean = false, dot: Boolean = false,
  ) = JSONObject()
    .put("id", id).put("section", section).put("name", name).put("subtitle", subtitle).put("showSubtitle", false)
    .put("status", status).put("label", "Open $name. $subtitle").put("needsYouDot", dot).put("avatar", avatar)
    .put("pin", pin?.let { JSONObject().put("label", "Pin $name").put("enabled", it) } ?: JSONObject.NULL)
    .put("unpin", if (unpin) JSONObject().put("label", "Unpin $name").put("text", "Unpin") else JSONObject.NULL)

  private fun defaultRows() = listOf(
    row("main", "pinned", "GOAT", art(66.0), subtitle = "Main assistant"),
    row("b1", "pinned", "Atlas", picture(66.0, "A"), unpin = true, dot = true),
    row("b2", "list", "Scout", picture(34.0, "S"), status = "needsYou", subtitle = "Needs you · Studio", pin = true, dot = true),
    row("b3", "list", "Echo", art(34.0), subtitle = "Writes the weekly notes", pin = false),
  )

  private fun model(
    rows: List<JSONObject> = defaultRows(), populated: Boolean = true, fontScale: Double = 1.0,
    more: String? = null, epoch: String = "e1",
  ): String = JSONObject()
    .put("epoch", epoch).put("populated", populated).put("source", "live").put("fontScale", fontScale)
    .put(
      "theme",
      JSONObject().put("screen", "#FFFFFF").put("groupedCard", "#F2F2F2").put("foreground", "#111111")
        .put("foregroundMuted", "#666666").put("border", "#E0E0E0").put("rowHover", "rgba(0, 0, 0, 0.05)")
        .put("attention", "#0169CC").put("statusOnline", "#22AA55").put("icon", "#111111").put("iconMuted", "#888888"),
    )
    .put("pinIcon", JSONArray(listOf("M14 4l6 6-2 2-3-1-4 4 1 3-2 2-3.5-3.5L3 20l3.5-3.5L3 13l2-2 3 1 4-4-1-3 2-2z")))
    .put("listHeader", "Bots")
    .put("more", more?.let { JSONObject().put("label", it) } ?: JSONObject.NULL)
    .put("rows", JSONArray(rows))
    .toString()

  private fun mount(json: String, widthDp: Int = 390, heightDp: Int = 300): Recording {
    val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
    val context = ThemedReactContext(NoRuntimeReactContext(activity), activity, null, -1)
    val parent = ReactManagedParent(activity)
    activity.setContentView(parent)
    val view = Recording(context, appContext())
    parent.addView(view)
    view.setModelJson(json)
    yoga(view, widthDp, heightDp)
    return view
  }

  private fun yoga(view: View, widthDp: Int, heightDp: Int) {
    val density = view.resources.displayMetrics.density
    val w = (widthDp * density).toInt()
    val h = (heightDp * density).toInt()
    view.measure(View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY))
    view.layout(0, 0, w, h)
    shadowOf(Looper.getMainLooper()).idle()
  }

  private fun dp(view: View, px: Int) = px / view.resources.displayMetrics.density

  @Test
  fun laysOutTheGridAndRowsLikeTheReactNativeClasses() {
    for (width in listOf(320, 390, 430, 744)) {
      for (scale in listOf(1.0, 1.4, 2.0)) {
        val view = mount(model(fontScale = scale), widthDp = width)
        val main = view.tiles.getValue("main").button
        val atlas = view.tiles.getValue("b1").button
        assertEquals("grid starts after pt-3", 12f, dp(view, main.top), 1f)
        assertTrue("tiles do not overlap", main.right <= atlas.left)
        val scout = view.rows.getValue("b2").button
        val echo = view.rows.getValue("b3").button
        assertTrue("rows keep 64dp", dp(view, scout.height) >= 63.5f && dp(view, echo.height) >= 63.5f)
        assertEquals("rows stack", scout.bottom.toFloat(), echo.top.toFloat(), 2f)
        assertEquals("height ends at mb-4", dp(view, echo.bottom) + 16f, view.measuredHeightDp.toFloat(), 1.5f)
        val pin = view.rows.getValue("b2").pin
        assertEquals("pin keeps pr-3", 12f, dp(view, view.width - pin.right), 0.5f)
        assertEquals("pin owns its column", scout.right, pin.left)
        assertEquals(48f, dp(view, pin.width), 0.5f)
        assertEquals(48f, dp(view, pin.height), 0.5f)
        val unpin = view.tiles.getValue("b1").unpin
        assertEquals(4f, dp(view, unpin.top - atlas.bottom), 0.5f)
        assertEquals(48f, dp(view, unpin.height), 0.5f)
        assertTrue(unpin.width >= pin.width && unpin.left >= atlas.left && unpin.right <= atlas.right)
        assertEquals((atlas.left + atlas.right) / 2f, (unpin.left + unpin.right) / 2f, 1f)
      }
    }
  }

  @Test
  fun asksYogaForItsHeightInDpUntilYogaAppliesIt() {
    val view = mount(model())
    val height = view.measuredHeightDp
    assertEquals(listOf(height), view.heights)
    yoga(view, 390, height.toInt())
    assertEquals("a matching frame asks nothing", 1, view.heights.size)
    yoga(view, 390, 10)
    assertEquals("a dropped request is sent again", 2, view.heights.size)
    yoga(view, 390, 10)
    assertEquals("the same height against the same frame is asked once", 2, view.heights.size)
    view.setModelJson(model(rows = emptyList()))
    yoga(view, 390, height.toInt())
    assertEquals("shrinks to the empty grid", 32.0, view.heights.last(), 0.5)
  }

  @Test
  fun exposesOneButtonPerActionWithTheReactNativeLabels() {
    val view = mount(model(more = "Show more (2)"))
    val row = view.rows.getValue("b2")
    val info = AccessibilityNodeInfo.obtain()
    row.button.onInitializeAccessibilityNodeInfo(info)
    assertEquals("android.widget.Button", info.className)
    assertEquals("Open Scout. Needs you · Studio", row.button.contentDescription)
    assertEquals("bots-row-b2", info.viewIdResourceName)
    assertEquals(View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS, row.avatar.importantForAccessibility)
    val disabled = view.rows.getValue("b3").pin
    assertFalse(disabled.isEnabled)
    assertEquals(0.4f, disabled.alpha, 0.01f)
    assertEquals("Unpin", view.tiles.getValue("b1").unpinText.text.toString())
    assertEquals("Bots", view.header.text.toString())
    assertEquals(View.VISIBLE, view.more.visibility)
    // Reading order: grid, header, rows, Show more.
    val order = (0 until view.childCount).map { view.getChildAt(it) }
    assertSame(view.tiles.getValue("main").button, order.first())
    assertSame(view.more, order.last())
    assertTrue(order.indexOf(view.header) < order.indexOf(view.rows.getValue("b2").button))
  }

  @Test
  fun sendsTapsWithTheirEpoch() {
    val view = mount(model(more = "Show more (2)", epoch = "e7"))
    view.tiles.getValue("main").button.performClick()
    view.tiles.getValue("b1").unpin.performClick()
    view.rows.getValue("b2").pin.performClick()
    view.more.performClick()
    val actions = view.events.filter { it.first == "onRosterAction" }.map { it.second }
    assertEquals(listOf("open", "unpin", "pin", "toggleMore"), actions.map { it["kind"] })
    assertEquals(listOf("main", "b1", "b2", null), actions.map { it["botId"] })
    assertTrue(actions.all { it["epoch"] == "e7" })
  }

  @Test
  fun routesEdgeTapsWithoutStealingOpenOrGapTaps() {
    val view = mount(model(more = "…"), widthDp = 320, heightDp = 600)
    val tile = view.tiles.getValue("b1")
    val row = view.rows.getValue("b2")
    assertTrue(view.more.width >= row.pin.width)
    assertEquals(48f, dp(view, view.more.height), 0.5f)
    fun tap(x: Int, y: Int) {
      val now = SystemClock.uptimeMillis()
      for (action in listOf(MotionEvent.ACTION_DOWN, MotionEvent.ACTION_UP)) {
        val event = MotionEvent.obtain(now, now, action, x.toFloat(), y.toFloat(), 0)
        view.dispatchTouchEvent(event)
        event.recycle()
      }
      shadowOf(Looper.getMainLooper()).idle()
    }
    val midX = (tile.unpin.left + tile.unpin.right) / 2
    tap(midX, tile.button.bottom - 1)
    tap(midX, tile.unpin.top - 1)
    tap(tile.unpin.left, tile.unpin.top)
    tap(tile.unpin.right - 1, tile.unpin.bottom - 1)
    tap(row.button.right - 1, row.pin.top)
    tap(row.pin.left, row.pin.top)
    tap(view.more.right - 1, view.more.bottom - 1)
    val kinds = view.events.filter { it.first == "onRosterAction" }.map { it.second["kind"] }
    assertEquals(listOf("open", "unpin", "unpin", "open", "pin", "toggleMore"), kinds)
  }

  @Test
  fun keepsViewsByIdAndRefusesABadModel() {
    val view = mount(model())
    val scout = view.rows.getValue("b2")
    val rows = defaultRows().toMutableList()
    rows[2] = row("b2", "list", "Scout", picture(34.0, "S"), status = "working", subtitle = "Working 2m · Studio", pin = true)
    view.setModelJson(model(rows = rows))
    assertSame(scout, view.rows.getValue("b2"))
    assertEquals("Working 2m · Studio", scout.chipText.text.toString())
    view.setModelJson(model(rows = rows.dropLast(1)))
    assertNull(view.rows["b3"])
    view.setModelJson("{")
    assertEquals("decode", view.events.last { it.first == "onUnsupported" }.second["reason"])
    assertSame(scout, view.rows.getValue("b2"))
  }

  @Test
  fun refusesBadColoursAndPaths() {
    // Leave Q one coordinate short, with no trailing path data to complete it.
    val badPath = JSONObject(model()).put("pinIcon", JSONArray().put("M14 4 Q6 6 2")).toString()
    assertEquals("path:pin", mount(badPath).events.single { it.first == "onUnsupported" }.second["reason"])
    val badColour = model().replace("\"screen\":\"#FFFFFF\"", "\"screen\":\"oklch(1 0 0)\"")
    assertEquals("color:screen", mount(badColour).events.single { it.first == "onUnsupported" }.second["reason"])
  }

  @Test
  @GraphicsMode(GraphicsMode.Mode.NATIVE) // The legacy bitmap shadow accepts invalid image data.
  fun loadsPhotosOnlyFromTheAppAndFallsBackToTheFace() {
    val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
    val loader = RosterImageLoader(listOf(activity.cacheDir))
    assertNull(loader.source("https://example.com/a.png"))
    assertNull(loader.source("file:///etc/hosts"))
    assertNull(loader.source("file://" + activity.cacheDir.path + "/../../etc/hosts"))
    assertNotNull(loader.source("file://" + File(activity.cacheDir, "a.png").path))
    assertNull(loader.source("data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="))
    assertNull(loader.source("data:image/png,abc"))
    assertNull(loader.source("data:image/png;base64," + "A".repeat(RosterImageLoader.MAX_BYTES * 2)))
    val rows = listOf(row("p", "pinned", "Photo", picture(66.0, "P", photo = "data:image/png;base64,AAAAAAAA")))
    val view = mount(model(rows = rows))
    val avatar = view.tiles.getValue("p").avatar
    val deadline = System.currentTimeMillis() + 5_000
    while (avatar.failedPhoto == null && System.currentTimeMillis() < deadline) {
      // discipline-allow: test-fixed-sleep Poll the asynchronous decoder result, bounded by the deadline above.
      Thread.sleep(10)
      shadowOf(Looper.getMainLooper()).idle()
    }
    assertEquals("data:image/png;base64,AAAAAAAA", avatar.failedPhoto)
    assertNull(avatar.shownPhoto)
  }

  @Test
  fun boundsDecodedPhotosForAnyAspectRatio() {
    // A square photo samples down while its side still covers the avatar.
    assertEquals(16, RosterImageLoader.sampleSize(4000, 4000, 198))
    // A 40000x10 panorama: the short side alone would keep sample 1; the bounds force it down.
    val sample = RosterImageLoader.sampleSize(40000, 10, 198)
    assertTrue(40000 / sample <= RosterImageLoader.MAX_DECODED_SIDE)
    // A tall, large photo stays under the pixel budget.
    val tall = RosterImageLoader.sampleSize(3000, 9000, 198)
    assertTrue((3000L / tall) * (9000L / tall) <= RosterImageLoader.MAX_DECODED_PIXELS)
  }

  @Test
  fun armsOneFirstFrameStampOnlyForAPopulatedModel() {
    val view = mount(model(populated = false))
    assertFalse(view.awaitingFirstFrame)
    view.setModelJson(model(populated = true))
    assertTrue(view.awaitingFirstFrame)
    view.setModelJson(model(populated = false))
    assertFalse(view.awaitingFirstFrame)
    view.setModelJson(model(populated = true))
    assertTrue(view.awaitingFirstFrame)
  }
}
