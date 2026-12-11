package expo.modules.goatpen

/**
 * Native background marks for the JS release deadlines. React Native pauses JS timers when the Android host pauses, so
 * the 10 s peer release and the 30 s direct socket close (one-hop-demand-loop.ts, mobile-socket-governor.ts) cannot
 * fire in the background; this emits each mark from a native timer and JS runs the overdue releases on it. Foreground
 * cancels the marks; a mark whose cancel raced with its run is dropped by the generation check.
 */
internal class BackgroundQuiesce(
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
        synchronized(this) {
          if (active && !destroyed && generation == current) emit(mark)
        }
      })
    }
  }

  @Synchronized fun foreground() {
    active = false
    generation++
    cancellations.forEach { it() }
    cancellations.clear()
  }

  @Synchronized fun destroy() {
    destroyed = true
    foreground()
  }
}
