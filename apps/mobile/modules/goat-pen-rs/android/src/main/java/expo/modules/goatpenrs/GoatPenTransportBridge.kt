package expo.modules.goatpenrs

import android.util.Base64
import expo.modules.goatnativecontrols.NativeFrameIngress
import expo.modules.goatnativecontrols.PenDirectHintOwnership
import expo.modules.goatpenrs.core.PenCloseEvent
import expo.modules.goatpenrs.core.PenListenerException
import expo.modules.goatpenrs.core.PenOpenOptions
import expo.modules.goatpenrs.core.PenPathKind
import expo.modules.goatpenrs.core.PenSocketListener
import expo.modules.goatpenrs.core.PenTransportConfig
import expo.modules.goatpenrs.core.PenTransportException
import expo.modules.goatpenrs.core.PenTransportManager
import expo.modules.goatpenrs.core.defaultPenTransportConfig
import java.lang.ref.WeakReference

/**
 * Bridge between Expo's [GoatPenRsModule] and Rust's sync-only [PenTransportManager] (Stage 4).
 *
 * Lazy by design: the [PenTransportManager] (and its internal 2-thread Tokio runtime) is created
 * only on the first [openSocket] call, so a Go recovery launch never starts the Rust transport.
 * Inbound text frames pass through [NativeFrameIngress.shared] ([GoatClientCoreSockets]) so Rust
 * Pen sockets get the exact same native ClientCore zero-copy fast path as Go Pen sockets.
 *
 * iOS twin: `ios/GoatPenTransportBridge.swift`.
 */
