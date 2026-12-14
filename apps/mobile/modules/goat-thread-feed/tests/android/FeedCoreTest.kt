package expo.modules.goatthreadfeed

import java.io.File
import kotlin.system.exitProcess

private var checks = 0
private var failures = 0

private fun check(condition: Boolean, message: () -> String) {
  checks++
  if (!condition) { failures++; println("FAIL: " + message()) }
}

private lateinit var fixtures: File

private fun fixture(name: String): JsonValue = JsonValue.parse(File(fixtures, name).readText())!!

private fun summarize(model: FeedModel): JsonValue = JsonValue.Arr(model.rows.map { row ->
  val fields = LinkedHashMap<String, JsonValue>()
  fields["id"] = JsonValue.Str(row.id)
  fields["kind"] = JsonValue.Str(row.kind.wire)
  row.text?.let { fields["text"] = JsonValue.Arr(listOf(JsonValue.Num(it.base.toDouble()), JsonValue.Str(it.value))) }
  row.output?.let { fields["output"] = JsonValue.Arr(listOf(JsonValue.Num(it.base.toDouble()), JsonValue.Str(it.value))) }
  JsonValue.Obj(fields)
})

private fun strings(values: List<String>) = JsonValue.Arr(values.map { JsonValue.Str(it) })

private fun diffJson(diff: FeedDiff) = JsonValue.Obj(mapOf(
  "reset" to JsonValue.Bool(diff.reset), "inserted" to strings(diff.inserted), "removed" to strings(diff.removed),
  "reloaded" to strings(diff.reloaded), "updated" to strings(diff.updated), "text" to strings(diff.text),
))

private fun testRowBatches() {
  // Dumb-view FeedModel commit tests (full row-batches.json conformance runs against Rust in test-kotlin-ffi.sh).
  val model = FeedModel()
  val row1 = FeedRow("u1", FeedKind.USER, TextLane(0L, "Hello"), null, mapOf("id" to JsonValue.Str("u1"), "kind" to JsonValue.Str("user")))
  val row2 = FeedRow("a1", FeedKind.ASSISTANT, TextLane(0L, "Hi"), null, mapOf("id" to JsonValue.Str("a1"), "kind" to JsonValue.Str("assistant")))
  val resetDelta = FeedAppliedDelta(
    fromRevision = 0L,
    revision = 1L,
    diff = FeedDiff(reset = true),
    commands = FeedViewCommands(reset = true, structural = true, changesContentSize = true),
    resetRows = listOf(row1, row2),
  )
  check(model.commit(resetDelta)) { "FeedModel commits reset delta" }
  check(model.revision == 1L && model.rows.size == 2) { "FeedModel rows after reset" }
  val appendDelta = FeedAppliedDelta(
    fromRevision = 1L,
    revision = 2L,
    diff = FeedDiff(text = listOf("a1:text")),
    commands = FeedViewCommands(textUpdates = listOf(FeedTextLaneUpdate("a1", FeedLane.TEXT, 1)), changesContentSize = true),
    textDeltas = listOf(FeedTextLaneDelta.Append("a1", FeedLane.TEXT, 1, " there", 0L)),
  )
  check(model.commit(appendDelta)) { "FeedModel commits streaming append delta" }
  check(model.row("a1")?.text?.value == "Hi there") { "FeedModel appended text" }
  check(!model.commit(appendDelta)) { "FeedModel rejects stale fromRevision" }
  check(!FeedDiff().changesContentSize) { "empty diff changes nothing" }
}

