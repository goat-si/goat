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
}
