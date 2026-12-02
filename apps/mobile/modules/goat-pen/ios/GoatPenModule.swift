import ExpoModulesCore
import Foundation
import GoatPen

private func decodeKey(_ value: String) throws -> Data {
  let base = value.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
  guard let data = Data(base64Encoded: base + String(repeating: "=", count: (4 - base.count % 4) % 4)) else {
    throw NSError(domain: "GoatPen", code: 1, userInfo: [NSLocalizedDescriptionKey: "invalid base64url"])
  }
  return data
}
private func encodeKey(_ value: Data) -> String {
  value.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
}
private func makeIdentity(_ secret: Data) throws -> MobileIdentity {
  var error: NSError?
  guard let id = PenbridgeMakeIdentity(secret, &error) else { throw error ?? failed() }
  return id
}
private func failed() -> NSError { NSError(domain: "GoatPen", code: 1, userInfo: [NSLocalizedDescriptionKey: "invalid native Pen result"]) }
// penbridge.RefusedCode (4401) and penbridge.OverCapCode (4430) start the message of those open failures.
private func openFailure(_ error: Error) -> (String, String) {
  let message = error.localizedDescription
  if message.hasPrefix("ERR_PEN_REFUSED: ") { return ("ERR_PEN_REFUSED", message) }
  if message.hasPrefix("ERR_PEN_OVER_CAP: ") { return ("ERR_PEN_OVER_CAP", message) }
  return ("ERR_PEN_OPEN", message)
}
private func normalizeFilePath(_ raw: String) -> String {
  if raw.hasPrefix("file://"), let url = URL(string: raw), url.isFileURL {
    return url.path
  }
  return raw
}
private func encodeHeadersJSON(_ raw: Any?) throws -> String {
  guard let raw else { return "" }
  guard let dict = raw as? [String: String] else { throw failed() }
  if dict.isEmpty { return "" }
  let data = try JSONSerialization.data(withJSONObject: dict, options: [])
  guard let json = String(data: data, encoding: .utf8) else { throw failed() }
  return json
}
private func decodeHeadersJSON(_ json: String) -> [String: String] {
  guard !json.isEmpty, let data = json.data(using: .utf8),
    let parsed = try? JSONSerialization.jsonObject(with: data) as? [String: String] else {
    return [:]
  }
  return parsed
}

public class GoatPenModule: Module {
  private static let batchWindowNs: UInt64 = 8_000_000
  private static let maxBatchFrames = 64
  private static let maxBatchBytes = 256 * 1024

  private let lock = NSLock()
  private let ioQueue = DispatchQueue(label: "si.goat.mobile.pen.io", qos: .utility, attributes: .concurrent)
  private let batchQueue = DispatchQueue(label: "si.goat.mobile.pen.batch", qos: .utility)
  private var sockets: [String: PenbridgeSocket] = [:]
  private var sendQueues: [String: DispatchQueue] = [:]
  private var pairings: [String: PenbridgePairing] = [:]
  private var opens: [String: PenbridgeOp] = [:]
  private var destroyed = false

  // Inbound frame coalescing state; only accessed on `batchQueue`.
  private var pendingTextsById: [String: [String]] = [:]
  private var pendingBytesById: [String: Int] = [:]
  private var flushWorkById: [String: DispatchWorkItem] = [:]
  private var lastEmitNsById: [String: UInt64] = [:]

  private func isDestroyed() -> Bool {
    lock.lock(); defer { lock.unlock() }
    return destroyed
  }

  private func node(_ options: [String: Any]) throws -> (MobileIdentity, MobileNode, String, Int) {
    guard let secret = options["noiseKey"] as? String, let nodeId = options["nodeId"] as? String,
      let noise = options["noisePub"] as? String, let relays = options["relays"] as? [String],
      let service = options["service"] as? String, let timeout = options["timeoutMs"] as? Int else { throw failed() }
    let identity = try makeIdentity(decodeKey(secret))
    var error: NSError?
    guard let target = MobileNewNode(nodeId, noise, relays.joined(separator: "\n"), &error) else { throw error ?? failed() }
    return (identity, target, service, timeout)
  }

