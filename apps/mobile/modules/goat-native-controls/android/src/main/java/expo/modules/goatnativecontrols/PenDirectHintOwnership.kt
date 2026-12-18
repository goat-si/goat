package expo.modules.goatnativecontrols

import android.content.Context
import java.io.File

/** The shared provider accepts calls from arbitrary dial worker threads. */
interface PenDirectHintProvider {
  fun dialToken(nodeId: String): String
  fun sharedHints(token: String, nodeId: String, noisePubB64: String): String
  fun observeShared(token: String, nodeId: String, noisePubB64: String, phonePubB64: String, winner: String, raced: String, refused: Boolean): String
  fun completeShared(reservation: String, token: String, nodeId: String, noisePubB64: String, phonePubB64: String, answered: Boolean, direct: String, relays: String)
  fun forget(nodeId: String)
  fun forgetStoredBefore(nodeId: String, atMs: Long)
  fun clear()
  fun noteNetworkChanged()
}

/** A process has exactly one writer, including across Expo module recreation. */
class PenDirectHintOwnership internal constructor() {
  companion object { val shared = PenDirectHintOwnership() }
  enum class Owner { UNDECIDED, GO, RUST }

  private var state = Owner.UNDECIDED
  private var provider: PenDirectHintProvider? = null
  val owner: Owner get() = synchronized(this) { state }
  val rustProvider: PenDirectHintProvider? get() = synchronized(this) { provider }

  fun cacheFilePath(context: Context): String = File(context.noBackupFilesDir, "goat-pen-direct-addrs.json").path

  @Synchronized
  fun claimRust(make: () -> PenDirectHintProvider): PenDirectHintProvider? {
    if (state != Owner.UNDECIDED) return provider
    val created = runCatching(make).getOrNull() ?: return null
    provider = created
    state = Owner.RUST
    return created
  }

  @Synchronized
  fun resolveForGo(): PenDirectHintProvider? {
    if (state == Owner.UNDECIDED) state = Owner.GO
    return provider
  }

  /**
   * Deletes the hint file at [path] and its `.direct-addrs-*` temporary siblings without loading them, only while no
   * transport owns the file (mobile Pen L3-A: a JS runtime that did not claim it forgets this way). The monitor keeps a
   * claim from interleaving. False, with nothing deleted, once a provider (or Go) owns the file; throws when a delete fails.
   */
  @Synchronized
  fun discardUnclaimed(path: String): Boolean {
    if (state != Owner.UNDECIDED) return false
    val file = File(path)
    val siblings = file.parentFile?.listFiles { _, name -> name.startsWith(".direct-addrs-") }.orEmpty()
    for (target in listOf(file) + siblings) {
      if (target.exists() && !target.delete()) throw java.io.IOException("could not delete " + target.name)
    }
    return true
  }
}
