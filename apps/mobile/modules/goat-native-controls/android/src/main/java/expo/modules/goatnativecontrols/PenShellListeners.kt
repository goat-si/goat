package expo.modules.goatnativecontrols

/**
 * Listeners of one process-wide shell event, by token. Each Expo module instance adds its own and removes them in
 * OnDestroy, so recreating a module never stops the shared monitors or leaves a dead emitter behind.
 */
class PenShellListeners<E> {
  private val listeners = LinkedHashMap<Int, (E) -> Unit>()
  private var next = 0

  @Synchronized fun add(listener: (E) -> Unit): Int {
    next += 1
    listeners[next] = listener
    return next
  }

  @Synchronized fun remove(token: Int) {
    listeners.remove(token)
  }

  val count: Int @Synchronized get() = listeners.size

  /**
   * Calls every listener outside the lock, so a listener may add or remove listeners. One that throws (a module's
   * emitter torn down mid-call) does not keep the event from the others.
   */
  fun emit(event: E) {
    val current = synchronized(this) { listeners.values.toList() }
    for (listener in current) runCatching { listener(event) }
  }
}
