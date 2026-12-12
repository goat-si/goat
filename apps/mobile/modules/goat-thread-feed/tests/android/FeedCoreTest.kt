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
  for (case in fixture("row-batches.json")["cases"]!!.array!!) {
    val model = FeedModel()
    val name = case["name"]!!.string!!
    for ((index, step) in case["steps"]!!.array!!.withIndex()) {
      val label = name + " step " + index
      val before = summarize(model)
      val expect = step["expect"]!!
      val revision = expect["revision"]!!.count
      when (val outcome = model.apply(step["batch"])) {
        is FeedBatchOutcome.Applied -> {
          check(expect["accepted"]!!.bool == true) { label + ": accepted unexpectedly" }
          check(outcome.revision == revision) { label + ": revision" }
          check(diffJson(outcome.diff) == expect["diff"]) { label + ": diff " + outcome.diff }
          check(summarize(model) == expect["rows"]) { label + ": rows " + summarize(model) }
        }
        is FeedBatchOutcome.Rejected -> {
          check(expect["accepted"]!!.bool == false) { label + ": rejected " + outcome.reason }
          check(outcome.revision == revision && outcome.reason.wire == expect["reason"]!!.string &&
            outcome.opIndex == expect["opIndex"]!!.number!!.toInt()) { label + ": " + outcome.reason + " at " + outcome.opIndex }
          check(summarize(model) == before) { label + ": state changed on rejection" }
        }
      }
    }
  }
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
}

private fun testInsertionOrder() {
  val model = FeedModel()
  model.apply(JsonValue.parse("""{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[{"id":"A","kind":"user"},{"id":"B","kind":"assistant"}]}]}"""))
  val outcome = model.apply(JsonValue.parse("""{"fromRevision":1,"revision":2,"hasMore":false,"ops":[{"op":"remove","ids":["A","B"]},{"op":"insert","afterId":null,"rows":[{"id":"A","kind":"user"},{"id":"B","kind":"assistant"},{"id":"I","kind":"separator","label":"New"}]}]}"""))
  val diff = (outcome as FeedBatchOutcome.Applied).diff
  // Replays the list notifications against a plain list, the way RecyclerView's adapter helper does.
  val shown = mutableListOf("A", "B")
  for (id in diff.removed + diff.reloaded) shown.remove(id)
  for ((id, position) in model.listInsertions(diff)) {
    check(position <= shown.size) { "insert " + id + " at " + position + " beyond " + shown.size }
    if (position <= shown.size) shown.add(position, id)
  }
  check(shown == model.rows.map { it.id }) { "list order after reload batch: " + shown }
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

private fun testStreamingFollowsTail() {
  // A streamed append grows the tail row: the pinned feed must follow it, like an insert.
  val model = FeedModel()
  model.apply(JsonValue.parse("""{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[{"id":"a","kind":"assistant","text":{"base":0,"value":"Hel"}}]}]}"""))
  val outcome = model.apply(JsonValue.parse("""{"fromRevision":1,"revision":2,"hasMore":false,"ops":[{"op":"appendText","id":"a","lane":"text","offset":3,"text":"lo","base":0}]}"""))
  val diff = (outcome as FeedBatchOutcome.Applied).diff
  check(diff.changesContentSize) { "text-only diff changes content size: " + diff }
  check(!FeedDiff().changesContentSize) { "empty diff changes nothing" }
}

fun main(args: Array<String>) {
  fixtures = File(args[0])
  testRowBatches()
  testPolicies()
  testMarkdown()
  testInsertionOrder()
  testWebViewIsolation()
  testTrimMemoryPressure()
  testStreamingFollowsTail()
  println("goat-thread-feed (Kotlin core): " + (checks - failures) + "/" + checks + " checks passed")
  exitProcess(if (failures == 0) 0 else 1)
}
