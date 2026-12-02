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

    Events("open", "message", "close", "error")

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
  let connection: NWConnection
  let emitter: GoatPenSocketEmitter
  var isOpen = false
  var closing = false

  init(connection: NWConnection, emitter: @escaping GoatPenSocketEmitter) {
    self.connection = connection
    self.emitter = emitter
  }
}

private final class GoatPenSocketConnections {
  // Pen's relay message cap is 1 MiB; allowing up to 2 MiB on receive lets relayClient.ts
  // observe oversized frames (> 1 MiB) and close with 1009 as the contract specifies.
  private static let maximumMessageSize = 2 * 1024 * 1024

  private let queue = DispatchQueue(label: "si.goat.mobile.pen-socket")
  private let bufferedLock = NSLock()
  private var bufferedById: [Int: Int] = [:]
  private var entriesById: [Int: PenConnectionEntry] = [:]

  func open(id: Int, url: URL, secure: Bool, emitter: @escaping GoatPenSocketEmitter) {
    setInitialBuffered(id: id)
    queue.async {
      if let existing = self.entriesById.removeValue(forKey: id) {
        existing.connection.stateUpdateHandler = nil
        existing.connection.cancel()
      }

      let tcpOptions = NWProtocolTCP.Options()
      tcpOptions.noDelay = true
      let tlsOptions: NWProtocolTLS.Options? = secure ? NWProtocolTLS.Options() : nil
      let parameters = NWParameters(tls: tlsOptions, tcp: tcpOptions)

      let wsOptions = NWProtocolWebSocket.Options()
      wsOptions.autoReplyPing = false
      wsOptions.maximumMessageSize = Self.maximumMessageSize
      parameters.defaultProtocolStack.applicationProtocols.insert(wsOptions, at: 0)

      let connection = NWConnection(to: .url(url), using: parameters)
      let entry = PenConnectionEntry(connection: connection, emitter: emitter)
      self.entriesById[id] = entry

      connection.stateUpdateHandler = { [weak self] state in
        guard let self else { return }
        self.handleStateChangeLocked(id: id, state: state)
      }
      connection.start(queue: self.queue)
    }
  }