private fun testPolicies() {
  val policies = fixture("policies.json")
  val html = policies["htmlRenderNavigation"]!!
  for (item in html["cases"]!!.array!!) {
    val url = item["url"]!!.string!!
    check(FeedNavigationPolicy.htmlRenderAllows(url, html["uri"]!!.string!!) == item["allow"]!!.bool) { "html nav " + url }
  }
  val mcp = policies["mcpAppNavigation"]!!
  val domains = mcp["frameDomains"]!!.array!!.map { it.string!! }
  for (item in mcp["cases"]!!.array!!) {
    val url = item["url"]!!.string!!
    val platform = item["platform"]!!.string!!
    val got = FeedNavigationPolicy.mcpAppAllows(url, item["isTopFrame"]?.bool, mcp["appUri"]!!.string!!, domains, platform)
    check(got == item["allow"]!!.bool) { "mcp nav " + url + " " + platform }
  }
  for (item in policies["linkTargets"]!!.array!!) {
    val href = item["href"]!!.string!!
    val got = FeedLinkTarget.classify(href, item["image"]!!.bool!!)
    val expected = item["target"]!!
    check(got.kind == expected["kind"]!!.string && got.value == expected["value"]!!.string) { "link " + href + " -> " + got }
  }
  val pool = WebViewLru()
  for (step in policies["webViewLru"]!!["steps"]!!.array!!) {
    val evicted = when (step["op"]!!.string) {
      "touch" -> pool.touch(step["id"]!!.string!!).also { check(it.granted == step["granted"]!!.bool) { "lru granted " + step } }.evicted
      "pressure" -> pool.setPressure(WebViewPressure.of(step["level"]!!.string!!))
      else -> { pool.remove(step["id"]!!.string!!); emptyList() }
    }
    check(pool.live == step["live"]!!.array!!.map { it.string!! }) { "lru live " + pool.live + " " + step }
    check(evicted == step["evicted"]!!.array!!.map { it.string!! }) { "lru evicted " + evicted + " " + step }
  }
  val anchorFixture = policies["pinnedTailAnchor"]!!
  val anchor = PinnedTailAnchor(anchorFixture["threshold"]!!.number!!)
  fun emitJson(event: ScrollPositionEvent?): JsonValue = event?.let {
    JsonValue.Obj(mapOf("pinned" to JsonValue.Bool(it.pinned), "nearBottom" to JsonValue.Bool(it.nearBottom)))
  } ?: JsonValue.Null
  fun target(value: Double?): JsonValue = value?.let { JsonValue.Num(it) } ?: JsonValue.Null
  for (step in anchorFixture["steps"]!!.array!!) {
    val label = "anchor " + step
    val height = step["contentHeight"]?.number
    val viewport = step["viewport"]?.number
    when (step["op"]!!.string) {
      "content" -> check(target(anchor.contentChanged(height!!, viewport!!)) == step["target"]) { label }
      "scroll" -> check(emitJson(anchor.scrolled(step["offset"]!!.number!!, height!!, viewport!!, step["user"]!!.bool!!)) == step["emit"]) { label }
      "inset" -> {
        val result = anchor.insetChanged(height!!, viewport!!)
        check(target(result.target) == step["target"] && emitJson(result.emit) == step["emit"]) { label }
      }
      "repin" -> {
        val result = anchor.repin(height!!, viewport!!)
        check(target(result.target) == step["target"] && emitJson(result.emit) == step["emit"]) { label }
      }
      "unpin" -> check(emitJson(anchor.unpin()) == step["emit"]) { label }
      else -> anchor.liftMode = KeyboardLiftMode.of(step["mode"]!!.string)
    }
    check(anchor.pinned == step["pinned"]!!.bool && anchor.nearBottom == step["nearBottom"]!!.bool) { label + " state" }
  }
}

private fun runsJson(runs: List<MarkdownRun>) = JsonValue.Arr(runs.map { run ->
  val fields = linkedMapOf<String, JsonValue>("t" to JsonValue.Str(run.kind.wire), "s" to JsonValue.Str(run.text))
  if (run.bold) fields["bold"] = JsonValue.Bool(true)
  if (run.italic) fields["italic"] = JsonValue.Bool(true)
  if (run.strike) fields["strike"] = JsonValue.Bool(true)
  run.url?.let { fields["url"] = JsonValue.Str(it) }
  JsonValue.Obj(fields)
})

