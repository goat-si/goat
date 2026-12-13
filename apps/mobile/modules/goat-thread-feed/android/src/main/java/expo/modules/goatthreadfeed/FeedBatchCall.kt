package expo.modules.goatthreadfeed

import java.util.concurrent.atomic.AtomicBoolean

/** Answers one `applyRowBatch` call exactly once: a second resolve or reject is dropped. */
internal class BatchSettlement(
  private val onResolve: (Map<String, Any>) -> Unit,
  private val onReject: (code: String, message: String) -> Unit,
) {
  private val done = AtomicBoolean(false)

  val settled: Boolean get() = done.get()

  fun resolve(result: Map<String, Any>) {
    if (done.compareAndSet(false, true)) onResolve(result)
  }

  fun reject(code: String, message: String) {
    if (done.compareAndSet(false, true)) onReject(code, message)
  }
}

/**
 * Parses a row batch on the decoder and applies it on main, and always settles: a decoder that refuses the job
 * (the view was cleaned up), a main thread that refuses the post, or a throw while parsing or applying rejects the
 * call instead of leaving JavaScript waiting on a promise nobody answers. `log` gets only the failure kind.
 */
internal fun runRowBatch(
  json: String,
  decoder: (Runnable) -> Unit,
  main: (Runnable) -> Boolean,
  parse: (String) -> JsonValue?,
  apply: (JsonValue?) -> Map<String, Any>,
  settlement: BatchSettlement,
  log: (String) -> Unit,
) {
  fun fail(code: String, stage: String, error: Throwable?) {
    val kind = error?.javaClass?.simpleName ?: "refused"
    log("applyRowBatch $stage failed: $kind")
    settlement.reject(code, "GoatThreadFeed $stage failed: $kind")
  }
  try {
    decoder(Runnable {
      try {
        val decoded = parse(json)
        val posted = main(Runnable {
          try {
            settlement.resolve(apply(decoded))
          } catch (error: Throwable) {
            fail("ERR_FEED_APPLY", "apply", error)
          }
        })
        if (!posted) fail("ERR_FEED_MAIN", "main hand-off", null)
      } catch (error: Throwable) {
        fail("ERR_FEED_DECODE", "decode", error)
      }
    })
  } catch (error: Throwable) {
    fail("ERR_FEED_GONE", "schedule", error)
  }
}
