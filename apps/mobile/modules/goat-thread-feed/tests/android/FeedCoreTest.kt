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

private fun testCatchUpBatchAndStreamingTiming() {
  val held = 3000
  fun statusRow(id: String, text: String) =
    """{"id":"$id","kind":"status","tone":"info","text":{"base":0,"value":"$text"}}"""
  val initRows = (0 until held).joinToString(",") { statusRow("h$it", "row $it") }
  val initBatch = JsonValue.parse("""{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[$initRows]}]}""")!!

  val ops = ArrayList<String>()
  val expected = ArrayList<String>(held + 1000)
  for (i in 0 until held - 200) {
    expected.add("h$i")
    if (i % 3 == 0) {
      ops.add("""{"op":"insert","afterId":"h$i","rows":[${statusRow("n$i-0", "row $i")}]}""")
      expected.add("n$i-0")
    }
  }
  ops.add("""{"op":"remove","ids":[${(held - 200 until held).joinToString(",") { "\"h$it\"" }}]}""")
  ops.add("""{"op":"remove","ids":[${(1000 until 1050).joinToString(",") { "\"h$it\"" }}]}""")
  ops.add("""{"op":"insert","afterId":"h999","rows":[${(1000 until 1050).joinToString(",") { """{"id":"h$it","kind":"separator","label":"again $it"}""" }}]}""")
  val expectedAfter = ArrayList<String>(expected.size)
  for (id in expected) {
    if (id.startsWith("h") && id.substring(1).toInt() in 1000 until 1050) continue
    expectedAfter.add(id)
    if (id == "h999") {
      for (k in 1000 until 1050) expectedAfter.add("h$k")
    }
  }
  val catchUpBatch = JsonValue.parse("""{"fromRevision":1,"revision":2,"hasMore":false,"ops":[${ops.joinToString(",")}]}""")!!

  val model = FeedModel()
  val initOutcome = model.apply(initBatch)
  check(initOutcome is FeedBatchOutcome.Applied) { "catch-up init failed: $initOutcome" }
  val t0 = System.nanoTime()
  val outcome = model.apply(catchUpBatch)
  val elapsedMs = (System.nanoTime() - t0) / 1_000_000.0
  check(outcome is FeedBatchOutcome.Applied) { "catch-up batch failed: $outcome" }
  val diff = (outcome as FeedBatchOutcome.Applied).diff
  check(model.rows.map { it.id } == expectedAfter) { "catch-up order mismatch" }
  check(model.row("h1000")?.kind == FeedKind.SEPARATOR) { "reloaded row kind mismatch" }
  check(diff.removed.size == 200) { "expected 200 removed, got ${diff.removed.size}" }
  check(diff.reloaded == (1000 until 1050).map { "h$it" }) { "reloaded ids mismatch" }
  check(model.position("h1000") == expectedAfter.indexOf("h1000")) { "position index mismatch" }

  // Replay adapter removals + listInsertions on a plain list to confirm exact ordering parity.
  val shown = (0 until held).map { "h$it" }.toMutableList()
  val oldPos = shown.withIndex().associate { it.value to it.index }
  for (pos in (diff.removed + diff.reloaded).mapNotNull { oldPos[it] }.sortedDescending()) shown.removeAt(pos)
  for ((id, pos) in model.listInsertions(diff)) {
    check(pos <= shown.size) { "insertion $id at $pos out of bounds (${shown.size})" }
    if (pos <= shown.size) shown.add(pos, id)
  }
  check(shown == expectedAfter) { "listInsertions replay diverged on catch-up batch" }
  println("FeedModel catch-up ($held held, ${ops.size} ops): ${"%.2f".format(elapsedMs)} ms")

  // 200 streaming appendText batches on a 3,000-row feed.
  val streamModel = FeedModel()
  streamModel.apply(initBatch)
  val appendBatches = (0 until 200).map { step ->
    val offset = "row 2999".length + step * 5
    JsonValue.parse("""{"fromRevision":${step + 1},"revision":${step + 2},"hasMore":false,"ops":[{"op":"appendText","id":"h2999","lane":"text","offset":$offset,"base":0,"text":"abcd "}]}""")!!
  }
  val streamTimes = appendBatches.map { batch ->
    val s0 = System.nanoTime()
    val res = streamModel.apply(batch)
    val dt = (System.nanoTime() - s0) / 1_000_000.0
    check(res is FeedBatchOutcome.Applied) { "stream append failed: $res" }
    dt
  }.sorted()
  check(streamModel.row("h2999")?.text?.value?.length == "row 2999".length + 200 * 5) { "stream final text length mismatch" }
  println("FeedModel streaming append (3000 rows, 200 ops): p50=${"%.4f".format(streamTimes[100])} ms p95=${"%.4f".format(streamTimes[190])} ms")
}

