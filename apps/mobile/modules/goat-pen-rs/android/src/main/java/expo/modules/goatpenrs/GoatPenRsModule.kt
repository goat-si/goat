package expo.modules.goatpenrs

import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

/**
 * Expo entrypoint of the Rust client core (PRD Part 12). One engine per attached Pen socket ([GoatClientCoreSockets]),
 * fed by the socket's reader thread through GoatPen's NativeFrameIngress; every onTransportActivity event names the
 * socket it counts, so JS touches only that socket's watchdog and lease. Not linked yet (no expo-module.config.json):
 * the slice that builds the Rust library into the app adds it, with this module's Gradle dependency on goat-pen.
 */
class GoatPenRsModule : Module() {
  private var sockets: GoatClientCoreSockets? = null

  override fun definition() = ModuleDefinition {
    Name("GoatPenRs")
    Events("onTransportActivity", "onCoreError")

    OnCreate {
      sockets = GoatClientCoreSockets(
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
      )
    }

    OnDestroy {
      sockets?.detachAll()
      sockets = null
    }

    // Each call takes one map lookup and one short engine call; none waits on I/O or another thread.
    Function("attachSocket") { socketId: String ->
      sockets?.attach(socketId) ?: false
    }

    Function("detachSocket") { socketId: String ->
      sockets?.detach(socketId) ?: false
    }

    Function("routeSubscription") { socketId: String, subId: String, scope: Map<String, Any?> ->
      val parsed = GoatClientCoreSockets.scope(scope) ?: throw IllegalArgumentException("invalid scope")
      sockets?.route(socketId, subId, parsed) ?: false
    }

    Function("unrouteSubscription") { socketId: String, subId: String ->
      sockets?.unroute(socketId, subId) ?: false
    }

    Function("stats") { socketId: String ->
      val stats = sockets?.engine(socketId)?.stats() ?: return@Function null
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

