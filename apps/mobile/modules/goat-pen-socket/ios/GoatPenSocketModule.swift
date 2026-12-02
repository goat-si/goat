import ExpoModulesCore
import Foundation
import Network

// Native Pen relay WebSocket on Apple Network.framework (NWConnection + NWProtocolWebSocket):
// - TLS with default system trust + SNI verification for wss:// (plain TCP for loopback ws://)
// - No permessage-deflate or other WebSocket extensions offered
// - No HTTP redirect following (non-101 fails cleanly)
// - autoReplyPing = false so Pen's own text ping/pong protocol is unaffected
// - Arbitrary 16-bit close codes (including 4400-4429 via .privateCode)
// - Synchronous, exact bufferedAmount accounting across sends and completions
public final class GoatPenSocketModule: Module {
  private let connections = GoatPenSocketConnections()

  public func definition() -> ModuleDefinition {
    Name("GoatPenSocket")

    Events("open", "message", "messages", "close", "error")

    Function("connect") { (id: Int, url: String) throws in
      guard
        let parsedUrl = URL(string: url),
        let scheme = parsedUrl.scheme?.lowercased(),
        (scheme == "wss" || scheme == "ws"),
        let host = parsedUrl.host,
        !host.isEmpty
      else {
        throw Exception(name: "InvalidUrl", description: "Invalid Pen WebSocket URL: \(url)")
      }
      if scheme == "ws" {
        let lowerHost = host.lowercased()
        guard lowerHost == "127.0.0.1" || lowerHost == "localhost" || lowerHost == "::1" || lowerHost == "[::1]" else {
          throw Exception(name: "InvalidUrl", description: "Plaintext ws:// is only permitted for loopback hosts: \(url)")
        }
      }
      self.connections.open(id: id, url: parsedUrl, secure: scheme == "wss") { [weak self = self] event, payload in
        self?.sendEvent(event, payload)
      }
    }

    Function("sendBinary") { (id: Int, bytes: Data) in
      self.connections.sendBinary(id: id, data: bytes)
    }

    Function("sendText") { (id: Int, text: String) in
      self.connections.sendText(id: id, text: text)
    }

    Function("bufferedAmount") { (id: Int) -> Int in
      return self.connections.bufferedAmount(id: id)
    }

    Function("close") { (id: Int, code: Int?, reason: String?) in
      self.connections.close(id: id, code: code, reason: reason ?? "")
    }

    OnDestroy {
      self.connections.cancelAll()
    }
  }
}

private typealias GoatPenSocketEmitter = (_ event: String, _ payload: [String: Any]) -> Void

private final class PenConnectionEntry {
  let id: Int
  let queue: DispatchQueue
  let connection: NWConnection
  let emitter: GoatPenSocketEmitter
  // Socket lifecycle and inbound batching state; only accessed on `queue`.
  var isOpen = false
  var closing = false
  var finished = false
  var pendingFrames: [[String: Any]] = []
  var pendingBytes = 0
  var flushWork: DispatchWorkItem?
  var lastEmitNs: UInt64 = 0

  private let bufferedLock = NSLock()
  private var bufferedBytes = 0
  private var bufferedClosed = false

  init(id: Int, queue: DispatchQueue, connection: NWConnection, emitter: @escaping GoatPenSocketEmitter) {
    self.id = id
    self.queue = queue
    self.connection = connection
    self.emitter = emitter
  }

  func bufferedAmount() -> Int {
    bufferedLock.lock()
    defer { bufferedLock.unlock() }
    return bufferedClosed ? 0 : bufferedBytes
  }

  func addBuffered(_ delta: Int) -> Bool {
    bufferedLock.lock()
    defer { bufferedLock.unlock() }
    if bufferedClosed { return false }
    bufferedBytes += delta
    return true
  }

  func subtractBuffered(_ delta: Int) {
    bufferedLock.lock()
    defer { bufferedLock.unlock() }
    if bufferedClosed { return }
    bufferedBytes = max(0, bufferedBytes - delta)
  }

  func clearBuffered() {
    bufferedLock.lock()
    bufferedClosed = true
    bufferedBytes = 0
    bufferedLock.unlock()
  }
}

