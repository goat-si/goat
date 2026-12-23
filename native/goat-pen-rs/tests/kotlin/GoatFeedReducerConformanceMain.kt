package expo.modules.goatpenrs

import expo.modules.goatthreadfeed.FeedBackendOutcome
import expo.modules.goatthreadfeed.FeedDiff
import expo.modules.goatthreadfeed.FeedModel
import expo.modules.goatthreadfeed.FeedReducerRegistry
import expo.modules.goatthreadfeed.JsonValue
import java.io.File
import kotlin.system.exitProcess

private var checks = 0
private var failures = 0

private fun check(condition: Boolean, message: () -> String) {
  checks++
  if (!condition) {
    failures++
    System.err.println("FAIL: ${message()}")
  }
}

private fun escapeJson(s: String): String {
  val sb = StringBuilder(s.length + 2)
  sb.append('"')
  for (ch in s) {
    when (ch) {
      '"' -> sb.append("\\\"")
      '\\' -> sb.append("\\\\")
      '\b' -> sb.append("\\b")
      '\u000C' -> sb.append("\\f")
      '\n' -> sb.append("\\n")
      '\r' -> sb.append("\\r")
      '\t' -> sb.append("\\t")
      else -> if (ch.code < 0x20) sb.append(String.format("\\u%04x", ch.code)) else sb.append(ch)
    }
  }
  sb.append('"')
  return sb.toString()
}

private fun toJson(value: JsonValue): String = when (value) {
  is JsonValue.Null -> "null"
  is JsonValue.Bool -> if (value.value) "true" else "false"
  is JsonValue.Num -> {
    val d = value.value
    if (d.isFinite() && d == Math.floor(d) && d >= -9_007_199_254_740_991.0 && d <= 9_007_199_254_740_991.0) {
      d.toLong().toString()
    } else {
      d.toString()
    }
  }
  is JsonValue.Str -> escapeJson(value.value)
  is JsonValue.Arr -> value.items.joinToString(prefix = "[", postfix = "]", separator = ",") { toJson(it) }
  is JsonValue.Obj -> value.fields.entries.joinToString(prefix = "{", postfix = "}", separator = ",") { (k, v) ->
    "${escapeJson(k)}:${toJson(v)}"
  }
}

private fun summarize(model: FeedModel): JsonValue = JsonValue.Arr(
  model.rows.map { row ->
    val fields = LinkedHashMap<String, JsonValue>()
    fields["id"] = JsonValue.Str(row.id)
    fields["kind"] = JsonValue.Str(row.kind.wire)
    row.text?.let { fields["text"] = JsonValue.Arr(listOf(JsonValue.Num(it.base.toDouble()), JsonValue.Str(it.value))) }
    row.output?.let { fields["output"] = JsonValue.Arr(listOf(JsonValue.Num(it.base.toDouble()), JsonValue.Str(it.value))) }
    JsonValue.Obj(fields)
  },
)

private fun diffJson(diff: FeedDiff): JsonValue {
  fun strings(values: List<String>) = JsonValue.Arr(values.map { JsonValue.Str(it) })
  return JsonValue.Obj(
    mapOf(
      "reset" to JsonValue.Bool(diff.reset),
      "inserted" to strings(diff.inserted),
      "removed" to strings(diff.removed),
      "reloaded" to strings(diff.reloaded),
      "updated" to strings(diff.updated),
      "text" to strings(diff.text),
    ),
  )
}

