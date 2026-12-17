package expo.modules.goatnativecontrols

/**
 * Native background marks for the JS release deadlines. React Native pauses JS timers when the Android host pauses, so
 * the 10 s peer release and the 30 s direct socket close (one-hop-demand-loop.ts, mobile-socket-governor.ts) cannot
 * fire in the background; this emits each mark from a native timer and JS runs the overdue releases on it. Foreground
 * cancels the marks; a mark whose cancel raced with its run is dropped by the generation check.
 */
class BackgroundQuiesce(
  private val schedule: (Long, () -> Unit) -> (() -> Unit),
  private val emit: (Long) -> Unit,
) {
  companion object {
    const val PEER_RELEASE_MS = 10_000L
    const val DIRECT_CLOSE_MS = 30_000L
  }

  private var generation = 0
  private var active = false
  private var destroyed = false
  private val cancellations = mutableListOf<() -> Unit>()

  @Synchronized fun background() {
    if (destroyed || active) return
    active = true
    val current = ++generation
    for (mark in listOf(PEER_RELEASE_MS, DIRECT_CLOSE_MS)) {
      cancellations.add(schedule(mark) {
        // Release the monitor before emitting so foreground() on the Android main thread never blocks on sendEvent.
        val shouldEmit = synchronized(this) {
          active && !destroyed && generation == current
        }
        if (shouldEmit) emit(mark)
      })
    }
  }

  private fun clearMarks(markDestroyed: Boolean): List<() -> Unit> = synchronized(this) {
    if (markDestroyed) destroyed = true
    active = false
    generation++
    val pending = cancellations.toList()
    cancellations.clear()
    pending
  }

  fun foreground() {
    clearMarks(markDestroyed = false).forEach { it() }
  }

  fun destroy() {
    clearMarks(markDestroyed = true).forEach { it() }
  }
}