  public func definition() -> ModuleDefinition {
    Name("GoatPen")
    Events("onSocketMessage", "onSocketMessages", "onSocketClose")
    AsyncFunction("allowedRelays") { () -> [String] in
      MobileAllowedRelays().split(separator: "\n").map(String.init)
    }
    AsyncFunction("newIdentity") { () throws -> [String: String] in
      var error: NSError?
      guard let key = PenbridgeNewNoiseKey(&error) else { throw error ?? failed() }
      let id = try makeIdentity(key)
      return ["noiseKey": encodeKey(key), "noisePub": id.noisePub()]
    }
    AsyncFunction("noisePubFromKey") { (key: String) throws -> String in
      try makeIdentity(decodeKey(key)).noisePub()
    }
    AsyncFunction("cancelOpen") { (requestId: String) in
      self.lock.lock(); let op = self.opens[requestId]; self.lock.unlock(); op?.cancel()
    }
    AsyncFunction("pair") { (options: [String: Any], promise: Promise) in
      guard let requestId = options["requestId"] as? String, !requestId.isEmpty else { promise.reject(failed()); return }
      let op = PenbridgeNewOp()!
      self.lock.lock(); let refused = self.destroyed || self.opens[requestId] != nil
      if !refused { self.opens[requestId] = op }; self.lock.unlock()
      if refused { promise.reject(failed()); return }
      self.ioQueue.async {
        defer { self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock() }
        do {
          let (identity, target, service, timeout) = try self.node(options)
          guard let invite = options["inviteSecret"] as? String else { throw failed() }
          // gomobile methods with a trailing NSError** import into Swift as throwing calls.
          let stream = try op.openPairing(identity, node: target, service: service, invite: try decodeKey(invite), timeoutMs: timeout)
          guard let hash = stream.handshakeHash() else { try? stream.close(); throw failed() }
          let id = UUID().uuidString
          self.lock.lock(); let dead = self.destroyed; if !dead { self.pairings[id] = stream }; self.lock.unlock()
          if dead { try? stream.close(); throw failed() }
          self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock()
          promise.resolve(["pairingId": id, "code": stream.code(), "sas": stream.sas(), "handshakeHash": encodeKey(hash)])
        } catch {
          self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock()
          let (code, message) = openFailure(error)
          promise.reject(code, message)
        }
      }
    }
    AsyncFunction("pairRequest") { (id: String, method: String, path: String, body: String, timeout: Int, promise: Promise) in
      self.lock.lock(); let pairing = self.pairings[id]; self.lock.unlock()
      guard let pairing else { promise.reject(failed()); return }
      self.ioQueue.async {
        do {
          let response = try pairing.request(method, path: path, jsonBody: body, timeoutMs: timeout)
          promise.resolve(["status": response.status(), "body": response.body()])
        } catch {
          promise.reject("ERR_PEN_PAIR_REQUEST", error.localizedDescription)
        }
      }
    }
    AsyncFunction("closePairing") { (id: String, promise: Promise) in
      self.lock.lock(); let stream = self.pairings.removeValue(forKey: id); self.lock.unlock()
      guard let stream else { promise.resolve(nil); return }
      self.ioQueue.async {
        do {
          try stream.close()
          promise.resolve(nil)
        } catch {
          promise.reject("ERR_PEN_CLOSE_PAIRING", error.localizedDescription)
        }
      }
    }
    AsyncFunction("openSocket") { (options: [String: Any], promise: Promise) in
      guard let requestId = options["requestId"] as? String, !requestId.isEmpty else { promise.reject(failed()); return }
      let op = PenbridgeNewOp()!
      self.lock.lock(); let refused = self.destroyed || self.opens[requestId] != nil
      if !refused { self.opens[requestId] = op }; self.lock.unlock()
      if refused { promise.reject(failed()); return }
      self.ioQueue.async {
        defer { self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock() }
        do {
          let (identity, target, service, timeout) = try self.node(options)
          guard let path = options["path"] as? String else { throw failed() }
          let socket = try op.openSocket(identity, node: target, service: service, path: path, timeoutMs: timeout)
          let id = UUID().uuidString
          let sendQueue = DispatchQueue(label: "si.goat.mobile.pen.send.\(id)", qos: .utility)
          self.lock.lock(); let dead = self.destroyed
          if !dead {
            self.sockets[id] = socket
            self.sendQueues[id] = sendQueue
          }
          self.lock.unlock()
          if dead { try? socket.close(1000, reason: "destroyed"); throw failed() }
          // Dedicated OS thread so blocking recvText loops never park GCD cooperative pool threads.
          let reader = Thread { [weak self] in
            self?.read(socket, id: id)
          }
          reader.name = "si.goat.mobile.pen.read.\(id)"
          reader.qualityOfService = .utility
          reader.start()
          self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock()
          promise.resolve(id)
        } catch {
          self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock()
          let (code, message) = openFailure(error)
          promise.reject(code, message)
        }
      }
    }
    AsyncFunction("sendText") { (id: String, text: String, promise: Promise) in
      self.lock.lock()
      let socket = self.sockets[id]
      let sendQueue = self.sendQueues[id]
      self.lock.unlock()
      guard let socket, let sendQueue else { promise.reject(failed()); return }
      sendQueue.async {
        do {
          try socket.sendText(text)
          promise.resolve(nil)
        } catch {
          promise.reject("ERR_PEN_SEND", error.localizedDescription)
        }
      }
    }
    AsyncFunction("closeSocket") { (id: String, code: Int, reason: String, promise: Promise) in
      self.lock.lock()
      let socket = self.sockets.removeValue(forKey: id)
      self.sendQueues.removeValue(forKey: id)
      self.lock.unlock()
      guard let socket else { promise.resolve(nil); return }
      self.ioQueue.async {
        do {
          try socket.close(code, reason: reason)
          promise.resolve(nil)
        } catch {
          promise.reject("ERR_PEN_CLOSE", error.localizedDescription)
        }
      }
    }
    AsyncFunction("fetchToSink") { (options: [String: Any], promise: Promise) in
      guard let requestId = options["requestId"] as? String, !requestId.isEmpty else { promise.reject(failed()); return }
      let op = PenbridgeNewOp()!
      self.lock.lock(); let refused = self.destroyed || self.opens[requestId] != nil
      if !refused { self.opens[requestId] = op }; self.lock.unlock()
      if refused { promise.reject(failed()); return }
      self.ioQueue.async {
        defer { self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock() }
        do {
          let (identity, target, service, timeout) = try self.node(options)
          guard let path = options["path"] as? String, let rawSinkPath = options["sinkPath"] as? String else { throw failed() }
          let method = (options["method"] as? String) ?? "GET"
          let headersJSON = try encodeHeadersJSON(options["headers"])
          let maxBytes = (options["maxBytes"] as? NSNumber)?.int64Value ?? 0
          let result = try op.fetch(toSink: identity, node: target, service: service, method: method, path: path, headersJSON: headersJSON, sinkPath: normalizeFilePath(rawSinkPath), maxBytes: maxBytes, timeoutMs: timeout)
          self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock()
          let response: [String: Any] = [
            "status": result.status(),
            "headers": decodeHeadersJSON(result.headersJSON()),
            "contentType": result.contentType(),
            "bytesWritten": result.bytesWritten(),
          ]
          promise.resolve(response)
        } catch {
          self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock()
          let (code, message) = openFailure(error)
          promise.reject(code, message)
        }
      }
    }
    AsyncFunction("upload") { (options: [String: Any], promise: Promise) in
      guard let requestId = options["requestId"] as? String, !requestId.isEmpty else { promise.reject(failed()); return }
      let op = PenbridgeNewOp()!
      self.lock.lock(); let refused = self.destroyed || self.opens[requestId] != nil
      if !refused { self.opens[requestId] = op }; self.lock.unlock()
      if refused { promise.reject(failed()); return }
      self.ioQueue.async {
        defer { self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock() }
        do {
          let (identity, target, service, timeout) = try self.node(options)
          guard let path = options["path"] as? String else { throw failed() }
          let method = (options["method"] as? String) ?? "POST"
          let headersJSON = try encodeHeadersJSON(options["headers"])
          let result: PenbridgeHTTPUploadResult
          if let rawSourcePath = options["sourcePath"] as? String {
            result = try op.uploadFile(identity, node: target, service: service, method: method, path: path, headersJSON: headersJSON, sourcePath: normalizeFilePath(rawSourcePath), timeoutMs: timeout)
          } else {
            let payload: Data
            if let b64 = options["bodyBase64"] as? String {
              guard let decoded = Data(base64Encoded: b64) else { throw failed() }
              payload = decoded
            } else if let text = options["bodyText"] as? String {
              payload = Data(text.utf8)
            } else {
              payload = Data()
            }
            result = try op.uploadBytes(identity, node: target, service: service, method: method, path: path, headersJSON: headersJSON, payload: payload, timeoutMs: timeout)
          }
          self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock()
          let response: [String: Any] = [
            "status": result.status(),
            "headers": decodeHeadersJSON(result.headersJSON()),
            "contentType": result.contentType(),
            "body": result.body(),
          ]
          promise.resolve(response)
        } catch {
          self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock()
          let (code, message) = openFailure(error)
          promise.reject(code, message)
        }
      }
    }
    OnDestroy {
      self.lock.lock()
      self.destroyed = true
      let opens = Array(self.opens.values); self.opens.removeAll()
      let sockets = Array(self.sockets.values); self.sockets.removeAll()
      self.sendQueues.removeAll()
      let pairings = Array(self.pairings.values); self.pairings.removeAll()
      self.lock.unlock()
      self.batchQueue.async {
        for work in self.flushWorkById.values { work.cancel() }
        self.flushWorkById.removeAll()
        self.pendingTextsById.removeAll()
        self.pendingBytesById.removeAll()
        self.lastEmitNsById.removeAll()
      }
      for op in opens { op.cancel() }
      self.ioQueue.async {
        for socket in sockets { try? socket.close(1001, reason: "module destroyed") }
        for stream in pairings { try? stream.close() }
      }
    }
  }

