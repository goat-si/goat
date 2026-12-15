package expo.modules.goatpen

import android.content.Context
import java.io.File
import penbridge.Penbridge

/**
 * The phone's direct-address cache (the candidates and relays paired nodes told this phone; pen/mobile DirectAddrCache,
 * owned by Go): the one place its file is named, used by GoatPenModule and by the Rust Pen transport's hint store
 * (goat-pen-rs GoatPenDirectHintStore). Every call may touch storage: never call it on the main thread. The Rust
 * transport calls it only from its blocking worker threads.
 */
object GoatPenDirectHints {
  private const val FILE_NAME = "goat-pen-direct-addrs.json"

  @Volatile private var path: String? = null

  /** No-backup storage: hints for this device only. Go reads the file in the background and keeps the cache when the path is unchanged. */
  fun useCacheFile(context: Context) {
    val file = File(context.noBackupFilesDir, FILE_NAME).path
    path = file
    Penbridge.setDirectAddrCacheFile(file)
  }

  /** The file GoatPenModule named, for callers without a Context (nothing yet when the module was not created). */
  private fun useNamedCacheFile() {
    path?.let { Penbridge.setDirectAddrCacheFile(it) }
  }

  /** The node's generation as a Rust dial starts (penbridge RustDirectDialToken). */
  fun dialToken(nodeId: String): String {
    useNamedCacheFile()
    return Penbridge.rustDirectDialToken(nodeId)
  }

  /** The node's cached hints for a Rust dial, as JSON (penbridge RustDirectHints). */
  fun hints(token: String, nodeId: String, noisePub: String): String = Penbridge.rustDirectHints(token, nodeId, noisePub)

  /** How a Rust dial with phone key [phonePub] ended; a refresh reservation or "" (penbridge RustObserveDirectDial). */
  fun observe(token: String, nodeId: String, noisePub: String, phonePub: String, winner: String, raced: String, refused: Boolean): String =
    Penbridge.rustObserveDirectDial(token, nodeId, noisePub, phonePub, winner, raced, refused)

  /** Ends a reservation with the node's answer (penbridge RustCompleteDirectAsk). */
  fun complete(reservation: String, token: String, nodeId: String, noisePub: String, phonePub: String, answered: Boolean, direct: String, relays: String) {
    Penbridge.rustCompleteDirectAsk(reservation, token, nodeId, noisePub, phonePub, answered, direct, relays)
  }
}
