import ExpoModulesCore
#if canImport(GoatPenNative)
import GoatPenNative
#endif

/// Forwards bridge callbacks (any thread) to the module's JS events.
private final class EventSink: @unchecked Sendable {
  weak var module: GoatPenRsModule?

  func send(_ name: String, _ body: [String: Any]) {
    module?.sendEvent(name, body)
  }
}

/// Expo entrypoint of the Rust client core (PRD Part 12). One engine per attached Pen socket
/// (`GoatClientCoreSockets`), fed by the socket's reader thread through GoatPen's `NativeFrameIngress`; every
/// `onTransportActivity` event names the socket it counts, so JS touches only that socket's watchdog and lease. Not
/// linked yet (no expo-module.config.json): the slice that builds the Rust library into the app adds it.
public final class GoatPenRsModule: Module {
  private var sockets: GoatClientCoreSockets?
  private let events = EventSink()

  public func definition() -> ModuleDefinition {
    Name("GoatPenRs")
    Events("onTransportActivity", "onCoreError")

    OnCreate {
      self.events.module = self
      let events = self.events
      self.sockets = GoatClientCoreSockets(
        onActivity: { socketId, activity in
          events.send("onTransportActivity", [
            "socketId": socketId,
            "sequence": Double(activity.sequence),
            "frames": Double(activity.frames),
            "bytes": Double(activity.bytes),
          ])
        },
        onError: { socketId, error in
          events.send("onCoreError", ["socketId": socketId, "message": String(describing: error)])
        }
      )
    }

    OnDestroy {
      self.sockets?.detachAll()
      self.sockets = nil
    }

    // Each call takes one lock and one short engine call; none waits on I/O.
    Function("attachSocket") { (socketId: String) throws -> Bool in
      try self.sockets?.attach(socketId: socketId) ?? false
    }

    Function("detachSocket") { (socketId: String) -> Bool in
      self.sockets?.detach(socketId: socketId) ?? false
    }

    Function("routeSubscription") { (socketId: String, subId: String, scope: [String: Any]) throws -> Bool in
      guard let scope = GoatClientCoreSockets.scope(from: scope) else {
        throw NSError(domain: "GoatPenRs", code: 1, userInfo: [NSLocalizedDescriptionKey: "invalid scope"])
      }
      return try self.sockets?.route(socketId: socketId, subId: subId, scope: scope) ?? false
    }

    Function("unrouteSubscription") { (socketId: String, subId: String) throws -> Bool in
      try self.sockets?.unroute(socketId: socketId, subId: subId) ?? false
    }

    Function("stats") { (socketId: String) -> [String: Double]? in
      guard let stats = try? self.sockets?.engine(socketId: socketId)?.stats() else { return nil }
      return [
        "revision": Double(stats.revision),
        "pendingChanges": Double(stats.pendingChanges),
        "scopes": Double(stats.scopes),
        "routes": Double(stats.routes),
        "jsItems": Double(stats.jsItems),
        "rawConsumed": Double(stats.rawConsumed),
        "rawRejected": Double(stats.rawRejected),
        "activityListeners": Double(stats.activityListeners),
        "listenerFailures": Double(stats.listenerFailures),
      ]
    }
  }
}