  func sendBinary(id: Int, data: Data) {
    let byteCount = data.count
    guard addBuffered(id: id, delta: byteCount) else { return }
    queue.async {
      guard let entry = self.entriesById[id], entry.isOpen, !entry.closing else {
        self.subtractBuffered(id: id, delta: byteCount)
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
          self.subtractBuffered(id: id, delta: byteCount)
          if let error, let current = self.entriesById[id], !current.closing {
            self.emitLocked(
              entry: current,
              id: id,
              event: "error",
              payload: ["message": error.localizedDescription]
            )
          }
        }
      )
    }
  }

  func sendText(id: Int, text: String) {
    let data = Data(text.utf8)
    let byteCount = data.count
    guard addBuffered(id: id, delta: byteCount) else { return }
    queue.async {
      guard let entry = self.entriesById[id], entry.isOpen, !entry.closing else {
        self.subtractBuffered(id: id, delta: byteCount)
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
          self.subtractBuffered(id: id, delta: byteCount)
          if let error, let current = self.entriesById[id], !current.closing {
            self.emitLocked(
              entry: current,
              id: id,
              event: "error",
              payload: ["message": error.localizedDescription]
            )
          }
        }
      )
    }
  }

  func bufferedAmount(id: Int) -> Int {
    bufferedLock.lock()
    defer { bufferedLock.unlock() }
    return bufferedById[id] ?? 0
  }

  func close(id: Int, code: Int?, reason: String) {
    queue.async {
      guard let entry = self.entriesById[id], !entry.closing else { return }
      entry.closing = true

      guard entry.isOpen, let code, let wsCloseCode = Self.makeCloseCode(code) else {
        self.finishLocked(id: id, code: code ?? 1006, reason: reason)
        return
      }

      let metadata = NWProtocolWebSocket.Metadata(opcode: .close)
      metadata.closeCode = wsCloseCode
      let context = NWConnection.ContentContext(identifier: "close", metadata: [metadata])
      let reasonData = reason.isEmpty ? nil : reason.data(using: .utf8)
      // Bound close completion so a half-open relay TCP path cannot leak NWConnection or entries.
      let timeoutWork = DispatchWorkItem { [weak self] in
        self?.finishLocked(id: id, code: 1006, reason: reason)
      }
      self.queue.asyncAfter(deadline: .now() + .seconds(3), execute: timeoutWork)
      entry.connection.send(
        content: reasonData,
        contentContext: context,
        isComplete: true,
        completion: .contentProcessed { [weak self] _ in
          timeoutWork.cancel()
          self?.finishLocked(id: id, code: code, reason: reason)
        }
      )
    }
  }

  func cancelAll() {
    bufferedLock.lock()
    bufferedById.removeAll()
    bufferedLock.unlock()

    queue.async {
      for entry in self.entriesById.values {
        entry.connection.stateUpdateHandler = nil
        entry.connection.cancel()
      }
      self.entriesById.removeAll()
    }
  }

  // Must be called on `queue`.
  private func handleStateChangeLocked(id: Int, state: NWConnection.State) {
    guard let entry = entriesById[id] else { return }
    switch state {
    case .ready:
      guard !entry.closing, !entry.isOpen else { return }
      entry.isOpen = true
      emitLocked(entry: entry, id: id, event: "open", payload: ["extensions": ""])
      receiveLoopLocked(id: id, entry: entry)
    case .waiting(let error):
      guard !entry.closing else { return }
      entry.closing = true
      let message = error.localizedDescription
      emitLocked(entry: entry, id: id, event: "error", payload: ["message": message])
      finishLocked(id: id, code: 1006, reason: message)
    case .failed(let error):
      guard !entry.closing else {
        finishLocked(id: id, code: 1006, reason: error.localizedDescription)
        return
      }
      entry.closing = true
      let message = error.localizedDescription
      emitLocked(entry: entry, id: id, event: "error", payload: ["message": message])
      finishLocked(id: id, code: 1006, reason: message)
    case .cancelled:
      finishLocked(id: id, code: 1006, reason: "")
    case .setup, .preparing:
      break
    @unknown default:
      break
    }
  }

  // Must be called on `queue`.
  private func receiveLoopLocked(id: Int, entry: PenConnectionEntry) {
    entry.connection.receiveMessage { [weak self] content, contentContext, isComplete, error in
      guard let self else { return }
      guard let current = self.entriesById[id] else { return }

      if let error {
        if !current.closing {
          current.closing = true
          let message = error.localizedDescription
          self.emitLocked(entry: current, id: id, event: "error", payload: ["message": message])
          self.finishLocked(id: id, code: 1006, reason: message)
        }
        return
      }

      if let wsMetadata = contentContext?.protocolMetadata(
        definition: NWProtocolWebSocket.definition
      ) as? NWProtocolWebSocket.Metadata {
        switch wsMetadata.opcode {
        case .binary:
          self.emitLocked(
            entry: current,
            id: id,
            event: "message",
            payload: ["data": content ?? Data(), "binary": true]
          )
        case .text:
          let text = content.flatMap { String(data: $0, encoding: .utf8) } ?? ""
          self.emitLocked(
            entry: current,
            id: id,
            event: "message",
            payload: ["data": text, "binary": false]
          )
        case .close:
          let code = Self.rawCloseCode(wsMetadata.closeCode)
          let reason = content.flatMap { String(data: $0, encoding: .utf8) } ?? ""
          current.closing = true
          self.finishLocked(id: id, code: code, reason: reason)
          return
        case .ping, .pong, .cont:
          break
        @unknown default:
          break
        }
      } else if isComplete && content == nil {
        current.closing = true
        self.finishLocked(id: id, code: 1006, reason: "")
        return
      }

      guard let next = self.entriesById[id], !next.closing else { return }
      self.receiveLoopLocked(id: id, entry: next)
    }
  }

  // Must be called on `queue`.
  private func finishLocked(id: Int, code: Int, reason: String) {
    guard let entry = entriesById.removeValue(forKey: id) else { return }
    removeBuffered(id: id)
    entry.connection.stateUpdateHandler = nil
    entry.connection.cancel()
    emitLocked(entry: entry, id: id, event: "close", payload: ["code": code, "reason": reason])
  }

  // Must be called on `queue`.
  private func emitLocked(
    entry: PenConnectionEntry,
    id: Int,
    event: String,
    payload: [String: Any]
  ) {
    var enriched = payload
    enriched["id"] = id
    entry.emitter(event, enriched)
  }

  private func setInitialBuffered(id: Int) {
    bufferedLock.lock()
    bufferedById[id] = 0
    bufferedLock.unlock()
  }

  private func addBuffered(id: Int, delta: Int) -> Bool {
    bufferedLock.lock()
    defer { bufferedLock.unlock() }
    guard let current = bufferedById[id] else { return false }
    bufferedById[id] = current + delta
    return true
  }

  private func subtractBuffered(id: Int, delta: Int) {
    bufferedLock.lock()
    defer { bufferedLock.unlock() }
    guard let current = bufferedById[id] else { return }
    bufferedById[id] = max(0, current - delta)
  }

  private func removeBuffered(id: Int) {
    bufferedLock.lock()
    bufferedById.removeValue(forKey: id)
    bufferedLock.unlock()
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
