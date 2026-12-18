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

/// Bridge between Expo's `GoatPenRsModule` and Rust's sync-only `PenTransportManager` (Stage 4).
///
/// Lazy by design: the `PenTransportManager` (and its internal 2-thread Tokio runtime) is created
/// only on the first `openSocket` call, so a Go recovery launch never starts the Rust transport.
/// Inbound text frames pass through `NativeFrameIngress.shared` (`GoatClientCoreSockets`) so Rust
/// Pen sockets get the exact same native ClientCore zero-copy fast path as Go Pen sockets.
public final class GoatPenTransportBridge: @unchecked Sendable {
  public typealias EventHandler = @Sendable (_ name: String, _ body: [String: Any]) -> Void

  private final class ListenerAdapter: PenSocketListener, @unchecked Sendable {
    weak var bridge: GoatPenTransportBridge?

    init(bridge: GoatPenTransportBridge) {
      self.bridge = bridge
    }

    func onOpen(socketId: String, generation: UInt64, path: PenPathKind) throws {
      guard let bridge else {
        throw PenListenerError.Failed(reason: "transport bridge deallocated")
      }
      bridge.handleOpen(socketId: socketId, generation: generation, path: path)
    }

    func onTextFrame(socketId: String, generation: UInt64, text: String) throws {
      guard let bridge else {
        throw PenListenerError.Failed(reason: "transport bridge deallocated")
      }
      bridge.handleTextFrame(socketId: socketId, generation: generation, text: text)
    }

    func onBinaryFrame(socketId: String, generation: UInt64, data: Data) throws {
      guard let bridge else {
        throw PenListenerError.Failed(reason: "transport bridge deallocated")
      }
      bridge.handleBinaryFrame(socketId: socketId, generation: generation, data: data)
    }

    func onClose(event: PenCloseEvent) throws {
      guard let bridge else { return }
      bridge.handleClose(event: event)
    }
  }

  private let lock = NSLock()
  private let ingress: NativeFrameIngress
  private let emit: EventHandler
  private let config: PenTransportConfig
  private let pipeline: GoatPenFramePipeline
  private var manager: PenTransportManager?
  private var destroyed = false

  public init(
    config: PenTransportConfig = defaultPenTransportConfig(),
    ingress: NativeFrameIngress = .shared,
    emit: @escaping EventHandler
  ) {
    self.config = config
    self.ingress = ingress
    self.emit = emit
    self.pipeline = GoatPenFramePipeline(emitBatch: { socketId, generation, frames in
      emit("onPenSocketMessages", [
        "socketId": socketId,
        "generation": Double(generation),
        "frames": frames,
      ])
    })
  }

  private func ensureManager() throws -> PenTransportManager {
    lock.lock()
    defer { lock.unlock() }
    if destroyed {
      throw PenTransportError.ShutDown
    }
    if let manager { return manager }
    let created: PenTransportManager
    if let provider = PenDirectHintOwnership.shared.rustProvider as? GoatPenRustHintProvider {
      created = try PenTransportManager.newWithDirectHintCache(config: config, cache: provider.cache)
    } else {
      created = try PenTransportManager(config: config)
    }
    manager = created
    return created
  }

  private func existingManager() -> PenTransportManager? {
    lock.lock()
    defer { lock.unlock() }
    return manager
  }

  public func openSocket(options: PenOpenOptions) throws {
    let mgr = try ensureManager()
    let listener = ListenerAdapter(bridge: self)
    try mgr.openSocket(options: options, listener: listener)
  }

  public func cancelOpen(socketId: String, generation: UInt64) throws -> Bool {
    guard let mgr = existingManager() else { return false }
    return try mgr.cancelOpen(socketId: socketId, generation: generation)
  }

  public func sendText(socketId: String, text: String) throws {
    guard let mgr = existingManager() else {
      throw PenTransportError.SocketNotFound(socketId: socketId)
    }
    try mgr.sendText(socketId: socketId, text: text)
  }

  public func sendBinary(socketId: String, data: Data) throws {
    guard let mgr = existingManager() else {
      throw PenTransportError.SocketNotFound(socketId: socketId)
    }
    try mgr.sendBinary(socketId: socketId, data: data)
  }

  public func offerSchemaBinary(socketId: String, reqId: String) throws {
    guard let mgr = existingManager() else {
      throw PenTransportError.SocketNotFound(socketId: socketId)
    }
    try mgr.offerSchemaBinary(socketId: socketId, reqId: reqId)
  }

  public func sendSchemaBinary(socketId: String, text: String) throws {
    guard let mgr = existingManager() else {
      throw PenTransportError.SocketNotFound(socketId: socketId)
    }
    try mgr.sendSchemaBinary(socketId: socketId, text: text)
  }

