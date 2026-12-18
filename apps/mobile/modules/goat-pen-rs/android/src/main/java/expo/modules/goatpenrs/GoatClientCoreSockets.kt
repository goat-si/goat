package expo.modules.goatpenrs

import expo.modules.goatnativecontrols.NativeFrameDecision
import expo.modules.goatnativecontrols.NativeFrameIngress
import expo.modules.goatnativecontrols.NativeFrameSink
import expo.modules.goatpenrs.core.ChangeBatch
import expo.modules.goatpenrs.core.ClientCoreEngine
import expo.modules.goatpenrs.core.EngineConfig
import expo.modules.goatpenrs.core.RawIngestAction
import expo.modules.goatpenrs.core.StreamScope
import expo.modules.goatpenrs.core.ThreadKey
import expo.modules.goatpenrs.core.TransportActivity
import expo.modules.goatpenrs.core.defaultEngineConfig
import java.util.concurrent.ConcurrentHashMap

/**
 * One Rust client core per open Pen socket (PRD Part 12 P12-9), fed by the socket's reader thread through
 * [NativeFrameIngress] (modules/goat-native-controls). Sockets never share an engine, a heartbeat or a route: every heartbeat carries
 * the socket id it counts, so a streaming socket never keeps another socket's silence watchdog alive.
 *
 * An unattached socket delivers every frame to JavaScript. iOS twin: ios/GoatClientCoreSockets.swift.
 */
class GoatClientCoreSockets(
  private val config: EngineConfig = defaultEngineConfig(),
  private val ingress: NativeFrameIngress = NativeFrameIngress.shared,
  private val onActivity: (socketId: String, activity: TransportActivity) -> Unit,
  private val onError: (socketId: String, error: Throwable) -> Unit,
) : NativeFrameSink {
  private class Attached(val engine: ClientCoreEngine, val bridge: GoatClientCoreBridge)

  private val sockets = ConcurrentHashMap<String, Attached>()

  /**
   * Builds the socket's engine and takes its frames from the next one on. [onBatch] is the engine's one change drainer
   * (the native feed); null takes only the heartbeat, and then the engine takes no frame. False when the socket is
   * already attached or another sink holds it.
   */
  fun attach(socketId: String, onBatch: ((ChangeBatch) -> Unit)? = null): Boolean {
    if (sockets.containsKey(socketId)) return false
    val engine = ClientCoreEngine(config)
    val bridge = GoatClientCoreBridge(
      engine = engine,
      onBatch = onBatch,
      onActivity = { activity -> onActivity(socketId, activity) },
      onError = { error -> onError(socketId, error) },
    )
    try {
      bridge.start()
    } catch (error: Throwable) {
      engine.close()
      throw error
    }
    val attached = Attached(engine, bridge)
    if (sockets.putIfAbsent(socketId, attached) != null) {
      bridge.close()
      engine.close()
      return false
    }
    if (!ingress.register(socketId, this)) {
      sockets.remove(socketId, attached)
      bridge.close()
      engine.close()
      return false
    }
    return true
  }

  /** The socket's engine, while attached. */
  fun engine(socketId: String): ClientCoreEngine? = sockets[socketId]?.engine

  /** Routes subscription [subId] of the socket to [scope] (route before sending the subscribe frame). */
  fun route(socketId: String, subId: String, scope: StreamScope): Boolean =
    engine(socketId)?.routeSubscription(subId, scope) ?: false

  /** Stops routing [subId] of the socket. */
  fun unroute(socketId: String, subId: String): Boolean = engine(socketId)?.unrouteSubscription(subId) ?: false

  /**
   * Stops taking the socket's frames, then on the bridge worker hands the heartbeat tail and every queued change to
   * their handlers and closes the bridge. The engine is never closed here: UniFFI's cleaner frees it once the last
   * reference is gone (an ingest still running on the reader keeps it), so no call runs on a freed engine.
   */
  fun detach(socketId: String): Boolean {
    val attached = sockets.remove(socketId) ?: return false
    ingress.unregister(socketId)
    attached.bridge.finish()
    return true
  }

  /** Detaches every socket (module teardown). */
  fun detachAll() {
    for (socketId in sockets.keys.toList()) detach(socketId)
  }

  /**
   * Memory pressure: every attached socket's engine gives back its spare memory ([ClientCoreEngine.trimMemory]). Call it
   * off the main thread. Returns how many engines were trimmed.
   */
  fun trimMemory(): Int {
    var trimmed = 0
    for ((id, attached) in sockets.entries) {
      try {
        attached.engine.trimMemory()
        trimmed++
      } catch (error: Exception) {
        onError(id, error)
      }
    }
    return trimmed
  }

  // NativeFrameSink (the socket's reader thread)

  override fun ingest(socketId: String, text: String): NativeFrameDecision {
    val attached = sockets[socketId] ?: return NativeFrameDecision.PASSTHROUGH
    return try {
      val decision = attached.engine.classifyAndIngestRaw(text)
      NativeFrameDecision(
        deliverToJs = decision.action != RawIngestAction.CONSUMED,
        reply = decision.resyncNeeded?.frame,
      )
    } catch (error: Throwable) {
      // The engine is gone (a panic poisoned it): this frame and every later one go to JavaScript. A socket detached
      // while this call ran is not an error.
      if (sockets[socketId] === attached) {
        onError(socketId, error)
        detach(socketId)
      }
      NativeFrameDecision.PASSTHROUGH
    }
  }

  override fun socketClosed(socketId: String) {
    detach(socketId)
  }

  companion object {
    private const val MAX_SAFE_INTEGER = 9_007_199_254_740_991.0

    /**
     * A scope from JavaScript: { accountGeneration, environmentId, machineId?, threadId } for a thread or
     * { accountGeneration, environmentId, machineId?, botId } for a GOAT Bot conversation; null when malformed.
     */
    fun scope(value: Map<String, Any?>): StreamScope? {
      val generation = (value["accountGeneration"] as? Number)?.toDouble() ?: return null
      if (generation < 0 || generation != Math.rint(generation) || generation > MAX_SAFE_INTEGER) return null
      val environmentId = (value["environmentId"] as? String)?.takeIf { it.isNotEmpty() } ?: return null
      val machineId = value["machineId"] as? String
      val threadId = (value["threadId"] as? String)?.takeIf { it.isNotEmpty() }
      val botId = (value["botId"] as? String)?.takeIf { it.isNotEmpty() }
      return when {
        threadId != null && value["botId"] == null ->
          StreamScope.Thread(ThreadKey(generation.toLong().toULong(), environmentId, machineId, threadId))
        botId != null && value["threadId"] == null ->
          StreamScope.GoatBot(generation.toLong().toULong(), environmentId, machineId, botId)
        else -> null
      }
    }
  }
}