class GoatPenTransportBridge(
  private val config: PenTransportConfig = defaultPenTransportConfig(),
  private val ingress: NativeFrameIngress = NativeFrameIngress.shared,
  private val emit: (name: String, body: Map<String, Any?>) -> Unit,
) {
  private class ListenerAdapter(bridge: GoatPenTransportBridge) : PenSocketListener {
    private val ref = WeakReference(bridge)

    override fun onOpen(socketId: String, generation: ULong, path: PenPathKind) {
      val bridge = ref.get() ?: throw PenListenerException.Failed("transport bridge deallocated")
      bridge.handleOpen(socketId, generation, path)
    }

    override fun onTextFrame(socketId: String, generation: ULong, text: String) {
      val bridge = ref.get() ?: throw PenListenerException.Failed("transport bridge deallocated")
      bridge.handleTextFrame(socketId, generation, text)
    }

    override fun onBinaryFrame(socketId: String, generation: ULong, data: ByteArray) {
      val bridge = ref.get() ?: throw PenListenerException.Failed("transport bridge deallocated")
      bridge.handleBinaryFrame(socketId, generation, data)
    }

    override fun onClose(event: PenCloseEvent) {
      val bridge = ref.get() ?: return
      bridge.handleClose(event)
    }
  }

  private val lock = Any()
  private var manager: PenTransportManager? = null
  private var destroyed = false
  private val pipeline = GoatPenFramePipeline { socketId, generation, frames ->
    emit(
      "onPenSocketMessages",
      mapOf(
        "socketId" to socketId,
        "generation" to generation.toDouble(),
        "frames" to frames,
      ),
    )
  }

  private fun ensureManager(): PenTransportManager = synchronized(lock) {
    if (destroyed) throw PenTransportException.ShutDown()
    manager ?: run {
      val provider = PenDirectHintOwnership.shared.rustProvider as? GoatPenRustHintProvider
      if (provider == null) PenTransportManager(config)
      else PenTransportManager.newWithDirectHintCache(config, provider.cache)
    }.also { manager = it }
  }

  private fun existingManager(): PenTransportManager? = synchronized(lock) { manager }

  fun openSocket(options: PenOpenOptions) {
    val mgr = ensureManager()
    mgr.openSocket(options, ListenerAdapter(this))
  }

  fun cancelOpen(socketId: String, generation: ULong): Boolean {
    val mgr = existingManager() ?: return false
    return mgr.cancelOpen(socketId, generation)
  }

  fun sendText(socketId: String, text: String) {
    val mgr = existingManager() ?: throw PenTransportException.SocketNotFound(socketId)
    mgr.sendText(socketId, text)
  }

  fun sendBinary(socketId: String, data: ByteArray) {
    val mgr = existingManager() ?: throw PenTransportException.SocketNotFound(socketId)
    mgr.sendBinary(socketId, data)
  }

  fun offerSchemaBinary(socketId: String, reqId: String) {
    val mgr = existingManager() ?: throw PenTransportException.SocketNotFound(socketId)
    mgr.offerSchemaBinary(socketId, reqId)
  }

  fun sendSchemaBinary(socketId: String, text: String) {
    val mgr = existingManager() ?: throw PenTransportException.SocketNotFound(socketId)
    mgr.sendSchemaBinary(socketId, text)
  }

  fun offerClientWsZstd(socketId: String, reqId: String, includeSchemaBinary: Boolean) {
    val mgr = existingManager() ?: throw PenTransportException.SocketNotFound(socketId)
    mgr.offerClientWsZstd(socketId, reqId, includeSchemaBinary)
  }

  fun closeSocket(socketId: String, code: UShort, reason: String): Boolean {
    val mgr = existingManager() ?: return false
    return mgr.closeSocket(socketId, code, reason)
  }

  fun socketPath(socketId: String): String {
    val mgr = existingManager() ?: return "unknown"
    return pathString(mgr.socketPath(socketId))
  }

  fun forgetRelayWinners() {
    existingManager()?.forgetRelayWinners()
  }

  fun forgetNodeRelayWinner(nodeId: String) {
    existingManager()?.forgetNodeRelayWinner(nodeId)
  }

  fun forgetDirectAddrs(nodeId: String) {
    existingManager()?.forgetDirectAddrs(nodeId)
  }

  fun clearDirectAddrs() {
    existingManager()?.clearDirectAddrs()
  }

  fun stats(): Map<String, Any>? {
    val stats = existingManager()?.stats() ?: return null
    val batcher = pipeline.stats()
    return mapOf(
      "activeSockets" to stats.activeSockets.toDouble(),
      "pendingOpens" to stats.pendingOpens.toDouble(),
      "totalOpened" to stats.totalOpened.toDouble(),
      "totalClosed" to stats.totalClosed.toDouble(),
      "totalTextFramesIn" to stats.totalTextFramesIn.toDouble(),
      "totalBinaryFramesIn" to stats.totalBinaryFramesIn.toDouble(),
      "totalFramesOut" to stats.totalFramesOut.toDouble(),
      "listenerFailures" to stats.listenerFailures.toDouble(),
      "panicsCaught" to stats.panicsCaught.toDouble(),
      "directHintCache" to stats.directHintCache,
      "hintStoreUnowned" to !stats.directHintCache,
      "runtimeStarted" to stats.runtimeStarted,
      "shutdown" to stats.shutdown,
      "batcherFramesIn" to (batcher["framesIn"] ?: 0.0),
      "batcherBatchesOut" to (batcher["batchesOut"] ?: 0.0),
      "fleetFramesSuppressed" to (batcher["fleetFramesSuppressed"] ?: 0.0),
    )
  }

  /** Releases the manager outside [lock] so terminal [onClose] callbacks complete before [pipeline.destroy]. */
  fun destroy() {
    val mgr = synchronized(lock) {
      destroyed = true
      manager.also { manager = null }
    }
    mgr?.shutdown()
    pipeline.destroy()
  }

  private fun handleOpen(socketId: String, generation: ULong, path: PenPathKind) {
    ingress.opened(socketId)
    emit(
      "onPenSocketOpen",
      mapOf(
        "socketId" to socketId,
        "generation" to generation.toDouble(),
        "path" to pathString(path),
      ),
    )
  }

  private fun handleTextFrame(socketId: String, generation: ULong, text: String) {
    val decision = ingress.route(socketId, text)
    val reply = decision.reply
    if (reply != null) {
      try {
        existingManager()?.sendText(socketId, reply)
      } catch (_: Throwable) {
        ingress.closed(socketId)
      }
    }
    if (decision.deliverToJs) {
      pipeline.enqueueText(socketId, generation, text)
    }
  }

  private fun handleBinaryFrame(socketId: String, generation: ULong, data: ByteArray) {
    pipeline.flushSocket(socketId, generation)
    val b64 = Base64.encodeToString(data, Base64.NO_WRAP)
    emit(
      "onPenSocketBinary",
      mapOf(
        "socketId" to socketId,
        "generation" to generation.toDouble(),
        "dataBase64" to b64,
      ),
    )
  }

  private fun handleClose(event: PenCloseEvent) {
    ingress.closed(event.socketId)
    val body = mutableMapOf<String, Any?>(
      "socketId" to event.socketId,
      "generation" to event.generation.toDouble(),
      "code" to event.code.toInt(),
      "reason" to event.reason,
      "clean" to event.clean,
    )
    event.refusalReason?.let { body["refusalReason"] = it }
    event.error?.let { body["error"] = it }
    pipeline.finishSocket(event.socketId, event.generation) {
      emit("onPenSocketClose", body)
    }
  }

  companion object {
    private fun pathString(path: PenPathKind): String = when (path) {
      PenPathKind.DIRECT -> "direct"
      PenPathKind.RELAY -> "relay"
      PenPathKind.UNKNOWN -> "unknown"
    }
  }
}