private final class GoatPenSocketConnections {
  // Pen's relay message cap is 1 MiB; allowing up to 2 MiB on receive lets relayClient.ts
  // observe oversized frames (> 1 MiB) and close with 1009 as the contract specifies.
  private static let maximumMessageSize = 2 * 1024 * 1024
  private static let batchWindowNs: UInt64 = 8_000_000
  private static let maxBatchFrames = 64
  private static let maxBatchBytes = 256 * 1024

  private let entriesLock = NSLock()
  private var entriesById: [Int: PenConnectionEntry] = [:]

  func open(id: Int, url: URL, secure: Bool, emitter: @escaping GoatPenSocketEmitter) {
    let tcpOptions = NWProtocolTCP.Options()
    tcpOptions.noDelay = true
    let tlsOptions: NWProtocolTLS.Options? = secure ? NWProtocolTLS.Options() : nil
    let parameters = NWParameters(tls: tlsOptions, tcp: tcpOptions)

    let wsOptions = NWProtocolWebSocket.Options()
    wsOptions.autoReplyPing = false
    wsOptions.maximumMessageSize = Self.maximumMessageSize
    parameters.defaultProtocolStack.applicationProtocols.insert(wsOptions, at: 0)

    let connection = NWConnection(to: .url(url), using: parameters)
    let entryQueue = DispatchQueue(label: "si.goat.mobile.pen-socket.\(id)", qos: .userInitiated)
    let entry = PenConnectionEntry(id: id, queue: entryQueue, connection: connection, emitter: emitter)

    entriesLock.lock()
    let existing = entriesById.updateValue(entry, forKey: id)
    entriesLock.unlock()

    if let existing {
      existing.clearBuffered()
      existing.queue.async {
        existing.finished = true
        existing.closing = true
        existing.flushWork?.cancel()
        existing.flushWork = nil
        existing.pendingFrames.removeAll()
        existing.pendingBytes = 0
        existing.connection.stateUpdateHandler = nil
        existing.connection.cancel()
      }
    }

    entry.queue.async { [weak self] in
      guard let self, !entry.finished else { return }
      connection.stateUpdateHandler = { [weak self] state in
        guard let self else { return }
        self.handleStateChangeLocked(entry: entry, state: state)
      }
      connection.start(queue: entry.queue)
    }
  }

  func sendBinary(id: Int, data: Data) {
    guard let entry = lookupEntry(id: id) else { return }
    let byteCount = data.count
    guard entry.addBuffered(byteCount) else { return }
    entry.queue.async { [weak self] in
      guard let self, !entry.finished, entry.isOpen, !entry.closing else {
        entry.subtractBuffered(byteCount)
        return
      }
      let metadata = NWProtocolWebSocket.Metadata(opcode: .binary)
      let context = NWConnection.ContentContext(identifier: "binary", metadata: [metadata])
      entry.connection.send(
        content: data,
        contentContext: context,
        isComplete: true,
        completion: .contentProcessed { [weak self] error in
          guard let self else { return }
          entry.subtractBuffered(byteCount)
          if let error, !entry.finished, !entry.closing {
            self.flushPendingLocked(entry: entry)
            self.emitLocked(
              entry: entry,
              event: "error",
              payload: ["message": error.localizedDescription]
            )
          }
        }
      )
    }
  }

  func sendText(id: Int, text: String) {
    guard let entry = lookupEntry(id: id) else { return }
    let data = Data(text.utf8)
    let byteCount = data.count
    guard entry.addBuffered(byteCount) else { return }
    entry.queue.async { [weak self] in
      guard let self, !entry.finished, entry.isOpen, !entry.closing else {
        entry.subtractBuffered(byteCount)
        return
      }
      let metadata = NWProtocolWebSocket.Metadata(opcode: .text)
      let context = NWConnection.ContentContext(identifier: "text", metadata: [metadata])
      entry.connection.send(
        content: data,
        contentContext: context,
        isComplete: true,
        completion: .contentProcessed { [weak self] error in
          guard let self else { return }
          entry.subtractBuffered(byteCount)
          if let error, !entry.finished, !entry.closing {
            self.flushPendingLocked(entry: entry)
            self.emitLocked(
              entry: entry,
              event: "error",
              payload: ["message": error.localizedDescription]
            )
          }
        }
      )
    }
  }

  func bufferedAmount(id: Int) -> Int {
    guard let entry = lookupEntry(id: id) else { return 0 }
    return entry.bufferedAmount()
  }

