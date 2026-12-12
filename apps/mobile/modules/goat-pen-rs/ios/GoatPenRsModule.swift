import ExpoModulesCore

/// Expo entrypoint of the Rust client core (P12-8 scaffold). Not linked yet: the module folder has no
/// expo-module.config.json until P12-9 builds the Rust library into the app and wires the native feed.
/// JavaScript receives only the coalesced transport heartbeat; text deltas stay native.
public final class GoatPenRsModule: Module {
  private var bridge: GoatClientCoreBridge?

  public func definition() -> ModuleDefinition {
    Name("GoatPenRs")
    Events("onTransportActivity", "onCoreError")

    OnCreate {
      do {
        let engine = try ClientCoreEngine(config: defaultEngineConfig())
        let bridge = GoatClientCoreBridge(
          engine: engine,
          onBatch: { _ in },  // P12-9: the native thread feed applies batches here.
          onActivity: { [weak self] activity in
            self?.sendEvent("onTransportActivity", [
              "sequence": activity.sequence,
              "frames": activity.frames,
              "bytes": activity.bytes,
            ])
          },
          onError: { [weak self] error in
            self?.sendEvent("onCoreError", ["message": String(describing: error)])
          }
        )
        try bridge.start()
        self.bridge = bridge
      } catch {
        self.sendEvent("onCoreError", ["message": String(describing: error)])
      }
    }

    OnDestroy {
      bridge?.close()
      bridge = nil
    }

    Function("stats") { () -> [String: UInt64]? in
      guard let stats = try? self.bridge?.engine.stats() else { return nil }
      return [
        "revision": stats.revision,
        "pendingChanges": stats.pendingChanges,
        "scopes": stats.scopes,
        "listeners": stats.listeners,
        "listenerFailures": stats.listenerFailures,
      ]
    }
  }
}
