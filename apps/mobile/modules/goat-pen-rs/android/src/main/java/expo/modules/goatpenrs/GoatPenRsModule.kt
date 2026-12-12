package expo.modules.goatpenrs

import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

/**
 * Expo entrypoint of the Rust client core (PRD Part 12). One engine per attached Pen socket ([GoatClientCoreSockets]),
 * fed by the socket's reader thread through GoatPen's NativeFrameIngress; every onTransportActivity event names the
 * socket it counts, so JS touches only that socket's watchdog and lease. Linked only into builds whose Rust artifacts
 * match the sources (plugins/withGoatPenRs.cjs).
 */
class GoatPenRsModule : Module() {
  /**
   * Built on the first attachSocket: a launch that never attaches (mobile.clientCore = "rn") never loads the Rust
   * library (the default EngineConfig argument alone would load it through JNA). Guarded by this module's monitor.
   */
  private var sockets: GoatClientCoreSockets? = null
  private var destroyed = false

  @Synchronized
  private fun existingSockets(): GoatClientCoreSockets? = sockets

  @Synchronized
  private fun socketsForAttach(): GoatClientCoreSockets? {
    if (destroyed) return null
    sockets?.let { return it }
    return GoatClientCoreSockets(
      onActivity = { socketId, activity ->
        sendEvent(
          "onTransportActivity",
          mapOf(
            "socketId" to socketId,
            "sequence" to activity.sequence.toDouble(),
            "frames" to activity.frames.toDouble(),
            "bytes" to activity.bytes.toDouble(),
          ),
        )
      },
      onError = { socketId, error ->
        sendEvent("onCoreError", mapOf("socketId" to socketId, "message" to error.toString()))
      },
    ).also { sockets = it }
  }

  @Synchronized
  private fun takeForDestroy(): GoatClientCoreSockets? {
    destroyed = true
    return sockets.also { sockets = null }
  }

  override fun definition() = ModuleDefinition {
    Name("GoatPenRs")
    Events("onTransportActivity", "onCoreError")

    OnDestroy {
      takeForDestroy()?.detachAll()
    }

    // Each call takes one map lookup and one short engine call; none waits on I/O or another thread.
    Function("attachSocket") { socketId: String ->
      socketsForAttach()?.attach(socketId) ?: false
    }

    Function("detachSocket") { socketId: String ->
      existingSockets()?.detach(socketId) ?: false
    }

    Function("routeSubscription") { socketId: String, subId: String, scope: Map<String, Any?> ->
      val parsed = GoatClientCoreSockets.scope(scope) ?: throw IllegalArgumentException("invalid scope")
      existingSockets()?.route(socketId, subId, parsed) ?: false
    }

    Function("unrouteSubscription") { socketId: String, subId: String ->
      existingSockets()?.unroute(socketId, subId) ?: false
    }

    Function("stats") { socketId: String ->
      val stats = existingSockets()?.engine(socketId)?.stats() ?: return@Function null
      mapOf(
        "revision" to stats.revision.toDouble(),
        "pendingChanges" to stats.pendingChanges.toDouble(),
        "scopes" to stats.scopes.toDouble(),
        "routes" to stats.routes.toDouble(),
        "jsItems" to stats.jsItems.toDouble(),
        "rawConsumed" to stats.rawConsumed.toDouble(),
        "rawRejected" to stats.rawRejected.toDouble(),
        "activityListeners" to stats.activityListeners.toDouble(),
        "listenerFailures" to stats.listenerFailures.toDouble(),
      )
    }
  }
}

