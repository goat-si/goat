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
 * Reduces a row batch on the decoder thread and commits the projected delta on main, and always settles:
 * a decoder that refuses the job (the view was cleaned up), a main thread that refuses the post, an unavailable
 * or poisoned Rust backend, or a throw while reducing or committing rejects the call and latches terminal
 * failure (instead of silently spawning a fresh revision-0 backend while the UI holds earlier rows).
 * `log` gets only the failure kind.
 */
internal fun <T> runRowBatch(
  payload: T,
  decoder: (Runnable) -> Unit,
  main: (Runnable) -> Boolean,
  latchedFailureCode: () -> String?,
  latchFailure: (String) -> Unit,
  reduce: (T) -> FeedBackendOutcome,
  commitOnMain: (FeedBackendOutcome) -> Map<String, Any>,
  settlement: BatchSettlement,
  log: (String) -> Unit,
) {
  fun fail(code: String, stage: String, error: Throwable?) {
    val kind = error?.javaClass?.simpleName ?: "refused"
    log("applyRowBatch $stage failed: $kind")
    settlement.reject(code, "GoatThreadFeed $stage failed: $kind")
  }

  latchedFailureCode()?.let { code ->
    settlement.reject(code, "GoatThreadFeed pipeline failed; remount required")
    return
  }

  try {
    decoder(Runnable {
      latchedFailureCode()?.let { code ->
        settlement.reject(code, "GoatThreadFeed pipeline failed; remount required")
        return@Runnable
      }
      val outcome = try {
        reduce(payload)
      } catch (error: FeedBackendException) {
        if (error.poisoned) latchFailure(error.code)
        fail(error.code, "reduce", error)
        return@Runnable
      } catch (error: Throwable) {
        latchFailure("ERR_FEED_APPLY")
        fail("ERR_FEED_DECODE", "reduce", error)
        return@Runnable
      }

      val posted = try {
        main(Runnable {
          latchedFailureCode()?.let { code ->
            settlement.reject(code, "GoatThreadFeed pipeline failed before commit")
            return@Runnable
          }
          try {
            val result = commitOnMain(outcome)
            settlement.resolve(result)
          } catch (error: FeedBackendException) {
            latchFailure(error.code)
            fail(error.code, "apply", error)
          } catch (error: Throwable) {
            latchFailure("ERR_FEED_APPLY")
            fail("ERR_FEED_APPLY", "apply", error)
          }
        })
      } catch (error: Throwable) {
        latchFailure("ERR_FEED_APPLY")
        fail("ERR_FEED_MAIN", "main hand-off", error)
        return@Runnable
      }
      if (!posted) {
        latchFailure("ERR_FEED_APPLY")
        fail("ERR_FEED_MAIN", "main hand-off", null)
      }
    })
  } catch (error: Throwable) {
    fail("ERR_FEED_GONE", "schedule", error)
  }
}
