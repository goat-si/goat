package expo.modules.goatpenrs

import android.content.Context
import expo.modules.goatpen.GoatPenDirectHints
import expo.modules.goatpenrs.core.PenDirectHintStore

/**
 * Rust's [PenDirectHintStore] over the Go-owned direct-address cache ([GoatPenDirectHints] in goat-pen). The Rust
 * transport calls it only from its blocking worker threads, each call bounded on the Rust side.
 *
 * iOS twin: `ios/GoatPenDirectHintStore.swift`.
 */
internal class GoatPenDirectHintStore(context: Context) : PenDirectHintStore {
  // Construction can run on the JS thread. Resolve noBackupFilesDir only in the Rust callback.
  private val application = context.applicationContext

  override fun dialToken(nodeId: String): String = GoatPenDirectHints.dialToken(application, nodeId)

  override fun hints(token: String, nodeId: String, noisePubB64: String): String =
    GoatPenDirectHints.hints(token, nodeId, noisePubB64)

  override fun observe(
    token: String,
    nodeId: String,
    noisePubB64: String,
    phonePubB64: String,
    winner: String,
    raced: String,
    refused: Boolean,
  ): String = GoatPenDirectHints.observe(token, nodeId, noisePubB64, phonePubB64, winner, raced, refused)

  override fun complete(
    reservation: String,
    token: String,
    nodeId: String,
    noisePubB64: String,
    phonePubB64: String,
    answered: Boolean,
    direct: String,
    relays: String,
  ) {
    GoatPenDirectHints.complete(reservation, token, nodeId, noisePubB64, phonePubB64, answered, direct, relays)
  }
}
