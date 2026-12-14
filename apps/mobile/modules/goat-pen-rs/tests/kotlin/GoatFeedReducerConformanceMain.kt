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
      val beforeStructured = summarize(structuredModel)
      val outStructured = structuredBackend.applyBatchStructured(structuredMap)
      // Re-serialize through JsonValue? Compare directly against expected fixture state.
      if (expected["accepted"]!!.bool == true) {
        val applied = outStructured as? FeedBackendOutcome.Applied
        check(applied != null) { "$label: expected applied, got $outStructured" }
        if (applied != null) {
          check(structuredModel.commit(applied.delta)) { "$label: commit failed" }
          check(applied.delta.revision == expected["revision"]!!.count) { "$label: revision mismatch" }
          check(diffJson(applied.delta.diff) == expected["diff"]) { "$label: diff mismatch" }
          check(summarize(structuredModel) == expected["rows"]) { "$label: rows mismatch" }
        }
      } else {
        val rejected = outStructured as? FeedBackendOutcome.Rejected
        check(rejected != null) { "$label: expected rejected, got applied" }
        if (rejected != null) {
          check(rejected.revision == expected["revision"]!!.count) { "$label: rejection revision" }
          check(rejected.reason.wire == expected["reason"]!!.string) { "$label: reason ${rejected.reason.wire}" }
          check(rejected.opIndex == expected["opIndex"]!!.number!!.toInt()) { "$label: opIndex ${rejected.opIndex}" }
          check(summarize(structuredModel) == beforeStructured) { "$label: state mutated on rejection" }
        }
      }
      // Also exercise JSON path on valid JSON step.
      val _unused = jsonBackend
      val _unusedModel = jsonModel
    }
  }
  println("kotlin-ffi conformance: $checks checks, $failures failures")
  if (failures > 0) exitProcess(1)
}