  // Coalesces rapid inbound bursts within 8ms / 64 frames / 256 KiB; single idle frames pass through immediately.
  private func enqueueMessage(id: String, text: String) {
    let byteCount = text.utf8.count
    batchQueue.async { [weak self] in
      guard let self, !self.isDestroyed() else { return }
      let nowNs = DispatchTime.now().uptimeNanoseconds
      let lastNs = self.lastEmitNsById[id] ?? 0
      if self.pendingTextsById[id] == nil && (lastNs == 0 || nowNs - lastNs >= Self.batchWindowNs) {
        self.lastEmitNsById[id] = nowNs
        self.sendEvent("onSocketMessage", ["socketId": id, "text": text])
        return
      }
      var texts = self.pendingTextsById[id] ?? []
      texts.append(text)
      let nextBytes = (self.pendingBytesById[id] ?? 0) + byteCount
      self.pendingTextsById[id] = texts
      self.pendingBytesById[id] = nextBytes
      if texts.count >= Self.maxBatchFrames || nextBytes >= Self.maxBatchBytes {
        self.flushPendingLocked(id: id)
        return
      }
      if self.flushWorkById[id] == nil {
        let work = DispatchWorkItem { [weak self] in
          self?.flushPendingLocked(id: id)
        }
        self.flushWorkById[id] = work
        self.batchQueue.asyncAfter(deadline: .now() + .milliseconds(8), execute: work)
      }
    }
  }

