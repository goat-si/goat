package expo.modules.goatthreadfeed

import android.app.Activity
import android.content.Context
import android.os.Looper
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.recyclerview.widget.RecyclerView
import com.facebook.react.bridge.BridgeReactContext
import com.facebook.react.bridge.NativeModule
import com.facebook.react.uimanager.ThemedReactContext
import expo.modules.kotlin.AppContext
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import java.util.Arrays

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], manifest = Config.NONE)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class FeedPerformanceAndSemanticsTest {
  @Before
  fun registerTestBackend() {
    FeedReducerRegistry.register { TestFeedReducerBackend() }
  }

  @After
  fun clearTestBackend() {
    FeedReducerRegistry.clearForTesting()
  }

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
    relayout(feed)
    return feed to (feed.getChildAt(0) as RecyclerView)
  }

  private fun idle() = shadowOf(Looper.getMainLooper()).idle()

  private fun relayout(feed: GoatThreadFeedView) {
    feed.measure(
      View.MeasureSpec.makeMeasureSpec(1080, View.MeasureSpec.EXACTLY),
      View.MeasureSpec.makeMeasureSpec(2000, View.MeasureSpec.EXACTLY),
    )
    feed.layout(0, 0, 1080, 2000)
    idle()
  }

  private fun apply(feed: GoatThreadFeedView, json: String): Map<String, Any> {
    val result = feed.apply(JsonValue.parse(json))
    idle()
    return result
  }

  private fun holderAt(feed: GoatThreadFeedView, list: RecyclerView, position: Int): FeedHolder {
    list.scrollToPosition(position)
    relayout(feed)
    val holder = list.findViewHolderForAdapterPosition(position) as? FeedHolder
    assertNotNull("expected attached FeedHolder at position $position", holder)
    return holder!!
  }

  private fun firstTextView(view: View): TextView? {
    if (view is TextView) return view
    if (view is ViewGroup) {
      for (i in 0 until view.childCount) {
        val found = firstTextView(view.getChildAt(i))
        if (found != null) return found
      }
    }
    return null
  }

  private fun visibleTextViews(view: View, out: MutableList<TextView> = mutableListOf()): List<TextView> {
    if (view.visibility != View.VISIBLE) return out
    if (view is TextView) out.add(view)
    else if (view is ViewGroup) {
      for (i in 0 until view.childCount) visibleTextViews(view.getChildAt(i), out)
    }
    return out
  }

  private fun parseRow(json: String): FeedRow {
    val obj = JsonValue.parse(json)!!.obj!!
    val id = obj["id"]!!.string!!
    val kind = FeedKind.of(obj["kind"]!!.string)!!
    val text = obj["text"]?.let { TextLane(it["base"]!!.count!!, it["value"]!!.string!!) }
    val output = obj["output"]?.let { TextLane(it["base"]!!.count!!, it["value"]!!.string!!) }
    return FeedRow(id, kind, text, output, obj)
  }

  private class RecordingHost(context: Context) : View(context), FeedHolderHost {
    override var theme: FeedTheme = FeedTheme.FALLBACK
    override val webViews = FeedWebViewPool(context)
    val events = mutableListOf<Pair<String, Map<String, Any?>>>()
    val caches = HashMap<String, MarkdownCache>()
    val collapsed = HashMap<String, Boolean>()

    override fun emit(event: String, payload: Map<String, Any?>) {
      events.add(event to payload)
    }

    override fun isCollapsed(row: FeedRow): Boolean =
      collapsed[row.id] ?: (row.fields["collapsed"]?.bool ?: (row.kind == FeedKind.TOOL || row.kind == FeedKind.REASONING))

    override fun toggle(row: FeedRow, collapsed: Boolean) {
      this.collapsed[row.id] = collapsed
    }

    override fun markdown(rowId: String, text: String): Pair<List<MarkdownBlock>, Int> {
      val cache = caches.getOrPut(rowId) { MarkdownCache() }
      val blocks = cache.update(text)
      return blocks to cache.unchangedPrefix
    }
  }

  @Test
  fun cardHolderReusesChildViewsAndPreservesSemanticsAcrossAllNineKinds() {
    val host = RecordingHost(RuntimeEnvironment.getApplication())

    // 1. STATUS: rebind + streaming updateText reuses same TextView and updates text/tone
    run {
      val holder = CardHolder(host, FeedKind.STATUS)
      val card = holder.root.getChildAt(0) as ViewGroup
      holder.bind(parseRow("""{"id":"s1","kind":"status","tone":"info","text":{"base":0,"value":"Step 1"}}"""))
      val tv1 = firstTextView(card)!!
      assertTrue(tv1.text.toString().contains("Step 1"))
      holder.updateText(parseRow("""{"id":"s1","kind":"status","tone":"info","text":{"base":0,"value":"Step 1..2"}}"""), FeedLane.TEXT)
      assertSame("STATUS streaming updateText must reuse TextView", tv1, firstTextView(card))
      assertTrue(tv1.text.toString().contains("Step 1..2"))
      holder.bind(parseRow("""{"id":"s2","kind":"status","tone":"danger","text":{"base":0,"value":"Failed"}}"""))
      assertSame("STATUS rebind must reuse TextView", tv1, firstTextView(card))
      assertTrue(tv1.text.toString().contains("Failed"))
      assertEquals(host.theme.color("danger"), tv1.currentTextColor)
    }

    // 2. SEPARATOR: rebind reuses line and label
    run {
      val holder = CardHolder(host, FeedKind.SEPARATOR)
      val card = holder.root.getChildAt(0) as ViewGroup
      holder.bind(parseRow("""{"id":"sep1","kind":"separator","label":"Today"}"""))
      val line1 = card.getChildAt(0)
      val tv1 = firstTextView(card)!!
      assertEquals("Today", tv1.text.toString())
      holder.bind(parseRow("""{"id":"sep2","kind":"separator","label":"Yesterday"}"""))
      assertSame("SEPARATOR rebind must reuse row container", line1, card.getChildAt(0))
      assertSame("SEPARATOR rebind must reuse label TextView", tv1, firstTextView(card))
      assertEquals("Yesterday", tv1.text.toString())
    }

    // 3. DIFF: rebind reuses views & resets isClickable when turnId absent
    run {
      val holder = CardHolder(host, FeedKind.DIFF)
      val card = holder.root.getChildAt(0) as ViewGroup
      holder.bind(parseRow("""{"id":"d1","kind":"diff","path":"a/b.kt","additions":12,"deletions":3,"turnId":"t1"}"""))
      val bg1 = card.background
      val tv1 = firstTextView(card)!!
      assertTrue(card.isClickable)
      card.performClick()
      assertEquals("onOpenTurnDiff", host.events.last().first)
      assertEquals("t1", host.events.last().second["turnId"])

      holder.bind(parseRow("""{"id":"d2","kind":"diff","path":"c/d.kt","additions":0,"deletions":5}"""))
      assertSame("DIFF rebind must reuse path TextView", tv1, firstTextView(card))
      assertSame("DIFF rebind with same theme must reuse card background", bg1, card.background)
      assertFalse("DIFF without turnId must clear isClickable", card.isClickable)
      assertEquals("c/d.kt", tv1.text.toString())
    }

    // 4. SUBAGENT: rebind reuses views, toggles steer & detail, clears isClickable when threadId absent
    run {
      val holder = CardHolder(host, FeedKind.SUBAGENT)
      val card = holder.root.getChildAt(0) as ViewGroup
      holder.bind(parseRow("""{"id":"sub1","kind":"subagent","title":"Worker 1","status":"running","canSteer":true,"steerLabel":"Steer","threadId":"thr1","detail":"Working"}"""))
      val tv1 = firstTextView(card)!!
      assertTrue(card.isClickable)
      assertEquals(3, visibleTextViews(card).size) // title, steer, detail

      holder.bind(parseRow("""{"id":"sub2","kind":"subagent","title":"Worker 2","status":"done","canSteer":false}"""))
      assertSame("SUBAGENT rebind must reuse title TextView", tv1, firstTextView(card))
      assertFalse("SUBAGENT without threadId must clear isClickable", card.isClickable)
      val visible = visibleTextViews(card)
      assertEquals(1, visible.size)
      assertEquals("Worker 2", visible[0].text.toString())
    }

    // 5. BOT_ACTIVITY: rebind reuses views & toggles machine/detail
    run {
      val holder = CardHolder(host, FeedKind.BOT_ACTIVITY)
      val card = holder.root.getChildAt(0) as ViewGroup
      holder.bind(parseRow("""{"id":"ba1","kind":"botActivity","title":"Build","status":"running","machine":"lidge","detail":"Compiling","threadId":"thrB"}"""))
      val tv1 = firstTextView(card)!!
      assertEquals(3, visibleTextViews(card).size)
      holder.bind(parseRow("""{"id":"ba2","kind":"botActivity","title":"Done","status":"done"}"""))
      assertSame("BOT_ACTIVITY rebind must reuse title TextView", tv1, firstTextView(card))
      assertFalse(card.isClickable)
      assertEquals(1, visibleTextViews(card).size)
    }

    // 6. ARTIFACT: rebind reuses views, toggles subtitle & template button, updates click payload
    run {
      val holder = CardHolder(host, FeedKind.ARTIFACT)
      val card = holder.root.getChildAt(0) as ViewGroup
      holder.bind(parseRow("""{"id":"art1","kind":"artifact","title":"Spec","subtitle":"v1","artifactId":"a1","templateId":"tpl1","templateLabel":"Use"}"""))
      val tv1 = firstTextView(card)!!
      assertEquals(3, visibleTextViews(card).size)
      holder.bind(parseRow("""{"id":"art2","kind":"artifact","title":"Report","artifactId":"a2"}"""))
      assertSame("ARTIFACT rebind must reuse title TextView", tv1, firstTextView(card))
      assertEquals(1, visibleTextViews(card).size)
      card.performClick()
      assertEquals("onOpenArtifact", host.events.last().first)
      assertEquals("a2", host.events.last().second["artifactId"])
    }

    // 7. APPROVAL: rebind reuses views, handles resolved -> unresolved + button count & primary toggle
    run {
      val holder = CardHolder(host, FeedKind.APPROVAL)
      val card = holder.root.getChildAt(0) as ViewGroup
      holder.bind(parseRow("""{"id":"ap1","kind":"approval","title":"Run cmd","detail":"desc","command":"ls","resolved":false,"requestId":"req1","decisions":["accept","decline"],"labels":["Allow","Deny"]}"""))
      val tv1 = firstTextView(card)!!
      assertEquals(1f, card.alpha, 0.001f)
      val btns1 = visibleTextViews(card)
      assertEquals(5, btns1.size) // title, detail, command, Allow, Deny
      btns1[3].performClick()
      assertEquals("onApprovalDecision", host.events.last().first)
      assertEquals("accept", host.events.last().second["decision"])
      assertEquals("req1", host.events.last().second["requestId"])

      holder.bind(parseRow("""{"id":"ap2","kind":"approval","title":"Resolved","resolved":true,"requestId":"req2","decisions":["accept"],"labels":["Allow"]}"""))
      assertSame("APPROVAL rebind must reuse title TextView", tv1, firstTextView(card))
      assertEquals(0.6f, card.alpha, 0.001f)
      assertEquals(1, visibleTextViews(card).size)

      holder.bind(parseRow("""{"id":"ap3","kind":"approval","title":"Reversed","resolved":false,"requestId":"req3","decisions":["decline","accept"],"labels":["No","Yes"]}"""))
      assertSame("APPROVAL rebind 3 must reuse title TextView", tv1, firstTextView(card))
      assertEquals(1f, card.alpha, 0.001f)
      val btns3 = visibleTextViews(card)
      assertEquals(3, btns3.size) // title, No, Yes
      btns3[2].performClick()
      assertEquals("req3", host.events.last().second["requestId"])
      assertEquals("accept", host.events.last().second["decision"])
    }

    // 8. PLAN: rebind pools step rows across 4 -> 2 -> 3 items
    run {
      val holder = CardHolder(host, FeedKind.PLAN)
      val card = holder.root.getChildAt(0) as ViewGroup
      holder.bind(parseRow("""{"id":"p1","kind":"plan","title":"Plan 1","items":[{"state":"done","text":"A"},{"state":"active","text":"B"},{"state":"pending","text":"C"},{"state":"pending","text":"D"}]}"""))
      val title1 = firstTextView(card)!!
      assertEquals(9, visibleTextViews(card).size) // title + 4*(mark+text)
      holder.bind(parseRow("""{"id":"p2","kind":"plan","title":"Plan 2","items":[{"state":"active","text":"X"},{"state":"done","text":"Y"}]}"""))
      assertSame("PLAN rebind must reuse title TextView", title1, firstTextView(card))
      val vis2 = visibleTextViews(card)
      assertEquals(5, vis2.size) // title + 2*(mark+text)
      assertEquals("●", vis2[1].text.toString())
      assertEquals("X", vis2[2].text.toString())
      assertEquals("✓", vis2[3].text.toString())
      assertEquals("Y", vis2[4].text.toString())
    }

    // 9. MEDIA: rebind reuses HorizontalScrollView + chip views and resets scrollX on row change
    run {
      val holder = CardHolder(host, FeedKind.MEDIA)
      val card = holder.root.getChildAt(0) as ViewGroup
      holder.bind(parseRow("""{"id":"m1","kind":"media","items":[{"id":"i1","kind":"image","label":"Img"},{"id":"i2","kind":"video","label":"Vid"},{"id":"i3","kind":"file","label":"Doc"}]}"""))
      val scroll1 = card.getChildAt(0) as HorizontalScrollView
      val chip1 = firstTextView(scroll1)!!
      scroll1.scrollTo(120, 0)
      holder.bind(parseRow("""{"id":"m2","kind":"media","items":[{"id":"i9","kind":"video","label":"Clip"}]}"""))
      assertSame("MEDIA rebind must reuse HorizontalScrollView", scroll1, card.getChildAt(0))
      assertSame("MEDIA rebind must reuse first chip TextView", chip1, firstTextView(scroll1))
      assertEquals("MEDIA row change must reset horizontal scroll", 0, scroll1.scrollX)
      val vis = visibleTextViews(scroll1)
      assertEquals(1, vis.size)
      vis[0].performClick()
      assertEquals("onOpenMedia", host.events.last().first)
      assertEquals("i9", host.events.last().second["itemId"])
    }
  }

  @Test
  fun markdownStreamingReusesDrawablesFooterViewsAndPreservesCopyLinksAndSelection() {
    val host = RecordingHost(RuntimeEnvironment.getApplication())
    val holder = MarkdownHolder(host, FeedKind.ASSISTANT)
    val row1 = parseRow(
      """{"id":"a1","kind":"assistant","text":{"base":0,"value":"Intro paragraph.\n\n```kotlin\nval x = 1"},"meta":"12:00","actions":[{"id":"copy","label":"Copy"},{"id":"retry","label":"Retry"}]}""",
    )
    holder.bind(row1)
    assertEquals(2, holder.body.childCount)
    val codeScroll = holder.body.getChildAt(1) as HorizontalScrollView
    val codeBgBefore = codeScroll.background
    val footer = (holder.root as LinearLayout).getChildAt(1) as LinearLayout
    val actionView1 = footer.getChildAt(0) as TextView
    val actionView2 = footer.getChildAt(1) as TextView
    val metaView1 = footer.getChildAt(2) as TextView
    assertEquals("Copy", actionView1.contentDescription)
    assertNull("meta TextView must not have contentDescription", metaView1.contentDescription)
    assertFalse("meta TextView must not be clickable", metaView1.isClickable)

    // Stream 10 deltas into the open code block
    var text = row1.text!!.value
    for (i in 0 until 10) {
      text += "\nval v$i = $i"
      holder.updateText(row1.copy(text = TextLane(0L, text)), FeedLane.TEXT)
    }
    assertSame("Code block background Drawable must be reused across streaming tokens", codeBgBefore, codeScroll.background)
    codeScroll.performLongClick()
    assertEquals("onCopyCode", host.events.last().first)
    assertTrue((host.events.last().second["code"] as String).endsWith("val v9 = 9"))

    // Rebind same MarkdownHolder to another row with actions + meta: footer TextViews must be reused
    val row2 = parseRow(
      """{"id":"a2","kind":"assistant","text":{"base":0,"value":"> quoted line\n\n```\n```"},"meta":"12:01","actions":[{"id":"share","label":"Share"}]}""",
    )
    holder.bind(row2)
    assertSame("Footer action TextView must be reused across rebinds", actionView1, footer.getChildAt(0))
    assertEquals(View.VISIBLE, actionView1.visibility)
    assertEquals("Share", actionView1.text.toString())
    assertEquals("Share", actionView1.contentDescription)
    assertEquals(View.GONE, actionView2.visibility)
    assertSame("Footer meta TextView must be reused across rebinds", metaView1, footer.getChildAt(footer.childCount - 1))
    assertEquals("12:01", metaView1.text.toString())
    assertNull(metaView1.contentDescription)
    actionView1.performClick()
    assertEquals("onRowAction", host.events.last().first)
    assertEquals("share", host.events.last().second["actionId"])
    assertEquals("a2", host.events.last().second["rowId"])

    // Empty code block must emit "" on long-click (not " ")
    val emptyCodeScroll = holder.body.getChildAt(1) as HorizontalScrollView
    emptyCodeScroll.performLongClick()
    assertEquals("onCopyCode", host.events.last().first)
    assertEquals("", host.events.last().second["code"])

    // Recycling Quote block -> plain Paragraph must clear background and padding
    val quoteView = holder.body.getChildAt(0) as TextView
    assertNotNull(quoteView.background)
    val row3 = parseRow("""{"id":"a3","kind":"assistant","text":{"base":0,"value":"Plain prose with [link](https://example.org)"}}""")
    holder.bind(row3)
    assertNull("Recycling Quote -> Paragraph must clear background", quoteView.background)
    assertEquals("Recycling Quote -> Paragraph must clear paddingLeft", 0, quoteView.paddingLeft)
    assertTrue("Prose TextView must remain selectable", quoteView.isTextSelectable)

    // Stateless FeedLinkSpan must still fire onLink even when set after render()
    val blocksView = FeedMarkdownBlocks(RuntimeEnvironment.getApplication())
    blocksView.render(
      listOf(MarkdownBlock.Paragraph(listOf(MarkdownRun(MarkdownRun.Kind.LINK, "go", "https://goat.si")))),
      FeedTheme.FALLBACK,
      MarkdownPalette.assistant(FeedTheme.FALLBACK),
      0,
      true,
    )
    val clicked = mutableListOf<String>()
    blocksView.onLink = { url, _ -> clicked.add(url) }
    val linkTv = blocksView.getChildAt(0) as TextView
    linkTv.measure(View.MeasureSpec.makeMeasureSpec(400, View.MeasureSpec.EXACTLY), 0)
    linkTv.layout(0, 0, 400, linkTv.measuredHeight)
    val down = MotionEvent.obtain(0, 10, MotionEvent.ACTION_DOWN, 5f, linkTv.height / 2f, 0)
    val up = MotionEvent.obtain(0, 20, MotionEvent.ACTION_UP, 5f, linkTv.height / 2f, 0)
    try {
      linkTv.dispatchTouchEvent(down)
      linkTv.dispatchTouchEvent(up)
    } finally {
      down.recycle()
      up.recycle()
    }
    assertEquals(listOf("https://goat.si"), clicked)
  }

  @Test
  fun mathJobsFollowVisibleBlockBindingsAndKeepMetricsAcrossReuse() {
    val activity = Robolectric.buildActivity(Activity::class.java).setup().get()
    val body = FeedMarkdownBlocks(activity)
    val theme = FeedTheme.FALLBACK
    val source = "One \$1/B\$"
    fun bind(id: String, text: String) {
      body.boundRow = id
      body.render(FeedMarkdown.parse(text), theme, theme.assistantPalette, 0, true)
      body.measure(View.MeasureSpec.makeMeasureSpec(400, View.MeasureSpec.EXACTLY), 0)
      body.layout(0, 0, 400, body.measuredHeight)
    }
    fun span(label: TextView) = (label.text as android.text.Spanned)
      .getSpans(0, label.text.length, FeedMathSpan::class.java).single()
    bind("a", source)
    val label = body.getChildAt(0) as TextView
    assertTrue(label.isTextSelectable)
    assertEquals(source, label.text.toString())
    val first = span(label)
    val jobs = ArrayList<Runnable>()
    val result = FormulaImage(null, 0f, 0f, 0f)
    val renderer = FeedMath({ jobs.add(it) }) { _, _ -> result }
    val key = FormulaKey("1/B", false, 40, label.textSize, label.currentTextColor)
    renderer.image(key, first)
    assertTrue("offscreen", jobs.isEmpty())
    activity.setContentView(FrameLayout(activity).apply {
      addView(body, FrameLayout.LayoutParams(400, ViewGroup.LayoutParams.WRAP_CONTENT))
    })
    idle()
    bind("a", source)
    val live = span(label)
    val height = body.measuredHeight
    assertSame(label, live.current())
    repeat(10) { renderer.image(key, live) }
    assertEquals("one worker for duplicate requests", 1, jobs.size)
    renderer.image(key.copy(width = 50), live)
    bind("a", "changed")
    assertNull("old content", live.current())
    bind("b", source)
    val next = span(label)
    assertNull("recycled row", live.current())
    jobs.removeAt(0).run()
    idle()
    assertTrue("discarded stale queued work", jobs.isEmpty())
    assertSame("reuse cached failure", result, renderer.image(key, next))
    assertEquals(height, body.measuredHeight)
    assertTrue(jobs.isEmpty())
    bind("b", "\$\$x^2\$\$")
    val display = body.getChildAt(0) as HorizontalScrollView
    bind("b", "\\[y\\]")
    assertSame(display, body.getChildAt(0))
    assertEquals("\\[y\\]", (display.getChildAt(0) as TextView).text.toString())
  }

  @Test
  fun markdownCacheExactRehitConcatImmutabilityOpenFenceAndCrlf() {
    // 1. Exact re-hit on unchanged 1-paragraph message must return same List and full unchangedPrefix
    val singleCache = MarkdownCache()
    val msg = "Single paragraph with **bold** and `code` and [link](https://goat.si)."
    val first = singleCache.update(msg)
    val second = singleCache.update(msg)
    assertSame("Unchanged MarkdownCache.update must return cached block list", first, second)
    assertEquals("Unchanged MarkdownCache.update must report full unchangedPrefix", first.size, singleCache.unchangedPrefix)

    // 2. ConcatList immutability across prefix invalidation / reset
    val resetCache = MarkdownCache()
    val originalText = "Para one.\n\nPara two.\n\nPara three."
    val snapshotBeforeReset = resetCache.update(originalText)
    val expectedBeforeReset = FeedMarkdown.parse(originalText)
    assertEquals(expectedBeforeReset, snapshotBeforeReset)
    val afterReset = resetCache.update("Completely replaced text with **bold**.")
    assertEquals(FeedMarkdown.parse("Completely replaced text with **bold**."), afterReset)
    assertEquals("Previous snapshot must remain immutable after prefix reset", expectedBeforeReset, snapshotBeforeReset)

    // 3. Replace in middle with longer string must never use stale cached prefix
    val midCache = MarkdownCache()
    midCache.update("aaa\n\nbbb")
    val midChanged = midCache.update("XXXaaa\n\nbbb")
    assertEquals(FeedMarkdown.parse("XXXaaa\n\nbbb"), midChanged)

    // 4. Open-fence closing, re-opening, and tailPrefix 1-char-at-a-time oracle
    val fenceScript = "Before\n```rust\nfn main() {\n  println!(\"hi\");\n}\n```a\nstill code\n```\n\nAfter **done**"
    val fenceCache = MarkdownCache()
    for (end in 1..fenceScript.length) {
      val prefix = fenceScript.substring(0, end)
      assertEquals("open-fence diverged at $end", FeedMarkdown.parse(prefix), fenceCache.update(prefix))
    }

    // 5. CRLF split across deltas (\r then \n)
    val crlfSteps = listOf(
      "line1\n\r",
      "line1\n\r\nline2",
      "line1\n\r\nline2\r",
      "line1\n\r\nline2\r\n\r",
      "line1\n\r\nline2\r\n\r\n```kt\r",
      "line1\n\r\nline2\r\n\r\n```kt\r\nval x = 1\r",
      "line1\n\r\nline2\r\n\r\n```kt\r\nval x = 1\r\n```\r",
      "line1\n\r\nline2\r\n\r\n```kt\r\nval x = 1\r\n```\r\nafter",
    )
    val crlfCache = MarkdownCache()
    for ((idx, step) in crlfSteps.withIndex()) {
      assertEquals("CRLF step $idx diverged", FeedMarkdown.parse(step), crlfCache.update(step))
    }

    // 6. Verified exact-append fast path matches full parse across open-fence + multi-block streaming
    val exactCache = MarkdownCache()
    var prevStr = ""
    for (end in 1..fenceScript.length) {
      val nextStr = fenceScript.substring(0, end)
      if (prevStr.isNotEmpty()) exactCache.markExactAppend(prevStr, nextStr)
      assertEquals("exact-append diverged at $end", FeedMarkdown.parse(nextStr), exactCache.update(nextStr))
      prevStr = nextStr
    }
  }

  @Test
  fun feedModelTailAppendAtomicAndWebViewHeightResize() {
    // 1. FeedModel tail append + atomic rejection on corrupt textDelta
    val model = FeedModel()
    val initRows = (0 until 50).map { i ->
      FeedRow("r$i", FeedKind.ASSISTANT, TextLane(0L, "Row $i"), null, emptyMap())
    }
    assertTrue(
      model.commit(
        FeedAppliedDelta(
          fromRevision = 0L,
          revision = 1L,
          diff = FeedDiff(reset = true),
          commands = FeedViewCommands(reset = true, structural = true, changesContentSize = true),
          resetRows = initRows,
        ),
      ),
    )
    // Valid tail append of 2 rows
    val added1 = FeedRow("r50", FeedKind.ASSISTANT, TextLane(0L, "Row 50"), null, emptyMap())
    val added2 = FeedRow("r51", FeedKind.USER, TextLane(0L, "Row 51"), null, emptyMap())
    val ids52 = (0..51).map { "r$it" }
    assertTrue(
      model.commit(
        FeedAppliedDelta(
          fromRevision = 1L,
          revision = 2L,
          diff = FeedDiff(inserted = listOf("r50", "r51")),
          commands = FeedViewCommands(
            structural = true,
            insertedPositionsAsc = listOf(FeedRowPosition("r50", 50), FeedRowPosition("r51", 51)),
            changesContentSize = true,
          ),
          orderedIds = ids52,
          changedRows = listOf(added1, added2),
        ),
      ),
    )
    assertEquals(52, model.rows.size)
    assertEquals(50, model.position("r50"))
    assertEquals(51, model.position("r51"))

    // Corrupt tail append (bad textDelta position) must fail atomically leaving size == 52, revision == 2
    val added3 = FeedRow("r52", FeedKind.ASSISTANT, TextLane(0L, "Row 52"), null, emptyMap())
    assertFalse(
      model.commit(
        FeedAppliedDelta(
          fromRevision = 2L,
          revision = 3L,
          diff = FeedDiff(inserted = listOf("r52")),
          commands = FeedViewCommands(
            structural = true,
            insertedPositionsAsc = listOf(FeedRowPosition("r52", 52)),
            changesContentSize = true,
          ),
          orderedIds = ids52 + "r52",
          changedRows = listOf(added3),
          textDeltas = listOf(FeedTextLaneDelta.Append("wrong-id", FeedLane.TEXT, 52, "x", 0L)),
        ),
      ),
    )
    assertEquals(2L, model.revision)
    assertEquals(52, model.rows.size)
    assertNull(model.position("r52"))

    // 2. WebViewHolder height-only update triggers layout with updated height
    val host = RecordingHost(RuntimeEnvironment.getApplication())
    val webHolder = WebViewHolder(host)
    webHolder.bind(parseRow("""{"id":"w1","kind":"mcpApp","height":120,"restoreLabel":"Restore"}"""))
    val frame = (webHolder.root as ViewGroup).getChildAt(0)
    webHolder.root.measure(View.MeasureSpec.makeMeasureSpec(800, View.MeasureSpec.EXACTLY), 0)
    webHolder.root.layout(0, 0, 800, webHolder.root.measuredHeight)
    val h1 = frame.measuredHeight
    webHolder.bind(parseRow("""{"id":"w1","kind":"mcpApp","height":240,"restoreLabel":"Restore"}"""))
    assertTrue("WebViewHolder height-only update must requestLayout", frame.isLayoutRequested)
    webHolder.root.measure(View.MeasureSpec.makeMeasureSpec(800, View.MeasureSpec.EXACTLY), 0)
    webHolder.root.layout(0, 0, 800, webHolder.root.measuredHeight)
    assertTrue("WebViewHolder height must grow after relayout ($h1 -> ${frame.measuredHeight})", frame.measuredHeight > h1)
  }

  @Test
  fun overlappingResetPreservesSurvivingMarkdownCache() {
    val (feed, list) = mountFeed()
    val msg = "Surviving message with **bold** and `code`."
    apply(
      feed,
      """{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"resetWindow","rows":[{"id":"a1","kind":"assistant","text":{"base":0,"value":"$msg"}},{"id":"a2","kind":"assistant","text":{"base":0,"value":"Will change"}}]}]}""",
    )
    relayout(feed)
    val cachedBefore = feed.markdown("a1", msg).first
    // Overlapping resetWindow: a1 survives unchanged, a2 changes text, a0 prepended
    apply(
      feed,
      """{"fromRevision":1,"revision":2,"hasMore":false,"ops":[{"op":"resetWindow","rows":[{"id":"a0","kind":"user","text":{"base":0,"value":"Prepended"}},{"id":"a1","kind":"assistant","text":{"base":0,"value":"$msg"}},{"id":"a2","kind":"assistant","text":{"base":0,"value":"Changed text"}}]}]}""",
    )
    relayout(feed)
    val cachedAfter = feed.markdown("a1", msg).first
    assertSame("Overlapping resetWindow must preserve MarkdownCache for unchanged surviving rows", cachedBefore, cachedAfter)
    assertEquals(3, list.adapter!!.itemCount)
  }

  private fun percentiles(samplesNs: LongArray): Triple<Double, Double, Double> {
    val sorted = samplesNs.copyOf()
    Arrays.sort(sorted)
    val p50 = sorted[sorted.size / 2] / 1_000_000.0
    val p95 = sorted[((sorted.size - 1) * 95) / 100] / 1_000_000.0
    val p99 = sorted[((sorted.size - 1) * 99) / 100] / 1_000_000.0
    return Triple(p50, p95, p99)
  }

  @Test
  fun footerMetaLazyArrivalAndThemeSwitchRestyleHiddenPooledViews() {
    val host = RecordingHost(RuntimeEnvironment.getApplication())
    val lightColors = FeedTheme.REQUIRED_ROLES.associateWith { 0xFF112233.toInt() }.toMutableMap().apply {
      this["foreground"] = 0xFF17191E.toInt()
      this["foregroundSecondary"] = 0xFF4B5563.toInt()
      this["iconSubtle"] = 0xFF6B7280.toInt()
      this["card"] = 0xFFFFFFFF.toInt()
      this["borderSubtle"] = 0xFFE5E7EB.toInt()
    }
    val lightTheme = FeedTheme(false, lightColors, 16f to 23f, 14f to 19f, listOf(21f, 19f, 17f, 15f, 15f, 15f), 13f to 19f)

    // 1. MarkdownHolder: first bind has NO meta -> later bind adds meta under SAME theme; must be styled
    val mdHolder = MarkdownHolder(host, FeedKind.ASSISTANT)
    val footer = (mdHolder.root as LinearLayout).getChildAt(1) as LinearLayout
    mdHolder.bind(
      parseRow("""{"id":"m1","kind":"assistant","text":{"base":0,"value":"Streaming..."},"actions":[{"id":"copy","label":"Copy"},{"id":"retry","label":"Retry"}]}"""),
    )
    mdHolder.bind(
      parseRow("""{"id":"m1","kind":"assistant","text":{"base":0,"value":"Done"},"meta":"12:05","actions":[{"id":"copy","label":"Copy"},{"id":"retry","label":"Retry"}]}"""),
    )
    val metaView = footer.getChildAt(footer.childCount - 1) as TextView
    assertEquals(View.VISIBLE, metaView.visibility)
    assertEquals(host.theme.foregroundSecondaryColor, metaView.currentTextColor)

    // 2. MarkdownHolder: theme switch while 2 -> 1 actions (second action hidden), then back to 2 actions
    host.theme = lightTheme
    mdHolder.bind(
      parseRow("""{"id":"m2","kind":"assistant","text":{"base":0,"value":"One action"},"meta":"12:06","actions":[{"id":"copy","label":"Copy"}]}"""),
    )
    mdHolder.bind(
      parseRow("""{"id":"m3","kind":"assistant","text":{"base":0,"value":"Two actions"},"meta":"12:07","actions":[{"id":"copy","label":"Copy"},{"id":"retry","label":"Retry"}]}"""),
    )
    val action2 = footer.getChildAt(1) as TextView
    assertEquals(View.VISIBLE, action2.visibility)
    assertEquals("Hidden pooled action view must pick up new theme color", lightTheme.iconSubtleColor, action2.currentTextColor)
    assertEquals(lightTheme.foregroundSecondaryColor, metaView.currentTextColor)

    // 3. CardHolder MEDIA: theme switch across 3 -> 1 -> 3 chips must restyle previously hidden slots
    host.theme = FeedTheme.FALLBACK
    val mediaHolder = CardHolder(host, FeedKind.MEDIA)
    val mediaCard = mediaHolder.root.getChildAt(0) as ViewGroup
    mediaHolder.bind(
      parseRow("""{"id":"mc1","kind":"media","items":[{"id":"i1","kind":"image","label":"A"},{"id":"i2","kind":"video","label":"B"},{"id":"i3","kind":"file","label":"C"}]}"""),
    )
    host.theme = lightTheme
    mediaHolder.bind(
      parseRow("""{"id":"mc2","kind":"media","items":[{"id":"i1","kind":"image","label":"Only"}]}"""),
    )
    mediaHolder.bind(
      parseRow("""{"id":"mc3","kind":"media","items":[{"id":"i1","kind":"image","label":"A"},{"id":"i2","kind":"video","label":"B"},{"id":"i3","kind":"file","label":"C"}]}"""),
    )
    val visibleChips = visibleTextViews(mediaCard)
    assertEquals(3, visibleChips.size)
    assertEquals("Hidden pooled media chip #2 must pick up new theme color", lightTheme.foregroundColor, visibleChips[1].currentTextColor)
    assertEquals("Hidden pooled media chip #3 must pick up new theme color", lightTheme.foregroundColor, visibleChips[2].currentTextColor)
  }

  @Test
  fun deterministicWorkCountsStayZero() {
    val wcHost = RecordingHost(RuntimeEnvironment.getApplication())
    val statusHolder = CardHolder(wcHost, FeedKind.STATUS)
    val statusCard = statusHolder.root.getChildAt(0) as ViewGroup
    var statusChildRecreations = 0
    var prevStatusView: View? = null
    for (k in 0 until 100) {
      statusHolder.bind(parseRow("""{"id":"ws$k","kind":"status","tone":"info","text":{"base":0,"value":"s$k"}}"""))
      val cur = firstTextView(statusCard)
      if (prevStatusView != null && cur !== prevStatusView) statusChildRecreations++
      prevStatusView = cur
    }

    val diffHolder = CardHolder(wcHost, FeedKind.DIFF)
    val diffCard = diffHolder.root.getChildAt(0) as ViewGroup
    var diffChildRecreations = 0
    var prevDiffView: View? = null
    for (k in 0 until 100) {
      diffHolder.bind(parseRow("""{"id":"wd$k","kind":"diff","path":"File$k.kt","additions":$k,"deletions":1,"turnId":"t$k"}"""))
      val cur = firstTextView(diffCard)
      if (prevDiffView != null && cur !== prevDiffView) diffChildRecreations++
      prevDiffView = cur
    }

    val mdHolder = MarkdownHolder(wcHost, FeedKind.ASSISTANT)
    val baseMdRow = parseRow("""{"id":"wmd","kind":"assistant","text":{"base":0,"value":"Intro.\n\n```kotlin\nval x = 0"},"meta":"12:00","actions":[{"id":"copy","label":"Copy"}]}""")
    mdHolder.bind(baseMdRow)
    val codeView = mdHolder.body.getChildAt(1) as HorizontalScrollView
    var codeBgAllocations = 0
    var prevBg = codeView.background
    var streamText = baseMdRow.text!!.value
    for (k in 0 until 100) {
      streamText += "\nval y$k = $k"
      mdHolder.updateText(baseMdRow.copy(text = TextLane(0L, streamText)), FeedLane.TEXT)
      val curBg = codeView.background
      if (curBg !== prevBg) codeBgAllocations++
      prevBg = curBg
    }

    val mdFooter = (mdHolder.root as LinearLayout).getChildAt(1) as LinearLayout
    var footerViewRecreations = 0
    var prevActionView: View? = null
    for (k in 0 until 100) {
      mdHolder.bind(parseRow("""{"id":"wmf$k","kind":"assistant","text":{"base":0,"value":"Row $k"},"meta":"12:$k","actions":[{"id":"copy","label":"Copy"}]}"""))
      val curAction = mdFooter.getChildAt(0)
      if (prevActionView != null && curAction !== prevActionView) footerViewRecreations++
      prevActionView = curAction
    }

    val rehitCache = MarkdownCache()
    val rehitText = "Cached scroll paragraph with **bold** and `code`."
    var prevBlocks = rehitCache.update(rehitText)
    var cacheRehitAllocations = 0
    for (k in 0 until 200) {
      val nextBlocks = rehitCache.update(rehitText)
      if (nextBlocks !== prevBlocks) cacheRehitAllocations++
      prevBlocks = nextBlocks
    }

    println("WORK_COUNT_STATUS_VIEW_RECREATIONS_100  = $statusChildRecreations")
    println("WORK_COUNT_DIFF_VIEW_RECREATIONS_100    = $diffChildRecreations")
    println("WORK_COUNT_CODE_BG_ALLOCS_100_STREAM    = $codeBgAllocations")
    println("WORK_COUNT_FOOTER_VIEW_RECREATIONS_100  = $footerViewRecreations")
    println("WORK_COUNT_MD_CACHE_REHIT_ALLOCS_200    = $cacheRehitAllocations")

    assertEquals(0, statusChildRecreations)
    assertEquals(0, diffChildRecreations)
    assertEquals(0, codeBgAllocations)
    assertEquals(0, footerViewRecreations)
    assertEquals(0, cacheRehitAllocations)
  }

  @Test
  fun benchmarkAndroidFeedWorkloads() {
    if (System.getProperty("goat.bench") != "1" && System.getenv("GOAT_BENCH") != "1") return
    // Build a deterministic 200-row mixed thread fixture
    fun mixedRowJson(i: Int): String = when (i % 7) {
      0 -> """{"id":"r$i","kind":"user","text":{"base":0,"value":"User message #$i with `code_$i` and **emphasis**."}}"""
      1 -> """{"id":"r$i","kind":"assistant","text":{"base":0,"value":"## Heading $i\n\nKorean **강조($i)** and `inline_$i` with [docs](https://goat.si/$i).\n\n- bullet one\n- bullet two\n\n> quoted summary $i"},"meta":"12:00","actions":[{"id":"copy","label":"Copy"}]}"""
      2 -> """{"id":"r$i","kind":"tool","title":"bash","summary":"git status #$i","status":"done","collapsed":true,"output":{"base":0,"value":"clean"}}"""
      3 -> """{"id":"r$i","kind":"diff","path":"apps/mobile/File$i.kt","additions":${i + 1},"deletions":2,"turnId":"t$i"}"""
      4 -> """{"id":"r$i","kind":"subagent","title":"Agent $i","status":"done","detail":"Completed step $i","threadId":"thr$i"}"""
      5 -> """{"id":"r$i","kind":"status","tone":"info","text":{"base":0,"value":"Status update #$i"}}"""
      else -> """{"id":"r$i","kind":"separator","label":"Turn $i"}"""
    }
    val rows200 = (0 until 200).joinToString(",") { mixedRowJson(it) }
    val reset200Decoded = JsonValue.parse("""{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"resetWindow","rows":[$rows200]}]}""")

    // Workload A: Thread open (resetWindow 200 mixed rows + layout)
    val openSamples = LongArray(9)
    for (run in 0 until 11) {
      val (feed, _) = mountFeed()
      val t0 = System.nanoTime()
      val res = feed.apply(reset200Decoded)
      relayout(feed)
      val dt = System.nanoTime() - t0
      assertEquals(true, res["accepted"])
      if (run >= 2) openSamples[run - 2] = dt
      feed.cleanup()
    }
    val (openP50, openP95, openP99) = percentiles(openSamples)

    // Workload B: Scroll & recycle across 200 mixed rows (top -> bottom -> top)
    val (scrollFeed, scrollList) = mountFeed()
    assertEquals(true, scrollFeed.apply(reset200Decoded)["accepted"])
    relayout(scrollFeed)
    val scrollSamples = LongArray(9)
    for (run in 0 until 11) {
      val t0 = System.nanoTime()
      var pos = 0
      while (pos < 200) {
        scrollList.scrollToPosition(pos)
        relayout(scrollFeed)
        pos += 8
      }
      pos = 199
      while (pos >= 0) {
        scrollList.scrollToPosition(pos)
        relayout(scrollFeed)
        pos -= 8
      }
      val dt = System.nanoTime() - t0
      if (run >= 2) scrollSamples[run - 2] = dt
    }
    val (scrollP50, scrollP95, scrollP99) = percentiles(scrollSamples)
    scrollFeed.cleanup()

    // Workload C: Live streaming (150 deltas into multi-block assistant + open code block, 60 STATUS deltas, 40 TOOL deltas)
    val streamSamples = LongArray(7)
    for (run in 0 until 9) {
      val (feed, _) = mountFeed()
      assertEquals(
        true,
        apply(
          feed,
          """{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[
            {"id":"u1","kind":"user","text":{"base":0,"value":"Explain and write code"}},
            {"id":"t1","kind":"tool","title":"build","summary":"running","status":"running","collapsed":false,"output":{"base":0,"value":"start\n"}},
            {"id":"s1","kind":"status","tone":"info","text":{"base":0,"value":"streaming"}},
            {"id":"a1","kind":"assistant","text":{"base":0,"value":"## Plan\n\nHere is **step 1** with `code`.\n\n```kotlin\n"},"meta":"now","actions":[{"id":"copy","label":"Copy"}]}
          ]}]}""",
        )["accepted"],
      )
      relayout(feed)
      var rev = 1
      var aOff = "## Plan\n\nHere is **step 1** with `code`.\n\n```kotlin\n".length
      var sOff = "streaming".length
      var tOff = "start\n".length
      val t0 = System.nanoTime()
      for (k in 0 until 150) {
        val chunkRaw = "val line_$k = compute($k)\n"
        val chunkJson = "val line_$k = compute($k)\\n"
        val res = feed.apply(
          JsonValue.parse("""{"fromRevision":$rev,"revision":${rev + 1},"hasMore":false,"ops":[{"op":"appendText","id":"a1","lane":"text","offset":$aOff,"base":0,"text":"$chunkJson"}]}"""),
        )
        assertEquals(true, res["accepted"])
        rev++
        aOff += chunkRaw.length
        if (k % 5 == 0) relayout(feed) else idle()
      }
      for (k in 0 until 60) {
        val chunk = "."
        val res = feed.apply(
          JsonValue.parse("""{"fromRevision":$rev,"revision":${rev + 1},"hasMore":false,"ops":[{"op":"appendText","id":"s1","lane":"text","offset":$sOff,"base":0,"text":"$chunk"}]}"""),
        )
        assertEquals(true, res["accepted"])
        rev++
        sOff += chunk.length
        if (k % 5 == 0) relayout(feed) else idle()
      }
      for (k in 0 until 40) {
        val chunk = "ok $k\\n"
        val res = feed.apply(
          JsonValue.parse("""{"fromRevision":$rev,"revision":${rev + 1},"hasMore":false,"ops":[{"op":"appendText","id":"t1","lane":"output","offset":$tOff,"base":0,"text":"$chunk"}]}"""),
        )
        assertEquals(true, res["accepted"])
        rev++
        tOff += "ok $k\n".length
        if (k % 5 == 0) relayout(feed) else idle()
      }
      val dt = System.nanoTime() - t0
      if (run >= 2) streamSamples[run - 2] = dt
      feed.cleanup()
    }
    val (streamP50, streamP95, streamP99) = percentiles(streamSamples)

    // Workload D: Tail appends (100 inserts on 2000-row thread) + keyboard inset / scrollToBottom
    val tailSamples = LongArray(7)
    val base2000Rows = (0 until 2000).joinToString(",") { i ->
      """{"id":"b$i","kind":"status","tone":"info","text":{"base":0,"value":"row $i"}}"""
    }
    val reset2000 = JsonValue.parse("""{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"resetWindow","rows":[$base2000Rows]}]}""")
    val appendBatches = Array(100) { k ->
      val after = if (k == 0) "b1999" else "n${k - 1}"
      JsonValue.parse("""{"fromRevision":${k + 1},"revision":${k + 2},"hasMore":false,"ops":[{"op":"insert","afterId":"$after","rows":[{"id":"n$k","kind":"user","text":{"base":0,"value":"Sent message $k"}}]}]}""")
    }
    for (run in 0 until 9) {
      val (feed, _) = mountFeed()
      assertEquals(true, feed.apply(reset2000)["accepted"])
      relayout(feed)
      val t0 = System.nanoTime()
      for (k in 0 until 100) {
        assertEquals(true, feed.apply(appendBatches[k])["accepted"])
        feed.setContentInsets(top = 0, bottom = 300) // repeated identical inset (typing/keyboard steady)
        feed.scrollToBottom()
        if (k % 10 == 0) relayout(feed) else idle()
      }
      val dt = System.nanoTime() - t0
      if (run >= 2) tailSamples[run - 2] = dt
      feed.cleanup()
    }
    val (tailP50, tailP95, tailP99) = percentiles(tailSamples)

    println("BENCH_ROBO_OPEN_200     p50=${"%.3f".format(openP50)} ms  p95=${"%.3f".format(openP95)} ms  p99=${"%.3f".format(openP99)} ms")
    println("BENCH_ROBO_SCROLL_200   p50=${"%.3f".format(scrollP50)} ms  p95=${"%.3f".format(scrollP95)} ms  p99=${"%.3f".format(scrollP99)} ms")
    println("BENCH_ROBO_STREAM_250   p50=${"%.3f".format(streamP50)} ms  p95=${"%.3f".format(streamP95)} ms  p99=${"%.3f".format(streamP99)} ms")
    println("BENCH_ROBO_TAIL_100     p50=${"%.3f".format(tailP50)} ms  p95=${"%.3f".format(tailP95)} ms  p99=${"%.3f".format(tailP99)} ms")
  }
}
