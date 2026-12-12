import ExpoModulesCore

/// Forwards bridge callbacks (any thread) to the module's JS events.
private final class EventSink: @unchecked Sendable {
  weak var module: GoatPenRsModule?

  func send(_ name: String, _ body: [String: Any]) {
    module?.sendEvent(name, body)
  }
}

/// Expo entrypoint of the Rust client core (P12-8 scaffold). Not linked yet: the module folder has no
/// expo-module.config.json until P12-9 builds the Rust library into the app and wires the native feed, which becomes
/// the engine's one change listener. Until then this module takes only the transport heartbeat; text deltas never
/// reach JavaScript.
public final class GoatPenRsModule: Module {
  private var bridge: GoatClientCoreBridge?
  private let events = EventSink()

  public func definition() -> ModuleDefinition {
    Name("GoatPenRs")
    Events("onTransportActivity", "onCoreError")

    OnCreate {
      self.events.module = self
      let events = self.events
      do {
        let bridge = GoatClientCoreBridge(
          engine: try ClientCoreEngine(config: defaultEngineConfig()),
          onBatch: nil,
          onActivity: { activity in
            events.send("onTransportActivity", [
              "sequence": Double(activity.sequence),
              "frames": Double(activity.frames),
              "bytes": Double(activity.bytes),
            ])
          },
          onError: { error in events.send("onCoreError", ["message": String(describing: error)]) }
        )
        try bridge.start()
        self.bridge = bridge
      } catch {
        events.send("onCoreError", ["message": String(describing: error)])
      }
    }

    OnDestroy {
      self.bridge?.close()
      self.bridge = nil
    }

    Function("stats") { () -> [String: Double]? in
      guard let stats = try? self.bridge?.engine.stats() else { return nil }
      return [
        "revision": Double(stats.revision),
        "pendingChanges": Double(stats.pendingChanges),
        "scopes": Double(stats.scopes),
        "activityListeners": Double(stats.activityListeners),
        "listenerFailures": Double(stats.listenerFailures),
      ]
    }
  }
}