  func close(id: Int, code: Int?, reason: String) {
    guard let entry = lookupEntry(id: id) else { return }
    entry.queue.async { [weak self] in
      guard let self, !entry.finished, !entry.closing else { return }
      entry.closing = true

      guard entry.isOpen, let code, let wsCloseCode = Self.makeCloseCode(code) else {
        self.finishLocked(entry: entry, code: code ?? 1006, reason: reason)
        return
      }

      let metadata = NWProtocolWebSocket.Metadata(opcode: .close)
      metadata.closeCode = wsCloseCode
      let context = NWConnection.ContentContext(identifier: "close", metadata: [metadata])
      let reasonData = reason.isEmpty ? nil : reason.data(using: .utf8)
      // Bound close completion so a half-open relay TCP path cannot leak NWConnection or entries.
      let timeoutWork = DispatchWorkItem { [weak self] in
        self?.finishLocked(entry: entry, code: 1006, reason: reason)
      }
      entry.queue.asyncAfter(deadline: .now() + .seconds(3), execute: timeoutWork)
      entry.connection.send(
        content: reasonData,
        contentContext: context,
        isComplete: true,
        completion: .contentProcessed { [weak self] _ in
          timeoutWork.cancel()
          self?.finishLocked(entry: entry, code: code, reason: reason)
        }
      )
    }
  }

  func cancelAll() {
    entriesLock.lock()
    let entries = Array(entriesById.values)
    entriesById.removeAll()
    entriesLock.unlock()

    for entry in entries {
      entry.clearBuffered()
      entry.queue.async {
        entry.finished = true
        entry.closing = true
        entry.flushWork?.cancel()
        entry.flushWork = nil
        entry.pendingFrames.removeAll()
        entry.pendingBytes = 0
        entry.connection.stateUpdateHandler = nil
        entry.connection.cancel()
      }
    }
  }

  private func lookupEntry(id: Int) -> PenConnectionEntry? {
    entriesLock.lock()
    defer { entriesLock.unlock() }
    return entriesById[id]
  }

  // Must be called on `entry.queue`.
  private func handleStateChangeLocked(entry: PenConnectionEntry, state: NWConnection.State) {
    guard !entry.finished else { return }
    switch state {
    case .ready:
      guard !entry.closing, !entry.isOpen else { return }
      entry.isOpen = true
      emitLocked(entry: entry, event: "open", payload: ["extensions": ""])
      receiveLoopLocked(entry: entry)
    case .waiting(let error):
      guard !entry.closing else { return }
      entry.closing = true
      let message = error.localizedDescription
      flushPendingLocked(entry: entry)
      emitLocked(entry: entry, event: "error", payload: ["message": message])
      finishLocked(entry: entry, code: 1006, reason: message)
    case .failed(let error):
      guard !entry.closing else {
        finishLocked(entry: entry, code: 1006, reason: error.localizedDescription)
        return
      }
      entry.closing = true
      let message = error.localizedDescription
      flushPendingLocked(entry: entry)
      emitLocked(entry: entry, event: "error", payload: ["message": message])
      finishLocked(entry: entry, code: 1006, reason: message)
    case .cancelled:
      finishLocked(entry: entry, code: 1006, reason: "")
    case .setup, .preparing:
      break
    @unknown default:
      break
    }
  }

  // Must be called on `entry.queue`.
  private func receiveLoopLocked(entry: PenConnectionEntry) {
    entry.connection.receiveMessage { [weak self] content, contentContext, isComplete, error in
      guard let self, !entry.finished else { return }

      if let error {
        if !entry.closing {
          entry.closing = true
          let message = error.localizedDescription
          self.flushPendingLocked(entry: entry)
          self.emitLocked(entry: entry, event: "error", payload: ["message": message])
          self.finishLocked(entry: entry, code: 1006, reason: message)
        }
        return
      }

      if let wsMetadata = contentContext?.protocolMetadata(
        definition: NWProtocolWebSocket.definition
      ) as? NWProtocolWebSocket.Metadata {
        switch wsMetadata.opcode {
        case .binary:
          let data = content ?? Data()
          self.enqueueMessageLocked(entry: entry, data: data, binary: true, byteCount: data.count)
        case .text:
          let text = content.flatMap { String(data: $0, encoding: .utf8) } ?? ""
          self.enqueueMessageLocked(entry: entry, data: text, binary: false, byteCount: text.utf8.count)
        case .close:
          let code = Self.rawCloseCode(wsMetadata.closeCode)
          let reason = content.flatMap { String(data: $0, encoding: .utf8) } ?? ""
          entry.closing = true
          self.finishLocked(entry: entry, code: code, reason: reason)
          return
        case .ping, .pong, .cont:
          break
        @unknown default:
          break
        }
      } else if isComplete && content == nil {
        entry.closing = true
        self.finishLocked(entry: entry, code: 1006, reason: "")
        return
      }

      guard !entry.finished, !entry.closing else { return }
      self.receiveLoopLocked(entry: entry)
    }
  }