private fun testNonStructuralDiffOrderingAndColonIds() {
  val model = FeedModel()
  model.apply(JsonValue.parse("""{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[{"id":"turn:1:u","kind":"user","text":{"base":0,"value":"q"}},{"id":"turn:1:a","kind":"assistant","text":{"base":0,"value":"a"}},{"id":"turn:1:t","kind":"tool","title":"bash","status":"running","output":{"base":0,"value":"o"}},{"id":"turn:1:s","kind":"status","tone":"info","text":{"base":0,"value":"s"}}]}]}"""))

  // Out-of-order multi-row appendText + updateItem + colon-containing IDs + combined updateItem/appendText in both orders.
  val outcome = model.apply(JsonValue.parse("""{"fromRevision":1,"revision":2,"hasMore":false,"ops":[
    {"op":"appendText","id":"turn:1:s","lane":"text","offset":1,"base":0,"text":"!"},
    {"op":"appendText","id":"turn:1:t","lane":"output","offset":1,"base":0,"text":"k"},
    {"op":"updateItem","row":{"id":"turn:1:a","kind":"assistant","streaming":true}},
    {"op":"appendText","id":"turn:1:a","lane":"text","offset":1,"base":0,"text":"b"},
    {"op":"appendText","id":"turn:1:u","lane":"text","offset":1,"base":0,"text":"?"},
    {"op":"updateItem","row":{"id":"turn:1:u","kind":"user","pending":true}}
  ]}"""))
  check(outcome is FeedBatchOutcome.Applied) { "non-structural batch rejected: $outcome" }
  val diff = (outcome as FeedBatchOutcome.Applied).diff
  // Both updated and text must be in ascending row-position order; rows in updated must be suppressed from text.
  check(diff.updated == listOf("turn:1:u", "turn:1:a")) { "updated order mismatch: ${diff.updated}" }
  check(diff.text == listOf("turn:1:t:output", "turn:1:s:text")) { "text order/suppression mismatch: ${diff.text}" }
  check(model.row("turn:1:u")?.text?.value == "q?" && model.row("turn:1:u")?.bool("pending") == true) { "u combined mutation lost" }
  check(model.row("turn:1:a")?.text?.value == "ab" && model.row("turn:1:a")?.bool("streaming") == true) { "a combined mutation lost" }
}

