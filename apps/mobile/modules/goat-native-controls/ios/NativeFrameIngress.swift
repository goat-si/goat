import Foundation

/// What a native frame sink decided for one inbound text frame (PRD Part 12 P12-9).
public struct NativeFrameDecision: Sendable, Equatable {
  /// Queue the frame for JavaScript, as every frame is without a sink.
  public let deliverToJS: Bool
  /// A frame to send back on the same socket (the Rust client core asking the host for an item again), or nil.
  public let reply: String?

  public init(deliverToJS: Bool, reply: String? = nil) {
    self.deliverToJS = deliverToJS
    self.reply = reply
  }

  public static let passthrough = NativeFrameDecision(deliverToJS: true)
}

/// A native consumer of one socket's inbound frames (the Rust client core in modules/goat-pen-rs). The socket's reader
/// thread calls `ingest` once per frame, in frame order, before the frame is queued for JavaScript, so it must return
/// quickly and never wait for the main or JS thread. A sink that cannot decide returns `.passthrough`: the frame still
/// reaches JavaScript.
public protocol NativeFrameSink: AnyObject, Sendable {
  func ingest(socketId: String, text: String) -> NativeFrameDecision
  /// The sink is released: the socket closed (called on its reader thread after its last frame was ingested and every
  /// frame held for JavaScript was flushed), or a reply it asked for could not be sent (called on the socket's send
  /// queue; later frames go to JavaScript). The sink is already unregistered.
  func socketClosed(socketId: String)
}

/// Socket id -> its sink, read by the Pen socket reader threads (goat-pen-rs). Empty unless the Rust client core is
/// on: a socket without a sink delivers every frame to JavaScript exactly as before. Android twin: NativeFrameIngress.kt.
public final class NativeFrameIngress: @unchecked Sendable {
  public static let shared = NativeFrameIngress()

  private let lock = NSLock()
  private var sinks: [String: any NativeFrameSink] = [:]
  /// Sockets between `opened` and `closed`: only these take a sink, so a sink never waits on a socket that is gone.
  private var open: Set<String> = []

  public init() {}

  /// The socket owner's call when a socket opened, before its reader starts.
  public func opened(socketId: String) {
    lock.lock()
    open.insert(socketId)
    lock.unlock()
  }

  /// Hands `socketId`'s frames to `sink` from its next frame on. False when the socket is not open (never opened,
  /// already closed, or released after a failed reply) or another sink holds it.
  @discardableResult
  public func register(socketId: String, sink: any NativeFrameSink) -> Bool {
    lock.lock()
    defer { lock.unlock() }
    guard open.contains(socketId) else { return false }
    if let held = sinks[socketId] { return held === sink }
    sinks[socketId] = sink
    return true
  }

  /// Stops handing `socketId`'s frames to its sink; false when none was registered. A frame the reader already handed
  /// over may still arrive at the sink.
  @discardableResult
  public func unregister(socketId: String) -> Bool {
    lock.lock()
    let sink = sinks.removeValue(forKey: socketId)
    lock.unlock()
    return sink != nil
  }

  /// Sockets with a sink.
  public var count: Int {
    lock.lock()
    defer { lock.unlock() }
    return sinks.count
  }

  /// The reader thread's call for one frame: the socket's sink decides; without one the frame goes to JavaScript.
  public func route(socketId: String, text: String) -> NativeFrameDecision {
    lock.lock()
    let sink = sinks[socketId]
    lock.unlock()
    guard let sink else { return .passthrough }
    return sink.ingest(socketId: socketId, text: text)
  }

  /// The reader thread's call after the socket's last frame, or the send queue's after a failed reply: forgets the
  /// socket and its sink, then tells the sink (once).
  public func closed(socketId: String) {
    lock.lock()
    open.remove(socketId)
    let sink = sinks.removeValue(forKey: socketId)
    lock.unlock()
    sink?.socketClosed(socketId: socketId)
  }
}

