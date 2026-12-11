package expo.modules.goatterminal

import java.util.concurrent.Executor

/**
 * Loads one value off the calling thread and hands it out once it is ready. Callers get the fallback at once, and
 * listeners hear about the loaded value on the main executor. The load runs at most once: a failed load keeps the
 * fallback for good, since a missing bundled asset does not appear later. Android-free so plain JVM tests cover it;
 * TerminalFontLoader binds it to Typeface, one background thread and the main looper.
 */
internal class TerminalFontLoaderCore<T : Any>(
  private val fallback: T,
  private val background: Executor,
  private val main: Executor,
  private val load: () -> T,
  private val onFailure: (Exception) -> Unit,
) {
  private enum class State { IDLE, LOADING, LOADED, FAILED }

  private val lock = Any()
  private var state = State.IDLE
  private var value: T = fallback
  private val listeners = LinkedHashSet<(T) -> Unit>()

  /** The loaded value, or the fallback while loading and after a failed load. */
  fun current(): T = synchronized(lock) { value }

  /**
   * Returns the current value without waiting. Until the real value is loaded, onLoaded is kept and called once on the
   * main executor when it arrives (never after a failed load). The first call starts the load.
   */
  fun request(onLoaded: (T) -> Unit): T {
    synchronized(lock) {
      when (state) {
        State.LOADED, State.FAILED -> return value
        State.LOADING -> {
          listeners += onLoaded
          return value
        }
        State.IDLE -> {
          state = State.LOADING
          listeners += onLoaded
        }
      }
    }
    background.execute { runLoad() }
    return fallback
  }

  /** Forgets onLoaded, for a view that goes away before the load finishes. */
  fun removeListener(onLoaded: (T) -> Unit) {
    synchronized(lock) { listeners -= onLoaded }
  }

  @Suppress("TooGenericExceptionCaught") // Typeface.createFromAsset reports a missing asset as a RuntimeException.
  private fun runLoad() {
    val result = try {
      load()
    } catch (error: Exception) {
      onFailure(error)
      null
    }
    main.execute { publish(result) }
  }

  private fun publish(result: T?) {
    if (result == null) {
      synchronized(lock) {
        state = State.FAILED
        listeners.clear()
      }
      return
    }
    val notify = synchronized(lock) {
      value = result
      state = State.LOADED
      listeners.toList().also { listeners.clear() }
    }
    for (listener in notify) listener(result)
  }
}