  public func offerClientWsZstd(socketId: String, reqId: String, includeSchemaBinary: Bool) throws {
    guard let mgr = existingManager() else {
      throw PenTransportError.SocketNotFound(socketId: socketId)
    }
    try mgr.offerClientWsZstd(socketId: socketId, reqId: reqId, includeSchemaBinary: includeSchemaBinary)
  }

  public func closeSocket(socketId: String, code: UInt16, reason: String) throws -> Bool {
    guard let mgr = existingManager() else { return false }
    return try mgr.closeSocket(socketId: socketId, code: code, reason: reason)
  }

  public func socketPath(socketId: String) -> String {
    guard let mgr = existingManager() else { return "unknown" }
    return Self.pathString(mgr.socketPath(socketId: socketId))
  }

  public func forgetRelayWinners() {
    existingManager()?.forgetRelayWinners()
  }

  /// The sockets and thread on screen: everything else is batched on the longer offscreen window.
  public func setActiveScope(socketIds: [String], threadId: String?) {
    pipeline.setActiveScope(socketIds: socketIds, threadId: threadId)
  }

  public func clearActiveScope() {
    pipeline.clearActiveScope()
  }

  public func forgetNodeRelayWinner(nodeId: String) {
    existingManager()?.forgetNodeRelayWinner(nodeId: nodeId)
  }

  public func forgetDirectAddrs(nodeId: String) {
    existingManager()?.forgetDirectAddrs(nodeId: nodeId)
  }

  public func clearDirectAddrs() {
    existingManager()?.clearDirectAddrs()
  }

  public func stats() -> [String: Any]? {
    guard let stats = existingManager()?.stats() else { return nil }
    let batcher = pipeline.stats()
    return [
      "activeSockets": Double(stats.activeSockets),
      "pendingOpens": Double(stats.pendingOpens),
      "totalOpened": Double(stats.totalOpened),
      "totalClosed": Double(stats.totalClosed),
      "totalTextFramesIn": Double(stats.totalTextFramesIn),
      "totalBinaryFramesIn": Double(stats.totalBinaryFramesIn),
      "totalFramesOut": Double(stats.totalFramesOut),
      "listenerFailures": Double(stats.listenerFailures),
      "panicsCaught": Double(stats.panicsCaught),
      "directHintCache": stats.directHintCache,
      "hintStoreUnowned": !stats.directHintCache,
      "runtimeStarted": stats.runtimeStarted,
      "shutdown": stats.shutdown,
      "batcherFramesIn": batcher["framesIn"] ?? 0,
      "batcherBatchesOut": batcher["batchesOut"] ?? 0,
      "fleetFramesSuppressed": batcher["fleetFramesSuppressed"] ?? 0,
    ]
  }

  /// Releases the manager outside `lock` so terminal `onClose` callbacks finish against the live
  /// pipeline before `pipeline.destroy()` tears down timers and handles.
  public func destroy() {
    lock.lock()
    destroyed = true
    let mgr = manager
    manager = nil
    lock.unlock()
    mgr?.shutdown()
    pipeline.destroy()
  }

  // MARK: Listener dispatch (called from Rust `"goat-pen-rs"` runtime with zero Rust locks held)

  private func handleOpen(socketId: String, generation: UInt64, path: PenPathKind) {
    ingress.opened(socketId: socketId)
    emit("onPenSocketOpen", [
      "socketId": socketId,
      "generation": Double(generation),
      "path": Self.pathString(path),
    ])
  }

  private func handleTextFrame(socketId: String, generation: UInt64, text: String) {
    let decision = ingress.route(socketId: socketId, text: text)
    if let reply = decision.reply {
      do {
        try existingManager()?.sendText(socketId: socketId, text: reply)
      } catch {
        ingress.closed(socketId: socketId)
      }
    }
    if decision.deliverToJS {
      pipeline.enqueueText(socketId: socketId, generation: generation, text: text)
    }
  }

  private func handleBinaryFrame(socketId: String, generation: UInt64, data: Data) {
    pipeline.flushSocket(socketId: socketId, generation: generation)
    emit("onPenSocketBinary", [
      "socketId": socketId,
      "generation": Double(generation),
      "dataBase64": data.base64EncodedString(),
    ])
  }

  private func handleClose(event: PenCloseEvent) {
    ingress.closed(socketId: event.socketId)
    var body: [String: Any] = [
      "socketId": event.socketId,
      "generation": Double(event.generation),
      "code": Int(event.code),
      "reason": event.reason,
      "clean": event.clean,
    ]
    if let refusalReason = event.refusalReason {
      body["refusalReason"] = refusalReason
    }
    if let error = event.error {
      body["error"] = error
    }
    pipeline.finishSocket(socketId: event.socketId, generation: event.generation) {
      emit("onPenSocketClose", body)
    }
  }

  private static func pathString(_ path: PenPathKind) -> String {
    switch path {
    case .direct: return "direct"
    case .relay: return "relay"
    case .unknown: return "unknown"
    }
  }
}
#endif
