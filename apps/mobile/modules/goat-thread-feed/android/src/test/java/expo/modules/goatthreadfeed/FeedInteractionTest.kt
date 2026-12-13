package expo.modules.goatthreadfeed

import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], manifest = Config.NONE)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class FeedInteractionTest {
  private fun pool() = FeedWebViewPool(RuntimeEnvironment.getApplication())
  private fun widget(id: String) = FeedRow(id, FeedKind.MCP_APP, null, null, emptyMap())

  @Test fun retainedRoutesShareSlotsEvenWhenRowIdsMatch() {
    val feeds = List(3) { pool() }
    val evictions = mutableListOf<Int>()
    try {
      feeds.forEachIndexed { index, feed ->
        feed.onEvicted = { evictions.add(index) }
        assertNotNull(feed.acquire(widget("same")))
      }
      assertEquals(2, feeds.sumOf { it.liveRowIds.size })
      assertEquals(listOf(0), evictions)
      feeds[0].setPressure(WebViewPressure.MEMORY_WARNING)
      assertEquals(1, feeds.sumOf { it.liveRowIds.size })
      feeds[1].setPressure(WebViewPressure.BACKGROUND)
      assertTrue(feeds.all { it.liveRowIds.isEmpty() })
      assertNull(feeds[2].acquire(widget("blocked")))
      feeds[1].setPressure(WebViewPressure.NORMAL)
      assertNotNull(feeds[0].acquire(widget("restored")))
    } finally {
      feeds.forEach { feed -> feed.liveRowIds.forEach(feed::remove) }
      feeds.first().setPressure(WebViewPressure.NORMAL)
    }
  }

  @Test fun hiddenOwnerLosesItsSlotBeforeAnOlderVisibleOwner() {
    val first = pool()
    val hidden = pool()
    try {
      first.acquire(widget("one"))
      hidden.acquire(widget("two"))
      hidden.visible = { false }
      assertNotNull(first.acquire(widget("three")))
      assertTrue(hidden.liveRowIds.isEmpty())
      assertNull(hidden.acquire(widget("four")))
      assertEquals(setOf("one", "three"), first.liveRowIds.toSet())
      first.suspendViews()
      assertTrue(first.liveRowIds.isEmpty())
      assertNull(first.acquire(widget("suspended")))
    } finally {
      first.suspendViews()
      hidden.suspendViews()
    }
  }

  private fun blocks(): FeedMarkdownBlocks {
    val view = FeedMarkdownBlocks(RuntimeEnvironment.getApplication())
    val theme = FeedTheme.FALLBACK
    view.render(listOf(
      MarkdownBlock.Paragraph(listOf(MarkdownRun(MarkdownRun.Kind.LINK, "tap", "https://example.org"))),
      MarkdownBlock.Code("", "copy me", false),
    ), theme, MarkdownPalette.assistant(theme), 0, true)
    return view
  }

  @Test fun codeAndProseAreSelectable() {
    val view = blocks()
    assertTrue(((view.getChildAt(1) as ViewGroup).getChildAt(0) as TextView).isTextSelectable)
    assertTrue((view.getChildAt(0) as TextView).isTextSelectable)
  }

  @Test fun onlyAnUncancelledTapInsideTheSameSpanOpensIt() {
    val view = blocks()
    val taps = mutableListOf<String>()
    view.onLink = { href, _ -> taps.add(href) }
    val label = view.getChildAt(0) as TextView
    label.measure(View.MeasureSpec.makeMeasureSpec(600, View.MeasureSpec.EXACTLY), 0)
    label.layout(0, 0, 600, label.measuredHeight)
    fun touch(action: Int, x: Float, time: Long = 10) {
      val event = MotionEvent.obtain(0, time, action, x, label.height / 2f, 0)
      try { label.dispatchTouchEvent(event) } finally { event.recycle() }
    }
    touch(MotionEvent.ACTION_DOWN, 5f)
    touch(MotionEvent.ACTION_UP, 5f)
    assertEquals(listOf("https://example.org"), taps)
    touch(MotionEvent.ACTION_DOWN, 500f)
    touch(MotionEvent.ACTION_UP, 5f)
    touch(MotionEvent.ACTION_DOWN, 5f)
    touch(MotionEvent.ACTION_MOVE, 500f)
    touch(MotionEvent.ACTION_UP, 5f)
    touch(MotionEvent.ACTION_DOWN, 5f)
    touch(MotionEvent.ACTION_CANCEL, 5f)
    touch(MotionEvent.ACTION_DOWN, 5f)
    touch(MotionEvent.ACTION_UP, 5f, 2000)
    assertEquals(1, taps.size)
  }
}