private fun blockJson(block: MarkdownBlock): JsonValue = when (block) {
  is MarkdownBlock.Paragraph -> JsonValue.Obj(mapOf("t" to JsonValue.Str("p"), "runs" to runsJson(block.runs)))
  is MarkdownBlock.Heading -> JsonValue.Obj(mapOf("t" to JsonValue.Str("h"), "level" to JsonValue.Num(block.level.toDouble()), "runs" to runsJson(block.runs)))
  is MarkdownBlock.Code -> JsonValue.Obj(mapOf("t" to JsonValue.Str("code"), "lang" to JsonValue.Str(block.lang), "code" to JsonValue.Str(block.code), "open" to JsonValue.Bool(block.open)))
  is MarkdownBlock.Quote -> JsonValue.Obj(mapOf("t" to JsonValue.Str("quote"), "runs" to runsJson(block.runs)))
  is MarkdownBlock.ListBlock -> JsonValue.Obj(mapOf("t" to JsonValue.Str("list"), "ordered" to JsonValue.Bool(block.ordered), "start" to JsonValue.Num(block.start.toDouble()), "items" to JsonValue.Arr(block.items.map(::runsJson))))
  MarkdownBlock.Rule -> JsonValue.Obj(mapOf("t" to JsonValue.Str("hr")))
}

private fun testMarkdown() {
  val corpus = StringBuilder()
  for (item in fixture("markdown.json")["cases"]!!.array!!) {
    val input = item["input"]!!.string!!
    val got = JsonValue.Arr(FeedMarkdown.parse(input).map(::blockJson))
    check(got == item["blocks"]) { "markdown " + item["name"]!!.string + ": " + got }
    corpus.append(input).append("\n\n")
  }
  val cache = MarkdownCache()
  for (end in 1..corpus.length) {
    val prefix = corpus.substring(0, end)
    if (cache.update(prefix) != FeedMarkdown.parse(prefix)) { check(false) { "markdown cache diverged at " + end }; return }
  }
  check(true) { "markdown cache" }
  val unmatched = "[ **가 ".repeat(10_000)
  check(FeedMarkdown.inline(unmatched) == listOf(MarkdownRun(MarkdownRun.Kind.TEXT, unmatched))) { "many unmatched openers" }
}

private fun testWebViewIsolation() {
  // Html renders never share the app's cookie jar or storage: their own profile, or no WebView at all.
  val isolated = FeedWebViewIsolation.plan(FeedKind.HTML_RENDER, multiProfileSupported = true)
  check(isolated == WebViewIsolation.Profile(FeedWebViewIsolation.RENDER_PROFILE)) { "html render profile: " + isolated }
  val unsupported = FeedWebViewIsolation.plan(FeedKind.HTML_RENDER, multiProfileSupported = false)
  check(unsupported == WebViewIsolation.Unavailable) { "html render without profiles: " + unsupported }
  check(FeedWebViewIsolation.RENDER_PROFILE != "Default") { "render profile is not the default profile" }
  // MCP apps keep the existing RN WebView behavior (default profile).
  for (supported in listOf(true, false)) {
    val mcp = FeedWebViewIsolation.plan(FeedKind.MCP_APP, supported)
    check(mcp == WebViewIsolation.Shared) { "mcp app isolation: " + mcp }
  }
}

private fun testTrimMemoryPressure() {
  // ComponentCallbacks2 levels: RUNNING_MODERATE 5, RUNNING_LOW 10, RUNNING_CRITICAL 15, UI_HIDDEN 20,
  // BACKGROUND 40, MODERATE 60, COMPLETE 80. Hidden or worse releases every WebView.
  val expected = mapOf(
    5 to null, 10 to WebViewPressure.MEMORY_WARNING, 15 to WebViewPressure.MEMORY_WARNING,
    20 to WebViewPressure.BACKGROUND, 40 to WebViewPressure.BACKGROUND, 60 to WebViewPressure.BACKGROUND,
    80 to WebViewPressure.BACKGROUND,
  )
  for ((level, pressure) in expected) {
    check(webViewPressureForTrimLevel(level) == pressure) { "trim level " + level + " -> " + webViewPressureForTrimLevel(level) }
  }
}

fun main(args: Array<String>) {
  fixtures = File(args[0])
  testRowBatches()
  testPolicies()
  testMarkdown()
  testWebViewIsolation()
  testTrimMemoryPressure()
  println("goat-thread-feed (Kotlin core): " + (checks - failures) + "/" + checks + " checks passed")
  exitProcess(if (failures == 0) 0 else 1)
}
