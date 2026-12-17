package expo.modules.goatpenrs

import expo.modules.goatnativecontrols.PenDirectHintOwnership
import expo.modules.goatnativecontrols.PenDirectHintProvider
import expo.modules.goatpenrs.core.PenDirectHintCache
import java.util.concurrent.Executors
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher

/** The cache and its serial maintenance queue survive module recreation. Dials call the cache directly. */
internal class GoatPenRustHintProvider(val cache: PenDirectHintCache) : PenDirectHintProvider {
  companion object {
    private val executor = Executors.newSingleThreadExecutor { work -> Thread(work, "pen-direct-hints") }
    val queue = CoroutineScope(SupervisorJob() + executor.asCoroutineDispatcher())

    fun claimed(): GoatPenRustHintProvider =
      PenDirectHintOwnership.shared.rustProvider as? GoatPenRustHintProvider ?: error("direct hint cache unclaimed")
  }

  override fun dialToken(nodeId: String) = cache.dialToken(nodeId)
  override fun sharedHints(token: String, nodeId: String, noisePubB64: String) = cache.sharedHints(token, nodeId, noisePubB64)
  override fun observeShared(token: String, nodeId: String, noisePubB64: String, phonePubB64: String, winner: String, raced: String, refused: Boolean) =
    cache.observeShared(token, nodeId, noisePubB64, phonePubB64, winner, raced, refused)
  override fun completeShared(reservation: String, token: String, nodeId: String, noisePubB64: String, phonePubB64: String, answered: Boolean, direct: String, relays: String) =
    cache.completeShared(reservation, token, nodeId, noisePubB64, phonePubB64, answered, direct, relays)
  override fun forget(nodeId: String) = cache.forget(nodeId)
  override fun forgetStoredBefore(nodeId: String, atMs: Long) = cache.forgetStoredBefore(nodeId, atMs)
  override fun clear() = cache.clear()
  override fun noteNetworkChanged() = cache.noteNetworkChanged()
}
