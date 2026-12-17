package expo.modules.goatnativecontrols

/**
 * Which Go Pen entries this process ran (mobile Pen L1-E). GoatPen, the Go-linked module, records each one: a dial
 * (socket, pairing, HTTP, media, account admission) or the media proxy as transport use, the startup relay preload and
 * the direct-hint owner install as plain entries. The shell keeps the record because the shell is Go-free: JS asks
 * whether Go holds transport state (relay winners, MagicDNS answers, tunnel sessions) without loading or calling Go,
 * and the record lives as long as the process, so a JS reload still sees it. The iOS twin is ios/PenGoUse.swift.
 */
class PenGoUse {
  companion object {
    @JvmStatic val shared = PenGoUse()
  }

  private val counts = LinkedHashMap<String, Int>()
  private var transport = false

  @Synchronized fun note(entry: String, transport: Boolean) {
    counts[entry] = (counts[entry] ?: 0) + 1
    if (transport) this.transport = true
  }

  /** Whether this process made a Go Pen dial: only then can Go hold state a network change must clear. */
  val transportUsed: Boolean @Synchronized get() = transport

  /** Each entry once, in first-use order, with its count when above one ("dial x3"). */
  val entries: List<String> @Synchronized get() = counts.map { (name, count) -> if (count > 1) "$name x$count" else name }
}
