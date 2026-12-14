import ExpoModulesCore
import Foundation
#if canImport(GoatPenNative)
import GoatPenNative
#endif
#if canImport(GoatThreadFeedNative)
import GoatThreadFeedNative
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
/// `onTransportActivity` event names the socket it counts, so JS touches only that socket's watchdog and lease. Linked
/// only into builds whose Rust artifacts match the sources (plugins/withGoatPenRs.cjs).
public final class GoatPenRsModule: Module {
  private let events = EventSink()
  private let lock = NSLock()
  /// Built on the first attachSocket: a launch that never attaches runs no Rust code.
  /// Guarded by lock.
  private var sockets: GoatClientCoreSockets?
  private var destroyed = false

  private func existingSockets() -> GoatClientCoreSockets? {
    lock.lock()
    defer { lock.unlock() }
    return sockets
  }

  /// Attaches under the module lock, so an attach either finishes before OnDestroy takes the table (which then detaches
  /// it) or sees the module destroyed and attaches nothing.
  private func attach(socketId: String) throws -> Bool {
    lock.lock()
    defer { lock.unlock() }
    if destroyed { return false }
    if let sockets { return try sockets.attach(socketId: socketId) }
    let events = self.events
    let created = GoatClientCoreSockets(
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
    sockets = created
    return try created.attach(socketId: socketId)
  }

  public func definition() -> ModuleDefinition {
    Name("GoatPenRs")
    Events("onTransportActivity", "onCoreError")

    OnCreate {
      self.events.module = self
      FeedReducerRegistry.shared.register(GoatFeedReducerBridge.make)
    }

    OnDestroy {
      self.lock.lock()
      self.destroyed = true
      let sockets = self.sockets
      self.sockets = nil
      self.lock.unlock()
      sockets?.detachAll()
    }

    // Direct WebSocket codec only. The Go Pen reader cannot deliver raw Z1 messages.
    Function("offerClientWsZstd") { (reqId: String) -> String in
      clientWsZstdOffer(reqId: reqId)
    }

    Function("decodeClientWsZstd") { (bytes: Data, mode: String) throws -> String in
      try decodeClientWsZstd(bytes: bytes, mode: mode)
    }

    // Each call takes one lock and one short engine call; none waits on I/O.
    Function("attachSocket") { (socketId: String) throws -> Bool in
      try self.attach(socketId: socketId)
    }

    Function("detachSocket") { (socketId: String) -> Bool in
      self.existingSockets()?.detach(socketId: socketId) ?? false
    }

    Function("routeSubscription") { (socketId: String, subId: String, scope: [String: Any]) throws -> Bool in
      guard let scope = GoatClientCoreSockets.scope(from: scope) else {
        throw NSError(domain: "GoatPenRs", code: 1, userInfo: [NSLocalizedDescriptionKey: "invalid scope"])
      }
      return try self.existingSockets()?.route(socketId: socketId, subId: subId, scope: scope) ?? false
    }

    Function("unrouteSubscription") { (socketId: String, subId: String) throws -> Bool in
      try self.existingSockets()?.unroute(socketId: socketId, subId: subId) ?? false
    }

    Function("stats") { (socketId: String) -> [String: Double]? in
      guard let stats = try? self.existingSockets()?.engine(socketId: socketId)?.stats() else { return nil }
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

