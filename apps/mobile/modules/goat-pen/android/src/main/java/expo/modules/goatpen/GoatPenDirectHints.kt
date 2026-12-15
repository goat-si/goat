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

  private var initialized = false

  /** The Go lifecycle worker and the first Rust dial can arrive in either order. Publish only after Go accepts the path. */
  @Synchronized
  fun useCacheFile(context: Context) {
    if (initialized) return
    Penbridge.setDirectAddrCacheFile(File(context.noBackupFilesDir, FILE_NAME).path)
    initialized = true
  }

  /** The node's generation as a Rust dial starts (penbridge RustDirectDialToken). */
  fun dialToken(context: Context, nodeId: String): String {
    useCacheFile(context)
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
