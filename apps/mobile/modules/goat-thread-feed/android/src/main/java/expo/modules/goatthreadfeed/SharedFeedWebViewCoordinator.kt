package expo.modules.goatthreadfeed

/** UI thread only. Slots exist only while the owning pool holds a live view. */
internal object SharedFeedWebViewCoordinator {
  private data class Slot(val owner: FeedWebViewPool, val id: String)
  private val oldestFirst = mutableListOf<Slot>()
  private var pressure = WebViewPressure.NORMAL

  fun acquire(owner: FeedWebViewPool, id: String): Boolean {
    val slot = Slot(owner, id)
    val cap = WebViewLru.cap(pressure)
    if (cap == 0 || !owner.enabled) return false
    if (!oldestFirst.remove(slot) && oldestFirst.size >= cap) {
      val victim = oldestFirst.firstOrNull { !it.owner.visible(it.id) }
      if (victim == null && !owner.visible(id)) return false
      evict(victim ?: oldestFirst.first())
    }
    oldestFirst.add(slot)
    return true
  }

  fun release(owner: FeedWebViewPool, id: String) {
    oldestFirst.remove(Slot(owner, id))
  }

  fun foreground() {
    if (pressure == WebViewPressure.BACKGROUND) pressure = WebViewPressure.NORMAL
  }

  fun setPressure(next: WebViewPressure) {
    if (pressure == WebViewPressure.BACKGROUND && next == WebViewPressure.MEMORY_WARNING) return
    pressure = next
    while (oldestFirst.size > WebViewLru.cap(next)) {
      evict(oldestFirst.firstOrNull { !it.owner.visible(it.id) } ?: oldestFirst.first())
    }
  }

  private fun evict(slot: Slot) {
    oldestFirst.remove(slot)
    slot.owner.evict(slot.id)
  }
}
