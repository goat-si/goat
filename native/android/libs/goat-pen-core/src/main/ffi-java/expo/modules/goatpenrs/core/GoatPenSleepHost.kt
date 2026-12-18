package expo.modules.goatpenrs.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import java.util.IdentityHashMap
import java.util.concurrent.Executors

/**
 * Pure Expo-free sleep ingress exception carrying its wire code (`ERR_PEN_SLEEP_*`).
 */
class GoatPenSleepFailure(val code: String, override val message: String) : Exception(message) {
  companion object {
    fun from(error: Throwable): GoatPenSleepFailure = when (error) {
      is GoatPenSleepFailure -> error
      is PenSleepException.Refused -> GoatPenSleepFailure("ERR_PEN_SLEEP_REFUSED", error.detail)
      is PenSleepException.Stopped -> GoatPenSleepFailure("ERR_PEN_SLEEP_STOPPED", "sleep ingress stopped: ${error.detail}")
      is PenSleepException.UnknownHandle -> GoatPenSleepFailure("ERR_PEN_SLEEP_UNKNOWN_HANDLE", "unknown sleep ingress handle")
      is PenSleepException.Fatal -> GoatPenSleepFailure("ERR_PEN_SLEEP_FATAL", error.detail)
      else -> GoatPenSleepFailure("ERR_PEN_SLEEP_FATAL", error.toString())
    }
  }
}

/**
 * Process-scoped Rust sleep owner registry and dedicated control/IO dispatchers.
 */
object GoatPenSleepOwners {
  val control = CoroutineScope(
    SupervisorJob() + Executors.newSingleThreadExecutor { task ->
      Thread(task, "goat-penrs-sleep-control").apply { isDaemon = true }
    }.asCoroutineDispatcher(),
  )

  val io = CoroutineScope(
    SupervisorJob() + Executors.newFixedThreadPool(4) { task ->
      Thread(task, "goat-penrs-sleep-io").apply { isDaemon = true }
    }.asCoroutineDispatcher(),
  )

  private val owners = IdentityHashMap<Any, Result<ULong>>()

  fun created(ownerKey: Any) {
    val state = runCatching { penSleepOwnerOpen() }
    val previous = synchronized(owners) { owners.put(ownerKey, state) }
    previous?.getOrNull()?.let { runCatching { penSleepOwnerClose(it) } }
  }

  fun destroyed(ownerKey: Any) {
    val state = synchronized(owners) { owners.remove(ownerKey) } ?: return
    state.getOrNull()?.let { runCatching { penSleepOwnerClose(it) } }
  }

  fun owner(ownerKey: Any): ULong {
    val state = synchronized(owners) { owners[ownerKey] }
      ?: throw GoatPenSleepFailure("ERR_PEN_SLEEP_STOPPED", "sleep ingress stopped: owner destroyed")
    return state.getOrElse {
      throw GoatPenSleepFailure("ERR_PEN_SLEEP_FATAL", "sleep ingress owner could not be opened: $it")
    }
  }
}

inline fun <T> penSleepCall(body: () -> T): T = try {
  body()
} catch (error: Throwable) {
  throw GoatPenSleepFailure.from(error)
}

fun penSleepToken(value: Double): ULong {
  if (!(value >= 0.0 && value <= 9_007_199_254_740_991.0 && Math.rint(value) == value)) {
    throw GoatPenSleepFailure("ERR_PEN_SLEEP_REFUSED", "invalid sleep ingress token")
  }
  return value.toLong().toULong()
}

fun penSleepInt64(value: Double): Long {
  if (!(value.isFinite() && Math.rint(value) == value && Math.abs(value) <= 9_007_199_254_740_991.0)) {
    throw GoatPenSleepFailure("ERR_PEN_SLEEP_REFUSED", "invalid sleep ingress duration")
  }
  return value.toLong()
}

fun penSleepUInt(value: Int): UInt = if (value < 0) 0u else value.toUInt()

fun penSleepString(options: Map<String, Any?>, key: String, fallback: String? = null): String =
  options[key] as? String ?: fallback ?: throw GoatPenSleepFailure("ERR_PEN_SLEEP_REFUSED", "missing $key")

fun penSleepUInt32(options: Map<String, Any?>, key: String, fallback: UInt): UInt {
  val value = options[key] ?: return fallback
  val number = (value as? Number)?.toDouble() ?: throw GoatPenSleepFailure("ERR_PEN_SLEEP_REFUSED", "invalid $key")
  if (!number.isFinite() || Math.rint(number) != number || number < 0.0 || number > UInt.MAX_VALUE.toDouble()) {
    throw GoatPenSleepFailure("ERR_PEN_SLEEP_REFUSED", "invalid $key")
  }
  return number.toLong().toUInt()
}
