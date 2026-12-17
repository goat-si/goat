package expo.modules.goatnativecontrols

/**
 * Coalesces each stream's inbound frames before they cross to JS (mobile PRD Phase 0). A frame that arrives when its
 * stream has delivered nothing for [windowNs] goes out at once, alone; frames that follow a delivery within the window
 * are held and go out together [windowNs] after the first of them, or at once when they reach [maxFrames] or
 * [maxBytes]. Frames keep their order. Not thread-safe: call every method from one thread, the one [schedule] runs its
 * work on. The iOS twin is ios/InboundBatcher.swift.
 */
class InboundBatcher<K, F>(
  val windowNs: Long = 2_000_000L,
  val maxFrames: Int = 64,
  val maxBytes: Int = 256 * 1024,
  private val now: () -> Long = System::nanoTime,
  private val schedule: (delayNs: Long, work: () -> Unit) -> (() -> Unit),
  private val deliver: (key: K, frames: List<F>) -> Unit,
) {
  private val pending = HashMap<K, MutableList<F>>()
  private val pendingBytes = HashMap<K, Int>()
  private val cancelFlush = HashMap<K, () -> Unit>()
  private val lastDeliveryNs = HashMap<K, Long>()

  fun enqueue(key: K, frame: F, bytes: Int) {
    val t = now()
    if (!pending.containsKey(key)) {
      val last = lastDeliveryNs[key]
      if (last == null || t - last >= windowNs) {
        lastDeliveryNs[key] = t
        deliver(key, listOf(frame))
        return
      }
    }
    val frames = pending.getOrPut(key) { ArrayList() }
    frames.add(frame)
    val total = (pendingBytes[key] ?: 0) + bytes
    pendingBytes[key] = total
    if (frames.size >= maxFrames || total >= maxBytes) {
      flush(key)
      return
    }
    if (!cancelFlush.containsKey(key)) {
      cancelFlush[key] = schedule(windowNs) { flush(key) }
    }
  }

  /** Delivers what the stream holds now, if anything. */
  fun flush(key: K) {
    cancelFlush.remove(key)?.invoke()
    pendingBytes.remove(key)
    val frames = pending.remove(key)
    if (frames.isNullOrEmpty()) return
    lastDeliveryNs[key] = now()
    deliver(key, frames)
  }

  /** Delivers what the stream holds and forgets it (the stream ended). */
  fun finish(key: K) {
    flush(key)
    lastDeliveryNs.remove(key)
  }

  /** Forgets the stream without delivering what it holds. */
  fun drop(key: K) {
    cancelFlush.remove(key)?.invoke()
    pending.remove(key)
    pendingBytes.remove(key)
    lastDeliveryNs.remove(key)
  }

  /** Forgets every stream without delivering. */
  fun reset() {
    cancelFlush.values.forEach { it() }
    cancelFlush.clear()
    pending.clear()
    pendingBytes.clear()
    lastDeliveryNs.clear()
  }
}