fun main(args: Array<String>) {
  val fixtureFile = File(args[0])
  val doc = JsonValue.parse(fixtureFile.readText()) ?: error("invalid fixture JSON")
  FeedReducerRegistry.register(GoatFeedReducerBridge::create)
  check(FeedReducerRegistry.isAvailable) { "FeedReducerRegistry should report available" }

  for (case in doc["cases"]!!.array!!) {
    val name = case["name"]!!.string!!
    val structuredBackend = FeedReducerRegistry.makeBackend()!!
    val jsonBackend = FeedReducerRegistry.makeBackend()!!
    val structuredModel = FeedModel()
    val jsonModel = FeedModel()
    for ((idx, step) in case["steps"]!!.array!!.withIndex()) {
      val label = "$name step $idx"
      val batchVal = step["batch"]!!
      val expected = step["expect"]!!
      @Suppress("UNCHECKED_CAST")
      val structuredMap = batchVal.toBridgeValue() as? Map<String, Any?> ?: emptyMap()
      val rawJson = toJson(batchVal)
      val beforeStructured = summarize(structuredModel)
      val beforeJson = summarize(jsonModel)
      val outStructured = structuredBackend.applyBatchStructured(structuredMap)
      val outJson = jsonBackend.applyBatchJson(rawJson)
      check(outStructured == outJson) { "$label: structured and JSON outcomes diverged" }

      if (expected["accepted"]!!.bool == true) {
        val applied = outStructured as? FeedBackendOutcome.Applied
        val appliedJson = outJson as? FeedBackendOutcome.Applied
        check(applied != null && appliedJson != null) { "$label: expected applied, got $outStructured" }
        if (applied != null && appliedJson != null) {
          check(structuredModel.commit(applied.delta)) { "$label: structured commit failed" }
          check(jsonModel.commit(appliedJson.delta)) { "$label: json commit failed" }
          check(applied.delta.revision == expected["revision"]!!.count) { "$label: revision mismatch" }
          check(diffJson(applied.delta.diff) == expected["diff"]) { "$label: diff mismatch" }
          check(summarize(structuredModel) == expected["rows"]) { "$label: structured rows mismatch" }
          check(summarize(jsonModel) == expected["rows"]) { "$label: json rows mismatch" }
        }
      } else {
        val rejected = outStructured as? FeedBackendOutcome.Rejected
        check(rejected != null) { "$label: expected rejected, got applied" }
        if (rejected != null) {
          check(rejected.revision == expected["revision"]!!.count) { "$label: rejection revision" }
          check(rejected.reason.wire == expected["reason"]!!.string) { "$label: reason ${rejected.reason.wire}" }
          check(rejected.opIndex == expected["opIndex"]!!.number!!.toInt()) { "$label: opIndex ${rejected.opIndex}" }
          check(summarize(structuredModel) == beforeStructured) { "$label: structured state mutated on rejection" }
          check(summarize(jsonModel) == beforeJson) { "$label: json state mutated on rejection" }
        }
      }
    }
  }

  // 3,000-row catch-up + 200 streaming appends across Kotlin <-> Rust UniFFI.
  val perfBackend = FeedReducerRegistry.makeBackend()!!
  val perfModel = FeedModel()
  val rows3k = (0 until 3_000).map { i ->
    mapOf<String, Any?>(
      "id" to "r-$i",
      "kind" to if (i % 2 == 0) "user" else "assistant",
      "text" to mapOf("base" to 0.0, "value" to "row $i"),
    )
  }
  val catchup = perfBackend.applyBatchStructured(
    mapOf(
      "fromRevision" to 0.0,
      "revision" to 1.0,
      "hasMore" to false,
      "ops" to listOf(mapOf("op" to "resetWindow", "rows" to rows3k)),
    ),
  ) as? FeedBackendOutcome.Applied
  check(catchup != null && perfModel.commit(catchup.delta) && perfModel.rows.size == 3_000) { "3,000-row catch-up failed" }
  var offset = "row 2999".length
  for (step in 0 until 200) {
    val piece = if (step % 5 == 0) " 🚀" else " tok"
    val out = perfBackend.applyBatchStructured(
      mapOf(
        "fromRevision" to (1 + step).toDouble(),
        "revision" to (2 + step).toDouble(),
        "hasMore" to false,
        "ops" to listOf(
          mapOf(
            "op" to "appendText",
            "id" to "r-2999",
            "lane" to "text",
            "offset" to offset.toDouble(),
            "text" to piece,
            "base" to 0.0,
          ),
        ),
      ),
    ) as? FeedBackendOutcome.Applied
    check(out != null && !out.delta.commands.structural && out.delta.changedRows.isEmpty() && perfModel.commit(out.delta)) {
      "stream step $step failed"
    }
    offset += piece.length
  }
  check(perfModel.revision == 201L) { "expected revision 201, got ${perfModel.revision}" }

  println("kotlin-ffi conformance: $checks checks, $failures failures")
  if (failures > 0) exitProcess(1)
}
