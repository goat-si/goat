package expo.modules.goatthreadfeed

import android.app.Activity
import android.content.Context
import android.os.Looper
import android.view.View
import android.widget.FrameLayout
import androidx.recyclerview.widget.RecyclerView
import com.facebook.react.bridge.BridgeReactContext
import com.facebook.react.bridge.JavaOnlyArray
import com.facebook.react.bridge.JavaOnlyMap
import com.facebook.react.bridge.NativeModule
import com.facebook.react.uimanager.ThemedReactContext
import expo.modules.kotlin.AppContext
import expo.modules.kotlin.viewevent.ViewEvent
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.annotation.RealObject
import org.robolectric.annotation.Resetter
import org.robolectric.util.ReflectionHelpers

/**
 * #5914: on Android the native feed kept its full size but showed no rows, because React Native drops the
 * requestLayout() a RecyclerView makes after its adapter changes. These tests mount the view the way React Native
 * does (a parent that ignores requestLayout, one layout pass from Yoga) and check that rows are bound afterwards.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], manifest = Config.NONE)
class GoatThreadFeedViewTest {
  @Before
  fun registerTestBackend() {
    FeedReducerRegistry.register { TestFeedReducerBackend() }
  }

  @After
  fun clearTestBackend() {
    FeedReducerRegistry.clearForTesting()
  }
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

  // Observe the Expo callback where it would otherwise drop the event without a JS runtime.
  @Implements(ViewEvent::class, isInAndroidSdk = false)
  class VisibleRangeEvents {
    @RealObject lateinit var event: ViewEvent<*>

    @Implementation
    fun invoke(payload: Any?) {
      if (ReflectionHelpers.getField<String>(event, "name") == "onVisibleRangeChange") {
        ranges.add((payload as Map<*, *>).toMap())
      }
    }

    companion object {
      val ranges = mutableListOf<Map<*, *>>()

      @JvmStatic
      @Resetter
      fun clear() = ranges.clear()
    }
  }

  private fun send(feed: GoatThreadFeedView, from: Int, op: String) {
    val result = apply(feed, """{"fromRevision":$from,"revision":${from + 1},"hasMore":false,"ops":[$op]}""")
    assertEquals(true, result["accepted"])
  }

  private fun resetWindow(answer: String) =
    """{"op":"resetWindow","rows":[${row("u1", "user", "Hi")},${row("a1", "assistant", answer)}]}"""

  private fun range(revision: Long) = mapOf("firstRowId" to "u1", "lastRowId" to "a1", "revision" to revision)

  @Test
  @Config(shadows = [VisibleRangeEvents::class])
  fun visibleRangeWaitsForLayoutAfterResetWithUnchangedEndpoints() {
    val (feed, list) = mountFeed()
    VisibleRangeEvents.clear() // Ignore the empty viewport from the initial Yoga pass.
    val ranges = VisibleRangeEvents.ranges

    send(feed, 0, resetWindow("Hello"))
    assertEquals(listOf(range(1)), ranges)
    // Drain the posted range check while the adapter still has the old layout.
    list.suppressLayout(true)
    try {
      send(feed, 1, resetWindow("Updated answer"))
      assertTrue(list.hasPendingAdapterUpdates())
      assertEquals("no new revision against stale rows", listOf(range(1)), ranges)
    } finally {
      list.suppressLayout(false)
    }
    idle()
    assertFalse(list.hasPendingAdapterUpdates())
    assertEquals(listOf(range(1), range(2)), ranges)
  }

  @Test
  @Config(shadows = [VisibleRangeEvents::class])
  fun visibleRangeCoalescesTextAppendsButReportsAnInsertedDivider() {
    val (feed, list) = mountFeed()
    VisibleRangeEvents.clear()
    val ranges = VisibleRangeEvents.ranges
    send(feed, 0, resetWindow("H"))
    assertEquals(listOf(range(1)), ranges)
    for (from in 1..5) {
      send(feed, from, """{"op":"appendText","id":"a1","lane":"text","offset":$from,"text":"x","base":0}""")
      assertFalse(list.hasPendingAdapterUpdates())
      assertEquals("unchanged viewport after append $from", listOf(range(1)), ranges)
    }
    val divider = separatorRow("unread-divider", "New")
    send(feed, 6, """{"op":"insert","afterId":"u1","rows":[$divider]}""")
    assertEquals(listOf("u1", "unread-divider", "a1"), boundRowIds(list, 3))
    assertEquals(listOf(range(1), range(7)), ranges)
  }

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
    val okReduce: (String) -> FeedBackendOutcome = { _ ->
      FeedBackendOutcome.Rejected(0L, FeedRejection.INVALID, -1)
    }
    val okCommit: (FeedBackendOutcome) -> Map<String, Any> = { _ ->
      mapOf("accepted" to true, "revision" to 1L)
    }
    fun outcome(
      decoder: (Runnable) -> Unit = direct,
      main: (Runnable) -> Boolean = post,
      reduce: (String) -> FeedBackendOutcome = okReduce,
      commitOnMain: (FeedBackendOutcome) -> Map<String, Any> = okCommit,
    ): List<String> {
      val answers = mutableListOf<String>()
      val logs = mutableListOf<String>()
      var latched: String? = null
      runRowBatch(
        payload = "{}",
        decoder = decoder,
        main = main,
        latchedFailureCode = { latched },
        latchFailure = { if (latched == null) latched = it },
        reduce = reduce,
        commitOnMain = commitOnMain,
        settlement = BatchSettlement({ answers += "resolve" }, { code, _ -> answers += code }),
        log = { logs += it },
      )
      assertTrue(logs.none { it.contains("{}") })
      return answers
    }
    assertEquals(listOf("resolve"), outcome())
    assertEquals(listOf("ERR_FEED_GONE"), outcome(decoder = { throw java.util.concurrent.RejectedExecutionException() }))
    assertEquals(listOf("ERR_FEED_DECODE"), outcome(reduce = { throw IllegalStateException("bad") }))
    assertEquals(
      listOf("ERR_FEED_BACKEND_UNAVAILABLE"),
      outcome(reduce = { throw FeedBackendException("ERR_FEED_BACKEND_UNAVAILABLE", "missing") }),
    )
    assertEquals(listOf("ERR_FEED_MAIN"), outcome(main = { false }))
    assertEquals(listOf("ERR_FEED_APPLY"), outcome(commitOnMain = { throw IndexOutOfBoundsException() }))
    // A throw after the answer (a listener of the resolve) does not answer twice.
    val answers = mutableListOf<String>()
    runRowBatch(
      payload = "{}",
      decoder = direct,
      main = post,
      latchedFailureCode = { null },
      latchFailure = {},
      reduce = okReduce,
      commitOnMain = okCommit,
      settlement = BatchSettlement({ answers += "resolve"; throw IllegalStateException() }, { code, _ -> answers += code }),
      log = {},
    )
    assertEquals(listOf("resolve"), answers)
  }

  private fun statusRow(id: String, text: String) =
    """{"id":"$id","kind":"status","tone":"info","text":{"base":0,"value":"$text"}}"""

  private fun separatorRow(id: String, label: String) =
    """{"id":"$id","kind":"separator","label":"$label"}"""

  private fun relayout(feed: GoatThreadFeedView) {
    feed.measure(View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY), View.MeasureSpec.makeMeasureSpec(2000, View.MeasureSpec.EXACTLY))
    feed.layout(0, 0, 1080, 2000)
    idle()
  }

  private fun holderAt(feed: GoatThreadFeedView, list: RecyclerView, position: Int): FeedHolder {
    list.scrollToPosition(position)
    relayout(feed)
    val holder = list.findViewHolderForAdapterPosition(position) as? FeedHolder
    assertNotNull("expected attached FeedHolder at position $position", holder)
    return holder!!
  }

  private fun boundRowIds(list: RecyclerView, count: Int): List<String> =
    (0 until count).map { pos ->
      val holder = list.findViewHolderForAdapterPosition(pos) as? FeedHolder
      assertNotNull("expected holder at $pos", holder)
      holder!!.row!!.id
    }

  @Test
  fun catchUpBatch3000RowsMaintainsOrderAndReplacesReloadedViewHolder() {
    val (feed, list) = mountFeed()
    val held = 3000
    val initRows = (0 until held).joinToString(",") { statusRow("h$it", "row $it") }
    val initRes = apply(feed, """{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[$initRows]}]}""")
    assertEquals(true, initRes["accepted"])
    val adapter = list.adapter!!
    assertEquals(held, adapter.itemCount)

    // Lay out h1000 on screen before the reload so RecyclerView holds an attached STATUS holder for it.
    val oldH0StableId = adapter.getItemId(0)
    val oldH1000StableId = adapter.getItemId(1000)
    val oldH1000Holder = holderAt(feed, list, 1000)
    assertEquals(FeedKind.STATUS.ordinal, oldH1000Holder.itemViewType)
    assertEquals("h1000", oldH1000Holder.row?.id)

    // Parity with iOS PR #5958 checkCatchUpBatch: insert after every 3rd row, remove last 200, reload 50 as separator.
    val ops = ArrayList<String>()
    val expectedIds = ArrayList<String>(held + 1000)
    for (i in 0 until held - 200) {
      expectedIds.add("h$i")
      if (i % 3 == 0) {
        ops.add("""{"op":"insert","afterId":"h$i","rows":[${statusRow("n$i-0", "row $i")}]}""")
        expectedIds.add("n$i-0")
      }
    }
    ops.add("""{"op":"remove","ids":[${(held - 200 until held).joinToString(",") { "\"h$it\"" }}]}""")
    ops.add("""{"op":"remove","ids":[${(1000 until 1050).joinToString(",") { "\"h$it\"" }}]}""")
    ops.add("""{"op":"insert","afterId":"h999","rows":[${(1000 until 1050).joinToString(",") { separatorRow("h$it", "again $it") }}]}""")
    // Moving h1000..h1049 after h999 puts them right after h999 (before n999-0!).
    val expectedAfter = ArrayList<String>(expectedIds.size)
    for (id in expectedIds) {
      if (id.startsWith("h") && id.substring(1).toInt() in 1000 until 1050) continue
      expectedAfter.add(id)
      if (id == "h999") {
        for (k in 1000 until 1050) expectedAfter.add("h$k")
      }
    }

    val decoded = JsonValue.parse("""{"fromRevision":1,"revision":2,"hasMore":false,"ops":[${ops.joinToString(",")}]}""")
    val t0 = System.nanoTime()
    val res = feed.apply(decoded)
    idle()
    val elapsedMs = (System.nanoTime() - t0) / 1_000_000.0
    println("Robolectric catch-up batch ($held held rows, ${ops.size} ops): ${"%.2f".format(elapsedMs)} ms")
    assertEquals(true, res["accepted"])
    assertEquals(expectedAfter.size, adapter.itemCount)
    // Surviving non-reloaded row h0 keeps its stableId.
    assertEquals(oldH0StableId, adapter.getItemId(0))

    val newH1000Pos = expectedAfter.indexOf("h1000")
    assertNotEquals(oldH1000StableId, adapter.getItemId(newH1000Pos))
    val newH1000Holder = holderAt(feed, list, newH1000Pos)
    assertEquals(FeedKind.SEPARATOR.ordinal, newH1000Holder.itemViewType)
    assertNotSame(oldH1000Holder, newH1000Holder)
    assertEquals("h1000", newH1000Holder.row?.id)
    assertEquals(FeedKind.SEPARATOR, newH1000Holder.row?.kind)
    // Spot-check neighbors around the reloaded block: h999 before h1000, n999-0 after h1049.
    assertEquals("h999", holderAt(feed, list, newH1000Pos - 1).row?.id)
    assertEquals("n999-0", holderAt(feed, list, newH1000Pos + 50).row?.id)
  }

  @Test
  fun movedReloadAndSwappedReloadsOrderCorrectlyWithFreshStableIds() {
    // 1. Single moved reload (PR #5958 regression): [u1, st1, a1] -> [a1, u1, st1]
    val (feed, list) = mountFeed()
    apply(feed, """{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[${row("u1", "user", "q")},${statusRow("st1", "s")},${row("a1", "assistant", "a")}]}]}""")
    val adapter = list.adapter!!
    val u1Id = adapter.getItemId(0)
    val st1Id = adapter.getItemId(1)
    val a1Id = adapter.getItemId(2)
    val res = apply(feed, """{"fromRevision":1,"revision":2,"hasMore":false,"ops":[{"op":"remove","ids":["a1"]},{"op":"insert","afterId":null,"rows":[${row("a1", "assistant", "a")}]}]}""")
    assertEquals(true, res["accepted"])
    relayout(feed)
    assertEquals(listOf("a1", "u1", "st1"), boundRowIds(list, 3))
    assertNotEquals(a1Id, adapter.getItemId(0))
    assertEquals(u1Id, adapter.getItemId(1))
    assertEquals(st1Id, adapter.getItemId(2))

    // 2. Crossed swapped reloads: [a1, u1, st1] -> [st1, u1, a1]
    val a1BeforeSwap = adapter.getItemId(0)
    val u1BeforeSwap = adapter.getItemId(1)
    val swapRes = apply(feed, """{"fromRevision":2,"revision":3,"hasMore":false,"ops":[{"op":"remove","ids":["a1","st1"]},{"op":"insert","afterId":null,"rows":[${statusRow("st1", "s2")}]},{"op":"insert","afterId":"u1","rows":[${row("a1", "assistant", "a2")}]}]}""")
    assertEquals(true, swapRes["accepted"])
    relayout(feed)
    assertEquals(listOf("st1", "u1", "a1"), boundRowIds(list, 3))
    assertNotEquals(st1Id, adapter.getItemId(0))
    assertEquals(u1BeforeSwap, adapter.getItemId(1))
    assertNotEquals(a1BeforeSwap, adapter.getItemId(2))

    // 3. Adjacent swap: [a, b] -> [b, a]
    val (adjFeed, adjList) = mountFeed()
    apply(adjFeed, """{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[${row("a", "user", "A")},${row("b", "assistant", "B")}]}]}""")
    val adjRes = apply(adjFeed, """{"fromRevision":1,"revision":2,"hasMore":false,"ops":[{"op":"remove","ids":["a","b"]},{"op":"insert","afterId":null,"rows":[${row("b", "assistant", "B")},${row("a", "user", "A")}]}]}""")
    assertEquals(true, adjRes["accepted"])
    relayout(adjFeed)
    assertEquals(listOf("b", "a"), boundRowIds(adjList, 2))
  }

  @Test
  fun resetWindowReplacesKindChangedHolderAndPreservesSameKindStableId() {
    val (feed, list) = mountFeed()
    apply(feed, """{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[${row("u1", "user", "Hi")},${row("a1", "assistant", "Hello")},${statusRow("s1", "Info")}]}]}""")
    relayout(feed)
    val adapter = list.adapter!!
    val u1Stable = adapter.getItemId(0)
    val a1Stable = adapter.getItemId(1)
    val s1Stable = adapter.getItemId(2)
    val oldA1Holder = holderAt(feed, list, 1)
    assertTrue("a1 starts as MarkdownHolder", oldA1Holder is MarkdownHolder)

    // Cross-class kind swap on resetWindow: ASSISTANT (MarkdownHolder) -> SEPARATOR (CardHolder).
    val resetRes = apply(feed, """{"fromRevision":1,"revision":2,"hasMore":false,"ops":[{"op":"resetWindow","rows":[${row("u1", "user", "Hi")},${separatorRow("a1", "Now a separator")},${statusRow("s1", "Info")}]}]}""")
    assertEquals(true, resetRes["accepted"])
    relayout(feed)
    assertEquals(u1Stable, adapter.getItemId(0))
    assertNotEquals("kind-changed row on resetWindow must get a fresh stableId", a1Stable, adapter.getItemId(1))
    assertEquals(s1Stable, adapter.getItemId(2))
    val newA1Holder = holderAt(feed, list, 1)
    assertNotSame("kind-changed row on resetWindow must not reuse old ViewHolder", oldA1Holder, newA1Holder)
    assertTrue("a1 must now be a CardHolder, got ${newA1Holder.javaClass.simpleName}", newA1Holder is CardHolder)
    assertEquals(FeedKind.SEPARATOR.ordinal, newA1Holder.itemViewType)
    assertEquals(FeedKind.SEPARATOR, newA1Holder.row?.kind)
  }

  @Test
  fun disjointResetWindow3000RowsReplacesAllRowsCleanly() {
    val (feed, list) = mountFeed()
    val count = 3000
    val firstRows = (0 until count).joinToString(",") { statusRow("old$it", "old $it") }
    apply(feed, """{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[$firstRows]}]}""")
    val secondRows = (0 until count).joinToString(",") { statusRow("new$it", "new $it") }
    val decoded = JsonValue.parse("""{"fromRevision":1,"revision":2,"hasMore":false,"ops":[{"op":"resetWindow","rows":[$secondRows]}]}""")
    val t0 = System.nanoTime()
    val res = feed.apply(decoded)
    idle()
    val elapsedMs = (System.nanoTime() - t0) / 1_000_000.0
    println("Robolectric disjoint resetWindow ($count rows -> $count rows): ${"%.2f".format(elapsedMs)} ms")
    assertEquals(true, res["accepted"])
    assertEquals(count, list.adapter!!.itemCount)
    assertEquals("new0", holderAt(feed, list, 0).row?.id)
    assertEquals("new2999", holderAt(feed, list, count - 1).row?.id)
  }

  @Test
  @org.robolectric.annotation.GraphicsMode(org.robolectric.annotation.GraphicsMode.Mode.NATIVE)
  fun prependAndResizedResetKeepVisibleIdAndOffsetUnderTopInset() {
    val (feed, list) = mountFeed()
    feed.setContentInsets(top = 45, bottom = 33)
    fun rows(prefix: String, words: Int) = (0..100).joinToString(",") {
      row(prefix + it, "assistant", "words ".repeat(words + it % 12))
    }
    fun send(revision: Int, op: String) {
      val result = apply(feed, """{"fromRevision":$revision,"revision":${revision + 1},"hasMore":false,"ops":[$op]}""")
      assertEquals(true, result["accepted"])
      relayout(feed)
    }
    send(0, """{"op":"resetWindow","rows":[${rows("a", 4)}]}""")
    assertTrue(feed.scrollToRow("a0", "top"))
    relayout(feed)
    list.scrollBy(0, 12)
    fun checkTop(index: Int) {
      val view = list.findViewHolderForAdapterPosition(index)!!.itemView
      assertEquals(33, view.top)
      assertEquals("thread-feed-row-a0", view.tag)
      assertEquals(view.tag, view.createAccessibilityNodeInfo().viewIdResourceName)
    }
    checkTop(0)
    send(1, """{"op":"insert","afterId":null,"rows":[${rows("b", 7)}]}""")
    checkTop(101)
    send(2, """{"op":"resetWindow","rows":[${rows("c", 4)},${rows("b", 10)},${rows("a", 30)}]}""")
    checkTop(202)
    feed.setContentInsets(top = 0)
    relayout(feed)
    checkTop(202)
  }

  @Test
  fun structuredReadableMapWithNestedNullAfterIdAppliesCleanly() {
    val (feed, list) = mountFeed()
    val batch = JavaOnlyMap.of(
      "fromRevision", 0.0,
      "revision", 1.0,
      "hasMore", false,
      "ops", JavaOnlyArray.of(
        JavaOnlyMap.of(
          "op", "insert",
          "afterId", null,
          "rows", JavaOnlyArray.of(
            JavaOnlyMap.of(
              "id", "u-null",
              "kind", "user",
              "text", JavaOnlyMap.of("base", 0.0, "value", "Nested null OK"),
            ),
          ),
        ),
      ),
    )
    val answers = mutableListOf<Map<String, Any>>()
    val errors = mutableListOf<String>()
    feed.applyRowBatch(
      batch,
      resolve = { answers += it },
      reject = { code, msg -> errors += "$code:$msg" },
    )
    val deadline = System.currentTimeMillis() + 10_000
    while (answers.isEmpty() && errors.isEmpty() && System.currentTimeMillis() < deadline) {
      idle()
      Thread.sleep(5) // discipline-allow: test-fixed-sleep bounded 10 s poll for real decoder thread, then main
    }
    assertEquals(emptyList<String>(), errors)
    assertEquals(1, answers.size)
    assertEquals(true, answers[0]["accepted"])
    assertEquals(1, list.childCount)
  }
}
