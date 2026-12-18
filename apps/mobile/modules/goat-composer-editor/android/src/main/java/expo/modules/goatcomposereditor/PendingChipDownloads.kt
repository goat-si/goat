package expo.modules.goatcomposereditor

/** Main-thread confined. Overflow is ignored; a later bind may retry. */
internal class PendingChipDownloads<T>(private val maxUrls: Int, private val maxCallbacks: Int) {
  private val entries = HashMap<String, MutableSet<T>>()

  enum class Result { START, WAIT, DROPPED }

  fun add(uri: String, callback: T): Result {
    val callbacks = entries[uri]
    if (callbacks != null) {
      if (callback in callbacks) return Result.WAIT
      if (callbacks.size >= maxCallbacks) return Result.DROPPED
      callbacks.add(callback)
      return Result.WAIT
    }
    if (entries.size >= maxUrls || maxCallbacks <= 0) return Result.DROPPED
    entries[uri] = mutableSetOf(callback)
    return Result.START
  }

  fun remove(uri: String): Set<T> = entries.remove(uri) ?: emptySet()
}
