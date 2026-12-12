package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.ClientCoreEngine
import expo.modules.goatpenrs.core.defaultEngineConfig
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition

/**
 * Expo entrypoint of the Rust client core (P12-8 scaffold). Not linked yet: the module folder has no
 * expo-module.config.json until P12-9 builds the Rust library into the app and wires the native feed, which becomes
 * the engine's one change listener. Until then this module takes only the transport heartbeat; text deltas never
 * reach JavaScript.
 */
class GoatPenRsModule : Module() {
  private var bridge: GoatClientCoreBridge? = null

  override fun definition() = ModuleDefinition {
    Name("GoatPenRs")
    Events("onTransportActivity", "onCoreError")

    OnCreate {
      try {
        val created = GoatClientCoreBridge(
          engine = ClientCoreEngine(defaultEngineConfig()),
          onBatch = null,
          onActivity = { activity ->
            sendEvent(
              "onTransportActivity",
              mapOf(
                "sequence" to activity.sequence.toDouble(),
                "frames" to activity.frames.toDouble(),
                "bytes" to activity.bytes.toDouble(),
              ),
            )
          },
          onError = { error -> sendEvent("onCoreError", mapOf("message" to error.toString())) },
        )
        created.start()
        bridge = created
      } catch (error: Throwable) {
        sendEvent("onCoreError", mapOf("message" to error.toString()))
      }
    }

    OnDestroy {
      bridge?.let { current ->
        // close() waits for the worker, so no drain runs when the engine is freed.
        current.close()
        current.engine.close()
      }
      bridge = null
    }

    Function("stats") {
      val stats = bridge?.engine?.stats() ?: return@Function null
      mapOf(
        "revision" to stats.revision.toDouble(),
        "pendingChanges" to stats.pendingChanges.toDouble(),
        "scopes" to stats.scopes.toDouble(),
        "activityListeners" to stats.activityListeners.toDouble(),
        "listenerFailures" to stats.listenerFailures.toDouble(),
      )
    }
  }
}