  // Must be called on `entry.queue`. Single idle frames pass through immediately; bursts coalesce within 8ms.
  private func enqueueMessageLocked(entry: PenConnectionEntry, data: Any, binary: Bool, byteCount: Int) {
    let nowNs = DispatchTime.now().uptimeNanoseconds
    if entry.pendingFrames.isEmpty && (entry.lastEmitNs == 0 || nowNs - entry.lastEmitNs >= Self.batchWindowNs) {
      entry.lastEmitNs = nowNs
      emitLocked(entry: entry, event: "message", payload: ["data": data, "binary": binary])
      return
    }
    entry.pendingFrames.append(["data": data, "binary": binary])
    entry.pendingBytes += byteCount
    if entry.pendingFrames.count >= Self.maxBatchFrames || entry.pendingBytes >= Self.maxBatchBytes {
      flushPendingLocked(entry: entry)
      return
    }
    if entry.flushWork == nil {
      let work = DispatchWorkItem { [weak self] in
        guard let self, !entry.finished else { return }
        self.flushPendingLocked(entry: entry)
      }
      entry.flushWork = work
      entry.queue.asyncAfter(deadline: .now() + .milliseconds(8), execute: work)
    }
  }

  // Must be called on `entry.queue`.
  private func flushPendingLocked(entry: PenConnectionEntry) {
    entry.flushWork?.cancel()
    entry.flushWork = nil
    entry.pendingBytes = 0
    guard !entry.pendingFrames.isEmpty else { return }
    let frames = entry.pendingFrames
    entry.pendingFrames.removeAll(keepingCapacity: true)
    entry.lastEmitNs = DispatchTime.now().uptimeNanoseconds
    if frames.count == 1, let single = frames.first {
      emitLocked(entry: entry, event: "message", payload: single)
    } else {
      emitLocked(entry: entry, event: "messages", payload: ["frames": frames])
    }
  }

  // Must be called on `entry.queue`.
  private func finishLocked(entry: PenConnectionEntry, code: Int, reason: String) {
    guard !entry.finished else { return }
    flushPendingLocked(entry: entry)
    entry.finished = true
    entry.clearBuffered()
    entriesLock.lock()
    if entriesById[entry.id] === entry {
      entriesById.removeValue(forKey: entry.id)
    }
    entriesLock.unlock()
    entry.connection.stateUpdateHandler = nil
    entry.connection.cancel()
    emitLocked(entry: entry, event: "close", payload: ["code": code, "reason": reason])
  }

  // Must be called on `entry.queue`.
  private func emitLocked(
    entry: PenConnectionEntry,
    event: String,
    payload: [String: Any]
  ) {
    var enriched = payload
    enriched["id"] = entry.id
    entry.emitter(event, enriched)
  }

  private static func makeCloseCode(_ code: Int) -> NWProtocolWebSocket.CloseCode? {
    guard let raw = UInt16(exactly: code) else { return nil }
    if raw >= 4000 && raw <= 4999 {
      return .privateCode(raw)
    }
    if raw >= 3000 && raw <= 3999 {
      return .applicationCode(raw)
    }
    if raw >= 1000 && raw <= 2999, let defined = NWProtocolWebSocket.CloseCode.Defined(rawValue: raw) {
      return .protocolCode(defined)
    }
    return nil
  }

  private static func rawCloseCode(_ closeCode: NWProtocolWebSocket.CloseCode) -> Int {
    switch closeCode {
    case .protocolCode(let defined):
      return Int(defined.rawValue)
    case .applicationCode(let code):
      return Int(code)
    case .privateCode(let code):
      return Int(code)
    @unknown default:
      return 1006
    }
  }
}
