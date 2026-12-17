package expo.modules.goatpen

import android.content.Context
import android.util.Log
import expo.modules.goatnativecontrols.PenDirectHintOwnership
import expo.modules.goatnativecontrols.PenDirectHintProvider
import expo.modules.goatnativecontrols.PenGoUse
import penbridge.DirectAddrOwner
import penbridge.DirectAddrStore
import penbridge.Penbridge

/**
 * Registration is lazy. Only the first hint use commits the process to a writer. GoatPen installs the adapter right
 * before its first Go hint use (installDirectAddrOwner), once per process.
 */
internal class GoatPenDirectHints private constructor(private val app: Context) : DirectAddrOwner {
  companion object {
    @Volatile private var installed = false

    fun installOnce(context: Context) {
      if (installed) return
      synchronized(this) {
        if (installed) return
        PenGoUse.shared.note("directAddrOwner", transport = false)
        Penbridge.setDirectAddrOwner(GoatPenDirectHints(context.applicationContext))
        installed = true
      }
    }
  }

  override fun cacheFilePath() = PenDirectHintOwnership.shared.cacheFilePath(app)
  override fun rustStore(): DirectAddrStore? = PenDirectHintOwnership.shared.resolveForGo()?.let(::Store)

  private class Store(private val provider: PenDirectHintProvider) : DirectAddrStore {
    override fun dialToken(nodeId: String) = provider.dialToken(nodeId)
    override fun sharedHints(token: String, nodeId: String, noisePub: String) = provider.sharedHints(token, nodeId, noisePub)
    override fun observeShared(token: String, nodeId: String, noisePub: String, phone: String, winner: String, raced: String, refused: Boolean) =
      provider.observeShared(token, nodeId, noisePub, phone, winner, raced, refused)
    override fun completeShared(reservation: String, token: String, nodeId: String, noisePub: String, phone: String, answered: Boolean, direct: String, relays: String) =
      provider.completeShared(reservation, token, nodeId, noisePub, phone, answered, direct, relays)
    override fun forget(nodeId: String) = cleanup { provider.forget(nodeId) }
    override fun forgetStoredBefore(nodeId: String, atMs: Long) = cleanup { provider.forgetStoredBefore(nodeId, atMs) }
    override fun clear() = cleanup { provider.clear() }

    // gomobile callbacks have no error return. JS calls the throwing provider directly for durable cleanup.
    private fun cleanup(work: () -> Unit) {
      try {
        work()
      } catch (_: Exception) {
        Log.e("GoatPen", "Direct hint cleanup could not be persisted")
      }
    }
  }
}