private fun testMixedStructuralOpsAndAtomicRollback() {
  // 1. Non-structural ops BEFORE structural ops in the same batch must preserve earlier mutations.
  val model = FeedModel()
  model.apply(JsonValue.parse("""{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[{"id":"u1","kind":"user","text":{"base":0,"value":"hi"}},{"id":"a1","kind":"assistant","text":{"base":0,"value":"yo"}},{"id":"s1","kind":"status","tone":"info","text":{"base":0,"value":"ok"}}]}]}"""))
  val mixed = model.apply(JsonValue.parse("""{"fromRevision":1,"revision":2,"hasMore":false,"ops":[
    {"op":"appendText","id":"u1","lane":"text","offset":2,"base":0,"text":"!"},
    {"op":"updateItem","row":{"id":"a1","kind":"assistant","streaming":true}},
    {"op":"remove","ids":["s1"]},
    {"op":"insert","afterId":"u1","rows":[{"id":"m1","kind":"status","tone":"info","text":{"base":0,"value":"mid"}}]}
  ]}"""))
  check(mixed is FeedBatchOutcome.Applied) { "mixed batch failed: $mixed" }
  check(model.rows.map { it.id } == listOf("u1", "m1", "a1")) { "mixed order mismatch: ${model.rows.map { it.id }}" }
  check(model.row("u1")?.text?.value == "hi!") { "appendText before structural op was lost" }
  check(model.row("a1")?.bool("streaming") == true) { "updateItem before structural op was lost" }
  check(model.position("a1") == 2) { "a1 position mismatch: ${model.position("a1")}" }

  // 2. insert -> resetWindow -> appendText -> insert in one batch.
  val afterReset = model.apply(JsonValue.parse("""{"fromRevision":2,"revision":3,"hasMore":false,"ops":[
    {"op":"insert","afterId":"a1","rows":[{"id":"tmp","kind":"status","tone":"info","text":{"base":0,"value":"x"}}]},
    {"op":"resetWindow","rows":[{"id":"r1","kind":"assistant","text":{"base":0,"value":"A"}}]},
    {"op":"appendText","id":"r1","lane":"text","offset":1,"base":0,"text":"B"},
    {"op":"insert","afterId":"r1","rows":[{"id":"r2","kind":"user","text":{"base":0,"value":"C"}}]}
  ]}"""))
  check(afterReset is FeedBatchOutcome.Applied && afterReset.diff.reset) { "reset+ops batch failed: $afterReset" }
  check(model.rows.map { it.id } == listOf("r1", "r2")) { "post-reset rows mismatch" }
  check(model.row("r1")?.text?.value == "AB") { "post-reset appendText mismatch" }
  check(model.position("r2") == 1 && model.position("u1") == null) { "post-reset positions mismatch" }

  // 3. Atomic rollback after insert -> resetWindow -> failing op.
  val beforeRollback = summarize(model)
  val rejReset = model.apply(JsonValue.parse("""{"fromRevision":3,"revision":4,"hasMore":false,"ops":[
    {"op":"insert","afterId":"r2","rows":[{"id":"r3","kind":"status","tone":"info","text":{"base":0,"value":"z"}}]},
    {"op":"resetWindow","rows":[{"id":"x1","kind":"user","text":{"base":0,"value":"X"}}]},
    {"op":"appendText","id":"missing","lane":"text","offset":0,"base":0,"text":"boom"}
  ]}"""))
  check(rejReset is FeedBatchOutcome.Rejected && rejReset.reason == FeedRejection.UNKNOWN_ID && rejReset.opIndex == 2) { "expected reset rollback: $rejReset" }
  check(summarize(model) == beforeRollback && model.revision == 3 && model.position("r1") == 0 && model.position("x1") == null) { "reset rollback corrupted model" }

  // 4. Atomic rollback after non-structural ops -> failing op.
  val rejStream = model.apply(JsonValue.parse("""{"fromRevision":3,"revision":4,"hasMore":false,"ops":[
    {"op":"appendText","id":"r1","lane":"text","offset":2,"base":0,"text":"Z"},
    {"op":"updateItem","row":{"id":"r1","kind":"assistant","streaming":true}},
    {"op":"remove","ids":["missing"]}
  ]}"""))
  check(rejStream is FeedBatchOutcome.Rejected && rejStream.reason == FeedRejection.UNKNOWN_ID && rejStream.opIndex == 2) { "expected non-structural rollback: $rejStream" }
  check(summarize(model) == beforeRollback && model.revision == 3 && model.row("r1")?.text?.value == "AB") { "non-structural rollback corrupted model" }

  // 5. Empty insert validates afterId; empty insert/remove with valid anchor is a no-op.
  val badEmpty = model.apply(JsonValue.parse("""{"fromRevision":3,"revision":4,"hasMore":false,"ops":[{"op":"insert","afterId":"nope","rows":[]}]}"""))
  check(badEmpty is FeedBatchOutcome.Rejected && badEmpty.reason == FeedRejection.UNKNOWN_ID) { "empty insert must validate afterId: $badEmpty" }
  val okEmpty = model.apply(JsonValue.parse("""{"fromRevision":3,"revision":4,"hasMore":false,"ops":[{"op":"insert","afterId":"r1","rows":[]},{"op":"remove","ids":[]}]}"""))
  check(okEmpty is FeedBatchOutcome.Applied && okEmpty.diff == FeedDiff()) { "empty structural ops should yield empty diff: $okEmpty" }

  // 6. Moved-reload & swapped reloads order and listInsertions parity.
  val moved = FeedModel()
  moved.apply(JsonValue.parse("""{"fromRevision":0,"revision":1,"hasMore":false,"ops":[{"op":"insert","afterId":null,"rows":[{"id":"u1","kind":"user"},{"id":"st1","kind":"status","tone":"info"},{"id":"a1","kind":"assistant"}]}]}"""))
  val movedOut = moved.apply(JsonValue.parse("""{"fromRevision":1,"revision":2,"hasMore":false,"ops":[{"op":"remove","ids":["a1"]},{"op":"insert","afterId":null,"rows":[{"id":"a1","kind":"assistant"}]}]}"""))
  check(movedOut is FeedBatchOutcome.Applied && moved.rows.map { it.id } == listOf("a1", "u1", "st1")) { "moved reload mismatch" }
  val movedDiff = (movedOut as FeedBatchOutcome.Applied).diff
  check(movedDiff.reloaded == listOf("a1") && moved.listInsertions(movedDiff) == listOf("a1" to 0)) { "moved reload diff mismatch" }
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
  testCatchUpBatchAndStreamingTiming()
  testNonStructuralDiffOrderingAndColonIds()
  testMixedStructuralOpsAndAtomicRollback()
  println("goat-thread-feed (Kotlin core): " + (checks - failures) + "/" + checks + " checks passed")
  exitProcess(if (failures == 0) 0 else 1)
}