  // Must be called on `batchQueue`.
  private func flushPendingLocked(id: String) {
    flushWorkById.removeValue(forKey: id)?.cancel()
    pendingBytesById.removeValue(forKey: id)
    guard let texts = pendingTextsById.removeValue(forKey: id), !texts.isEmpty else { return }
    guard !isDestroyed() else { return }
    lastEmitNsById[id] = DispatchTime.now().uptimeNanoseconds
    if texts.count == 1, let single = texts.first {
      sendEvent("onSocketMessage", ["socketId": id, "text": single])
    } else {
      sendEvent("onSocketMessages", ["socketId": id, "texts": texts])
    }
  }

  private func flushAndClearBatch(id: String) {
    batchQueue.sync {
      self.flushPendingLocked(id: id)
      self.lastEmitNsById.removeValue(forKey: id)
    }
  }

  private func read(_ socket: PenbridgeSocket, id: String) {
    do {
      while true {
        var error: NSError?
        let text = socket.recvText(&error)
        if let error { throw error }
        enqueueMessage(id: id, text: text)
      }
    } catch {
      flushAndClearBatch(id: id)
      let message = error.localizedDescription
      let fields = message.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
      let clean = fields.count == 3 && fields[0] == "closed" && Int(fields[1]) != nil
      var event: [String: Any] = ["socketId": id, "code": clean ? Int(fields[1])! : 1006, "reason": clean ? String(fields[2]) : "", "clean": clean]
      if !clean { event["error"] = message }
      lock.lock()
      sockets.removeValue(forKey: id)
      sendQueues.removeValue(forKey: id)
      let dead = destroyed
      lock.unlock()
      if !dead { sendEvent("onSocketClose", event) }
    }
  }
}
