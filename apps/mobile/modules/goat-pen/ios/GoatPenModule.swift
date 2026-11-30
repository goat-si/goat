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
// penbridge.RefusedCode starts the message of a node's 4401 refusal (gomobile puts err.Error() in the description).
private func openFailure(_ error: Error) -> (String, String) {
  let message = error.localizedDescription
  return (message.hasPrefix("ERR_PEN_REFUSED: ") ? "ERR_PEN_REFUSED" : "ERR_PEN_OPEN", message)
}

public class GoatPenModule: Module {
  private let lock = NSLock()
  private var sockets: [String: PenbridgeSocket] = [:]
  private var pairings: [String: PenbridgePairing] = [:]
  private var opens: [String: PenbridgeOp] = [:]
  private var destroyed = false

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
    Events("onSocketMessage", "onSocketClose")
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
      DispatchQueue.global(qos: .utility).async {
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
    AsyncFunction("pairRequest") { (id: String, method: String, path: String, body: String, timeout: Int) throws -> [String: Any] in
      self.lock.lock(); let pairing = self.pairings[id]; self.lock.unlock()
      guard let pairing else { throw failed() }
      let response = try pairing.request(method, path: path, jsonBody: body, timeoutMs: timeout)
      return ["status": response.status(), "body": response.body()]
    }
    AsyncFunction("closePairing") { (id: String) throws in
      self.lock.lock(); let stream = self.pairings.removeValue(forKey: id); self.lock.unlock()
      if let stream { try stream.close() }
    }
    AsyncFunction("openSocket") { (options: [String: Any], promise: Promise) in
      guard let requestId = options["requestId"] as? String, !requestId.isEmpty else { promise.reject(failed()); return }
      let op = PenbridgeNewOp()!
      self.lock.lock(); let refused = self.destroyed || self.opens[requestId] != nil
      if !refused { self.opens[requestId] = op }; self.lock.unlock()
      if refused { promise.reject(failed()); return }
      DispatchQueue.global(qos: .utility).async {
        defer { self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock() }
        do {
          let (identity, target, service, timeout) = try self.node(options)
          guard let path = options["path"] as? String else { throw failed() }
          let socket = try op.openSocket(identity, node: target, service: service, path: path, timeoutMs: timeout)
          let id = UUID().uuidString
          self.lock.lock(); let dead = self.destroyed; if !dead { self.sockets[id] = socket }; self.lock.unlock()
          if dead { try? socket.close(1000, reason: "destroyed"); throw failed() }
          DispatchQueue.global(qos: .utility).async { self.read(socket, id: id) }
          self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock()
          promise.resolve(id)
        } catch {
          self.lock.lock(); if self.opens[requestId] === op { self.opens.removeValue(forKey: requestId) }; self.lock.unlock()
          let (code, message) = openFailure(error)
          promise.reject(code, message)
        }
      }
    }
    AsyncFunction("sendText") { (id: String, text: String) throws in
      self.lock.lock(); let socket = self.sockets[id]; self.lock.unlock()
      guard let socket else { throw failed() }; try socket.sendText(text)
    }
    AsyncFunction("closeSocket") { (id: String, code: Int, reason: String) throws in
      self.lock.lock(); let socket = self.sockets[id]; self.lock.unlock()
      if let socket { try socket.close(code, reason: reason) }
    }
    OnDestroy {
      self.lock.lock(); self.destroyed = true; let opens = Array(self.opens.values); self.opens.removeAll(); let sockets = Array(self.sockets.values); let pairings = Array(self.pairings.values); self.sockets.removeAll(); self.pairings.removeAll(); self.lock.unlock()
      for op in opens { op.cancel() }
      DispatchQueue.global(qos: .utility).async {
        for socket in sockets { try? socket.close(1001, reason: "module destroyed") }
        for stream in pairings { try? stream.close() }
      }
    }
  }
  private func read(_ socket: PenbridgeSocket, id: String) {
    do {
      while true {
        var error: NSError?
        let text = socket.recvText(&error)
        if let error { throw error }
        sendEvent("onSocketMessage", ["socketId": id, "text": text])
      }
    } catch {
      let message = error.localizedDescription
      let fields = message.split(separator: ":", maxSplits: 2, omittingEmptySubsequences: false)
      let clean = fields.count == 3 && fields[0] == "closed" && Int(fields[1]) != nil
      var event: [String: Any] = ["socketId": id, "code": clean ? Int(fields[1])! : 1006, "reason": clean ? String(fields[2]) : "", "clean": clean]
      if !clean { event["error"] = message }
      lock.lock(); sockets.removeValue(forKey: id); let dead = destroyed; lock.unlock()
      if !dead { sendEvent("onSocketClose", event) }
    }
  }
}
