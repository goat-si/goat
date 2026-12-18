#if !SWIFT_PACKAGE || canImport(GoatClientCore)
#if canImport(GoatClientCore)
import GoatClientCore
#endif
import Foundation
#if canImport(GoatNativeControls)
import GoatNativeControls
#elseif canImport(GoatPlatformCore)
import GoatPlatformCore
#endif

/// One Rust client core per open Pen socket (PRD Part 12 P12-9), fed by the socket's reader thread through
/// `NativeFrameIngress` (modules/goat-native-controls). Sockets never share an engine, a heartbeat or a route: every heartbeat
/// carries the socket id it counts, so a streaming socket never keeps another socket's silence watchdog alive.
///
/// An unattached socket delivers every frame to JavaScript.
/// The smoke test compiles this with the generated bindings and no Expo import.
public final class GoatClientCoreSockets: NativeFrameSink, @unchecked Sendable {
  public typealias ActivityHandler = @Sendable (_ socketId: String, _ activity: TransportActivity) -> Void
  public typealias ErrorHandler = @Sendable (_ socketId: String, _ error: Error) -> Void

  private struct Attached {
    let engine: ClientCoreEngine
    let bridge: GoatClientCoreBridge
  }

  private let config: EngineConfig
  private let ingress: NativeFrameIngress
  private let onActivity: ActivityHandler
  private let onError: ErrorHandler
  private let lock = NSLock()
  private var sockets: [String: Attached] = [:]

  public init(
    config: EngineConfig = defaultEngineConfig(),
    ingress: NativeFrameIngress = .shared,
    onActivity: @escaping ActivityHandler,
    onError: @escaping ErrorHandler
  ) {
    self.config = config
    self.ingress = ingress
    self.onActivity = onActivity
    self.onError = onError
  }

  /// Builds the socket's engine and takes its frames from the next one on. `onBatch` is the engine's one change drainer
  /// (the native feed); nil takes only the heartbeat. False when the socket is already attached or another sink holds it.
  @discardableResult
  public func attach(socketId: String, onBatch: (@Sendable (ChangeBatch) -> Void)? = nil) throws -> Bool {
    if engine(socketId: socketId) != nil { return false }
    let engine = try ClientCoreEngine(config: config)
    let onActivity = self.onActivity
    let onError = self.onError
    let bridge = GoatClientCoreBridge(
      engine: engine,
      queue: DispatchQueue(label: "goat.client-core.\(socketId)", qos: .userInitiated),
      onBatch: onBatch,
      onActivity: { activity in onActivity(socketId, activity) },
      onError: { error in onError(socketId, error) }
    )
    try bridge.start()
    lock.lock()
    let taken = sockets[socketId] != nil
    if !taken { sockets[socketId] = Attached(engine: engine, bridge: bridge) }
    lock.unlock()
    if taken || !ingress.register(socketId: socketId, sink: self) {
      if !taken { _ = remove(socketId) }
      bridge.close()
      return false
    }
    return true
  }

  /// The socket's engine, while attached.
  public func engine(socketId: String) -> ClientCoreEngine? {
    lock.lock()
    defer { lock.unlock() }
    return sockets[socketId]?.engine
  }

  /// Routes subscription `subId` of the socket to `scope` (route before sending the subscribe frame). False when the
  /// socket is not attached or the route was already there.
  public func route(socketId: String, subId: String, scope: StreamScope) throws -> Bool {
    guard let engine = engine(socketId: socketId) else { return false }
    return try engine.routeSubscription(subId: subId, scope: scope)
  }

  /// Stops routing `subId` of the socket.
  public func unroute(socketId: String, subId: String) throws -> Bool {
    guard let engine = engine(socketId: socketId) else { return false }
    return try engine.unrouteSubscription(subId: subId)
  }

  /// Stops taking the socket's frames, then on the bridge queue hands the heartbeat tail and every queued change to
  /// their handlers and releases the engine. False when it was not attached.
  @discardableResult
  public func detach(socketId: String) -> Bool {
    guard let attached = remove(socketId) else { return false }
    ingress.unregister(socketId: socketId)
    attached.bridge.finish()
    return true
  }

  /// Detaches every socket (module teardown).
  public func detachAll() {
    lock.lock()
    let ids = Array(sockets.keys)
    lock.unlock()
    for id in ids { detach(socketId: id) }
  }

  /// Memory pressure: every attached socket's engine gives back its spare memory (`ClientCoreEngine.trimMemory`).
  /// Call it off the main thread. Returns how many engines were trimmed.
  @discardableResult
  public func trimMemory() -> Int {
    lock.lock()
    let bridges = sockets.values.map(\.bridge)
    lock.unlock()
    return bridges.reduce(0) { trimmed, bridge in trimmed + (bridge.trimMemory() == nil ? 0 : 1) }
  }

  private func remove(_ socketId: String) -> Attached? {
    lock.lock()
    defer { lock.unlock() }
    return sockets.removeValue(forKey: socketId)
  }

  // MARK: NativeFrameSink (the socket's reader thread)

  public func ingest(socketId: String, text: String) -> NativeFrameDecision {
    guard let engine = engine(socketId: socketId) else { return .passthrough }
    do {
      let decision = try engine.classifyAndIngestRaw(rawUtf8: text)
      return NativeFrameDecision(deliverToJS: decision.action != .consumed, reply: decision.resyncNeeded?.frame)
    } catch {
      // The engine is gone (a panic poisoned it): this frame and every later one go to JavaScript. A socket detached or
      // attached again while this call ran is not this engine's failure.
      if self.engine(socketId: socketId) === engine {
        onError(socketId, error)
        detach(socketId: socketId)
      }
      return .passthrough
    }
  }

  public func socketClosed(socketId: String) {
    detach(socketId: socketId)
  }

  /// A scope from JavaScript: `{ accountGeneration, environmentId, machineId?, threadId }` for a thread or
  /// `{ accountGeneration, environmentId, machineId?, botId }` for a GOAT Bot conversation; nil when malformed.
  public static func scope(from value: [String: Any]) -> StreamScope? {
    guard let generation = value["accountGeneration"] as? NSNumber,
      generation.doubleValue >= 0, generation.doubleValue == generation.doubleValue.rounded(),
      generation.doubleValue <= 9_007_199_254_740_991,
      let environmentId = value["environmentId"] as? String, !environmentId.isEmpty
    else { return nil }
    let machineId = value["machineId"] as? String
    if let threadId = value["threadId"] as? String, !threadId.isEmpty, value["botId"] == nil {
      return .thread(key: ThreadKey(
        accountGeneration: generation.uint64Value, environmentId: environmentId, machineId: machineId, threadId: threadId))
    }
    if let botId = value["botId"] as? String, !botId.isEmpty, value["threadId"] == nil {
      return .goatBot(
        accountGeneration: generation.uint64Value, environmentId: environmentId, machineId: machineId, botId: botId)
    }
    return nil
  }
}
#endif
