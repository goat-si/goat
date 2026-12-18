package si.goat.mobile.pen

/** UI_HIDDEN and RUNNING_LOW or worse are opportunities to release recomputable state. */
class MemoryTrimDispatcher(private val targets: List<() -> Unit>) {
  fun trim(level: Int) {
    if (level < 10) return
    targets.forEach { it() }
  }
}
