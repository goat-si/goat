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
  let id: MobileIdentity?
  if secret.count == 64 {
    id = PenbridgeMakeIdentityFromSecret(secret, &error)
  } else {
    id = PenbridgeMakeIdentity(secret, &error)
  }
  guard let id else { throw error ?? failed() }
  return id
}
private func failed(_ message: String = "invalid native Pen result") -> NSError {
  NSError(domain: "GoatPen", code: 1, userInfo: [NSLocalizedDescriptionKey: message])
}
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

private final class AccountRoomBridgeListener: NSObject, PenbridgeAccountRoomListenerProtocol {
  private weak var module: GoatPenModule?
  private let roomId: String

  init(module: GoatPenModule, roomId: String) {
    self.module = module
    self.roomId = roomId
  }

  func onPresence(_ snapshotJSON: String?) {
    module?.emitAccountRoomEvent("onAccountRoomPresence", payload: ["roomId": roomId, "snapshotJson": snapshotJSON ?? "{}"])
  }

  func onState(_ state: String?) {
    module?.emitAccountRoomEvent("onAccountRoomState", payload: ["roomId": roomId, "state": state ?? ""])
  }

  func onError(_ message: String?) {
    module?.emitAccountRoomEvent("onAccountRoomError", payload: ["roomId": roomId, "message": message ?? ""])
  }
}

private final class PhoneAdmissionBridgeListener: NSObject, PenbridgePhoneAdmissionListenerProtocol {
  private weak var module: GoatPenModule?
  private let admissionId: String

  init(module: GoatPenModule, admissionId: String) {
    self.module = module
    self.admissionId = admissionId
  }

  func onQueued(_ queuedJSON: String?) {
    module?.emitAccountRoomEvent("onPhoneAdmissionQueued", payload: ["admissionId": admissionId, "queuedJson": queuedJSON ?? "{}"])
  }

  func onAdmitted(_ admittedJSON: String?) {
    module?.finishPhoneAdmission(admissionId)
    module?.emitAccountRoomEvent("onPhoneAdmissionAdmitted", payload: ["admissionId": admissionId, "admittedJson": admittedJSON ?? "{}"])
  }

  func onDenied(_ reason: String?) {
    module?.finishPhoneAdmission(admissionId)
    module?.emitAccountRoomEvent("onPhoneAdmissionDenied", payload: ["admissionId": admissionId, "reason": reason ?? "admission_denied"])
  }

  func onError(_ code: String?) {
    module?.finishPhoneAdmission(admissionId)
    module?.emitAccountRoomEvent("onPhoneAdmissionError", payload: ["admissionId": admissionId, "code": code ?? "admission_failed"])
  }
}

public class GoatPenModule: Module {
  private let lock = NSLock()
  private let ioQueue = DispatchQueue(label: "si.goat.mobile.pen.io", qos: .utility, attributes: .concurrent)
  private let batchQueue = DispatchQueue(label: "si.goat.mobile.pen.batch", qos: .utility)
  private var sockets: [String: PenbridgeSocket] = [:]
  private var sendQueues: [String: DispatchQueue] = [:]
  private var pairings: [String: PenbridgePairing] = [:]
  private var opens: [String: PenbridgeOp] = [:]
  private var accountRooms: [String: PenbridgeAccountRoom] = [:]
  private var phoneAdmissions: [String: PenbridgePhoneAdmission] = [:]
  private var sleepIngresses: [String: PenbridgeSleepIngress] = [:]
  private var mediaProxy: PenbridgeMediaProxy?
  private var destroyed = false
  private let lanDiscovery = PenLANDiscovery()
  private let networkPath = PenNetworkPath()

  // Inbound frame coalescing (2 ms window, 64 frames, 256 KiB); only touched on `batchQueue`.
  private lazy var batcher = InboundBatcher<String, String>(
    schedule: InboundBatcher<String, String>.dispatch(on: batchQueue),
    deliver: { [weak self] id, texts in self?.deliver(id: id, texts: texts) }
  )

  private func isDestroyed() -> Bool {
    lock.lock(); defer { lock.unlock() }
    return destroyed
  }

  fileprivate func emitAccountRoomEvent(_ name: String, payload: [String: Any]) {
    lock.lock()
    let dead = destroyed
    lock.unlock()
    if !dead {
      sendEvent(name, payload)
    }
  }

  private func intOption(_ options: [String: Any], _ key: String, defaultValue: Int? = nil) throws -> Int {
    if let n = options[key] as? Int { return n }
    if let n = options[key] as? NSNumber { return n.intValue }
    if let d = defaultValue { return d }
    throw failed("missing integer option \(key)")
  }

  private func int64Option(_ options: [String: Any], _ key: String) throws -> Int64 {
    if let n = options[key] as? Int64 { return n }
    if let n = options[key] as? Int { return Int64(n) }
    if let n = options[key] as? NSNumber { return n.int64Value }
    throw failed("missing int64 option \(key)")
  }

  private func ensureMediaProxy() throws -> PenbridgeMediaProxy {
    lock.lock()
    if destroyed {
      lock.unlock()
      throw failed("module destroyed")
    }
    if let existing = mediaProxy {
      lock.unlock()
      return existing
    }
    lock.unlock()
    var error: NSError?
    guard let created = PenbridgeNewMediaProxy(&error) else {
      throw error ?? failed("failed to start media proxy")
    }
    lock.lock()
    if destroyed {
      lock.unlock()
      try? created.close()
      throw failed("module destroyed")
    }
    if let existing = mediaProxy {
      lock.unlock()
      try? created.close()
      return existing
    }
    mediaProxy = created
    lock.unlock()
    return created
  }

  private func node(_ options: [String: Any]) throws -> (MobileIdentity, MobileNode, String, Int) {
    // a JS number arrives as a Double or NSNumber, never a Swift Int: timeoutMs goes through intOption
    guard let secret = options["noiseKey"] as? String, let nodeId = options["nodeId"] as? String,
      let noise = options["noisePub"] as? String, let relays = options["relays"] as? [String],
      let service = options["service"] as? String else { throw failed("missing Pen node option") }
    let timeout = try intOption(options, "timeoutMs")
    let identity = try makeIdentity(decodeKey(secret))
    // Direct candidates come from LAN discovery (the first call starts it), from the machine's pairing QR v2 (options
    // "direct", CONTRACT v1.7) and from what the node itself told this phone on an earlier session (penbridge's cache,
    // contract "Direct addresses"); Go drops any that cannot be dialed and the relays stay in the race. A machine paired
    // from a relay-less QR has no relays and only these.
    lanDiscovery.start()
    let direct = (options["direct"] as? [String]) ?? []
    let hints = ([lanDiscovery.candidates(for: nodeId)] + direct).joined(separator: "\n")
    var error: NSError?
    guard let target = PenbridgeNodeWithDirectHints(nodeId, noise, hints, relays.joined(separator: "\n"), &error) else { throw error ?? failed() }
    return (identity, target, service, timeout)
  }

  fileprivate func finishPhoneAdmission(_ admissionId: String) {
    lock.lock()
    phoneAdmissions.removeValue(forKey: admissionId)
    lock.unlock()
  }

  public func definition() -> ModuleDefinition {
    Name("GoatPen")
    Events("onSocketMessage", "onSocketMessages", "onSocketClose", "onAccountRoomPresence", "onAccountRoomState", "onAccountRoomError", "onNetworkPathChanged", "onPhoneAdmissionQueued", "onPhoneAdmissionAdmitted", "onPhoneAdmissionDenied", "onPhoneAdmissionError")
    OnCreate {
      // Caches is not backed up and may be purged by the system: the entries are only hints.
      if let caches = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first {
        PenbridgeSetDirectAddrCacheFile(caches.appendingPathComponent("goat-pen-direct-addrs.json").path)
      }
      self.lanDiscovery.startIfUsedBefore()
      // Part 8 TS-4: VPN and Tailscale changes for the direct-versus-relay re-race (JS debounces and bounds it).
      self.networkPath.start { [weak self] summary, satisfied in
        self?.emitAccountRoomEvent("onNetworkPathChanged", payload: ["summary": summary, "satisfied": satisfied])
      }
    }
    AsyncFunction("networkPathSummary") { () -> String? in
      self.networkPath.current()
    }
    AsyncFunction("localTailnet") { () -> Bool in
      PenbridgeLocalTailnet()
    }
    AsyncFunction("forgetRelayWinners") { () in
      PenbridgeForgetRelayWinners()
    }
    AsyncFunction("forgetNodeRelayWinner") { (nodeId: String) in
      PenbridgeForgetNodeRelayWinner(nodeId)
    }
    AsyncFunction("socketPath") { (id: String) -> String in
      self.lock.lock(); let socket = self.sockets[id]; self.lock.unlock()
      return socket?.path() ?? ""
    }
    AsyncFunction("allowedRelays") { () -> [String] in
      MobileAllowedRelays().split(separator: "\n").map(String.init)
    }
    AsyncFunction("penChannel") { () -> String in
      PenbridgeChannel()
    }
    AsyncFunction("normalizePenDeviceName") { (raw: String) -> String in
      PenbridgeNormalizePenDeviceName(raw)
    }
    AsyncFunction("signDeviceStartProof") { (noiseKey: String, name: String) throws -> String in
      let identity = try makeIdentity(decodeKey(noiseKey))
      var error: NSError?
      let proof = PenbridgeSignDeviceStartProof(identity, name, &error)
      if let error { throw error }
      return proof
    }
    AsyncFunction("signDevicePollProof") { (noiseKey: String, deviceCode: String) throws -> String in
      let identity = try makeIdentity(decodeKey(noiseKey))
      var error: NSError?
      let proof = PenbridgeSignDevicePollProof(identity, deviceCode, &error)
      if let error { throw error }
      return proof
    }
    AsyncFunction("verifyLoginToken") { (noiseKey: String, loginUrl: String, provider: String, keysJson: String, tokenJson: String, nowUnixSec: Int64) throws -> String in
      let identity = try makeIdentity(decodeKey(noiseKey))
      var error: NSError?
      let verified = PenbridgeVerifyLoginToken(identity, loginUrl, provider, keysJson, tokenJson, nowUnixSec, &error)
      if let error { throw error }
      return verified
    }
    AsyncFunction("requestPhoneAccountAdmission") { (options: [String: Any]) throws -> String in
      guard let noiseKey = options["noiseKey"] as? String,
        let nodeId = options["nodeId"] as? String,
        let noisePub = options["noisePub"] as? String,
        let relays = options["relays"] as? [String],
        let assertionJson = options["assertionJson"] as? String,
        let phoneName = options["phoneName"] as? String else { throw failed("missing phone admission options") }
      let platform = (options["platform"] as? String) ?? "ios"
      let appVersion = (options["appVersion"] as? String) ?? ""
      let timeoutMs = try self.intOption(options, "timeoutMs", defaultValue: 300000)
      let direct = (options["direct"] as? [String]) ?? []
      let identity = try makeIdentity(decodeKey(noiseKey))
      var nodeErr: NSError?
      guard let target = PenbridgeNodeWithDirectHints(nodeId, noisePub, direct.joined(separator: "\n"), relays.joined(separator: "\n"), &nodeErr) else {
        throw nodeErr ?? failed("invalid target node")
      }
      let admissionId = UUID().uuidString
      let listener = PhoneAdmissionBridgeListener(module: self, admissionId: admissionId)
      var error: NSError?
      guard let adm = PenbridgeRequestPhoneAccountAdmission(identity, target, assertionJson, phoneName, platform, appVersion, timeoutMs, listener, &error) else {
        throw error ?? failed("failed to start phone admission")
      }
      self.lock.lock()
      let dead = self.destroyed
      if !dead { self.phoneAdmissions[admissionId] = adm }
      self.lock.unlock()
      if dead {
        adm.cancel()
        throw failed("module destroyed")
      }
      return admissionId
    }
    AsyncFunction("cancelPhoneAccountAdmission") { (admissionId: String) in
      self.lock.lock(); let adm = self.phoneAdmissions.removeValue(forKey: admissionId); self.lock.unlock()
      adm?.cancel()
    }
    AsyncFunction("forgetDirectAddrs") { (nodeId: String) in
      PenbridgeForgetDirectAddrs(nodeId)
    }
    AsyncFunction("clearDirectAddrs") { () in
      PenbridgeClearDirectAddrs()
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
    AsyncFunction("signPubFromKey") { (key: String) throws -> String in
      try makeIdentity(decodeKey(key)).signPub()
    }
    AsyncFunction("cancelOpen") { (requestId: String) in
      self.lock.lock(); let op = self.opens[requestId]; self.lock.unlock(); op?.cancel()
    }
    AsyncFunction("evictPenTunnelSessions") { () -> Int in
      PenbridgeEvictTunnelSessions()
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
          let keepPartial = (options["keepPartial"] as? Bool) ?? false
          let appendOn206 = (options["appendOn206"] as? Bool) ?? false
          let result = try op.fetch(toSinkResume: identity, node: target, service: service, method: method, path: path, headersJSON: headersJSON, sinkPath: normalizeFilePath(rawSinkPath), maxBytes: maxBytes, timeoutMs: timeout, keepPartial: keepPartial, appendOn206: appendOn206)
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

    AsyncFunction("registerMediaProxyRoute") { (options: [String: Any], promise: Promise) in
      self.ioQueue.async {
        do {
          let (identity, target, service, _) = try self.node(options)
          guard let path = options["path"] as? String else { throw failed() }
          let proxy = try self.ensureMediaProxy()
          var error: NSError?
          let url = proxy.registerRoute(identity, node: target, service: service, reqPath: path, error: &error)
          if let error { throw error }
          promise.resolve(url)
        } catch {
          let (code, message) = openFailure(error)
          promise.reject(code, message)
        }
      }
    }
    AsyncFunction("unregisterMediaProxyRoute") { (routeUrl: String) in
      self.lock.lock()
      let proxy = self.mediaProxy
      self.lock.unlock()
      proxy?.unregisterRoute(routeUrl)
    }

    // Account Room
    AsyncFunction("subscribeAccountRoom") { (options: [String: Any]) throws -> String in
      guard let noiseKey = options["noiseKey"] as? String,
        let accountId = options["accountId"] as? String,
        let roomKeyStr = options["roomKey"] as? String,
        let relayUrl = options["relayUrl"] as? String else { throw failed("missing account room options") }
      let entitlement = (options["entitlement"] as? String) ?? ""
      let identity = try makeIdentity(decodeKey(noiseKey))
      let roomKey = try decodeKey(roomKeyStr)
      let roomId = UUID().uuidString
      let listener = AccountRoomBridgeListener(module: self, roomId: roomId)
      var error: NSError?
      guard let room = PenbridgeSubscribeAccountRoom(identity, accountId, roomKey, relayUrl, entitlement, listener, &error) else {
        throw error ?? failed("failed to subscribe account room")
      }
      self.lock.lock()
      let dead = self.destroyed
      if !dead { self.accountRooms[roomId] = room }
      self.lock.unlock()
      if dead {
        room.stop()
        throw failed("module destroyed")
      }
      return roomId
    }
    AsyncFunction("subscribeChannelAccountRoom") { (options: [String: Any]) throws -> String in
      guard let noiseKey = options["noiseKey"] as? String,
        let accountId = options["accountId"] as? String,
        let roomKeyStr = options["roomKey"] as? String,
        let relayUrl = options["relayUrl"] as? String else { throw failed("missing account room options") }
      let epoch = (options["epoch"] as? NSNumber)?.int64Value ?? 1
      let entitlement = (options["entitlement"] as? String) ?? ""
      let identity = try makeIdentity(decodeKey(noiseKey))
      let roomKey = try decodeKey(roomKeyStr)
      let roomId = UUID().uuidString
      let listener = AccountRoomBridgeListener(module: self, roomId: roomId)
      var error: NSError?
      guard let room = PenbridgeSubscribeChannelAccountRoom(identity, accountId, roomKey, epoch, relayUrl, entitlement, listener, &error) else {
        throw error ?? failed("failed to subscribe channel account room")
      }
      self.lock.lock()
      let dead = self.destroyed
      if !dead { self.accountRooms[roomId] = room }
      self.lock.unlock()
      if dead {
        room.stop()
        throw failed("module destroyed")
      }
      return roomId
    }
    AsyncFunction("publishAccountRoomPresence") { (roomId: String, nodeId: String, name: String, online: Bool, relay: String, promise: Promise) in
      self.lock.lock(); let room = self.accountRooms[roomId]; self.lock.unlock()
      guard let room else { promise.reject("ERR_PEN_ACCOUNT_ROOM", "unknown account room"); return }
      self.ioQueue.async {
        do {
          try room.publishPresence(nodeId, name: name, online: online, relay: relay)
          promise.resolve(nil)
        } catch {
          promise.reject("ERR_PEN_ACCOUNT_ROOM", error.localizedDescription)
        }
      }
    }
    AsyncFunction("updateAccountRoomNetworkState") { (roomId: String, state: String) throws in
      self.lock.lock(); let room = self.accountRooms[roomId]; self.lock.unlock()
      guard let room else { throw failed("unknown account room") }
      try room.updateNetworkState(state)
    }
    AsyncFunction("accountRoomSnapshot") { (roomId: String) throws -> String in
      self.lock.lock(); let room = self.accountRooms[roomId]; self.lock.unlock()
      guard let room else { throw failed("unknown account room") }
      return room.snapshotJSON()
    }
    AsyncFunction("stopAccountRoom") { (roomId: String) in
      self.lock.lock(); let room = self.accountRooms.removeValue(forKey: roomId); self.lock.unlock()
      room?.stop()
    }

    // Push Registration & Silent Badge Sync
    AsyncFunction("registerPushDevice") { (options: [String: Any], promise: Promise) in
      self.ioQueue.async {
        do {
          guard let noiseKey = options["noiseKey"] as? String,
            let baseUrl = options["baseUrl"] as? String,
            let accountId = options["accountId"] as? String,
            let deviceId = options["deviceId"] as? String,
            let platform = options["platform"] as? String,
            let pushToken = options["pushToken"] as? String else { throw failed("missing push register options") }
          let environment = (options["environment"] as? String) ?? ""
          let entitlement = (options["entitlement"] as? String) ?? ""
          let timeoutMs = try self.intOption(options, "timeoutMs", defaultValue: 15000)
          let identity = try makeIdentity(decodeKey(noiseKey))
          var error: NSError?
          guard let reg = PenbridgeRegisterPushDevice(identity, baseUrl, accountId, deviceId, platform, pushToken, environment, entitlement, timeoutMs, &error) else {
            throw error ?? failed("push registration failed")
          }
          promise.resolve([
            "deviceId": reg.deviceID(),
            "statusCode": reg.statusCode(),
            "registered": reg.registered(),
            "registeredAtMs": reg.registeredAtMs(),
          ])
        } catch {
          promise.reject("ERR_PEN_PUSH", error.localizedDescription)
        }
      }
    }
    AsyncFunction("unregisterPushDevice") { (options: [String: Any], promise: Promise) in
      self.ioQueue.async {
        do {
          guard let noiseKey = options["noiseKey"] as? String,
            let baseUrl = options["baseUrl"] as? String,
            let accountId = options["accountId"] as? String,
            let deviceId = options["deviceId"] as? String else { throw failed("missing push unregister options") }
          let entitlement = (options["entitlement"] as? String) ?? ""
          let timeoutMs = try self.intOption(options, "timeoutMs", defaultValue: 15000)
          let identity = try makeIdentity(decodeKey(noiseKey))
          var error: NSError?
          if !PenbridgeUnregisterPushDevice(identity, baseUrl, accountId, deviceId, entitlement, timeoutMs, &error) {
            throw error ?? failed("push unregistration failed")
          }
          promise.resolve(nil)
        } catch {
          promise.reject("ERR_PEN_PUSH", error.localizedDescription)
        }
      }
    }
    AsyncFunction("encodeSilentBadgeSync") { (options: [String: Any]) throws -> String in
      guard let accountId = options["accountId"] as? String else { throw failed("missing accountId") }
      let unreadCount = try self.intOption(options, "unreadCount")
      let needsYouCount = try self.intOption(options, "needsYouCount")
      let seq = try self.int64Option(options, "seq")
      let sentAtMs = try self.int64Option(options, "sentAtMs")
      var error: NSError?
      let encoded = PenbridgeEncodeSilentBadgeSync(accountId, unreadCount, needsYouCount, seq, sentAtMs, &error)
      if let error { throw error }
      return encoded
    }
    AsyncFunction("decodeSilentBadgeSync") { (rawJson: String) throws -> [String: Any] in
      var error: NSError?
      guard let badge = PenbridgeDecodeSilentBadgeSync(rawJson, &error) else {
        throw error ?? failed("invalid silent badge sync")
      }
      return [
        "accountId": badge.accountID(),
        "unreadCount": badge.unreadCount(),
        "needsYouCount": badge.needsYouCount(),
        "totalCount": badge.totalCount(),
        "seq": badge.seq(),
        "sentAtMs": badge.sentAtMs(),
        "silent": badge.silent(),
      ]
    }

    // Sleep Ingress (P-256 + Relay-Hosted Sealed Queue)
    AsyncFunction("createSleepIngress") { (maxDepth: Int, maxPayload: Int) throws -> [String: String] in
      var error: NSError?
      guard let ingress = PenbridgeCreateSleepIngress(maxDepth, maxPayload, &error) else {
        throw error ?? failed("failed to create sleep ingress")
      }
      guard let privKey = ingress.privateKey() else {
        ingress.stop()
        throw failed("missing sleep ingress private key")
      }
      let publicKey = ingress.publicKeyBase64()
      let handleId = UUID().uuidString
      self.lock.lock()
      let dead = self.destroyed
      if !dead { self.sleepIngresses[handleId] = ingress }
      self.lock.unlock()
      if dead {
        ingress.stop()
        throw failed("module destroyed")
      }
      return ["handleId": handleId, "publicKey": publicKey, "privateKey": encodeKey(privKey)]
    }
    AsyncFunction("restoreSleepIngress") { (privateKey: String, maxDepth: Int, maxPayload: Int) throws -> [String: String] in
      let privData = try decodeKey(privateKey)
      var error: NSError?
      guard let ingress = PenbridgeRestoreSleepIngress(privData, maxDepth, maxPayload, &error) else {
        throw error ?? failed("failed to restore sleep ingress")
      }
      let publicKey = ingress.publicKeyBase64()
      let handleId = UUID().uuidString
      self.lock.lock()
      let dead = self.destroyed
      if !dead { self.sleepIngresses[handleId] = ingress }
      self.lock.unlock()
      if dead {
        ingress.stop()
        throw failed("module destroyed")
      }
      return ["handleId": handleId, "publicKey": publicKey]
    }
    AsyncFunction("addSleepIngressTrustedSender") { (handleId: String, ed25519Pub: String) throws in
      self.lock.lock(); let ingress = self.sleepIngresses[handleId]; self.lock.unlock()
      guard let ingress else { throw failed("unknown sleep ingress handle") }
      try ingress.addTrustedSender(try decodeKey(ed25519Pub))
    }
    AsyncFunction("setSleepIngressRequireAuth") { (handleId: String, require: Bool) throws in
      self.lock.lock(); let ingress = self.sleepIngresses[handleId]; self.lock.unlock()
      guard let ingress else { throw failed("unknown sleep ingress handle") }
      try ingress.setRequireAuth(require)
    }
    AsyncFunction("enqueueSleepIngressEnvelope") { (handleId: String, envelope: String) throws in
      self.lock.lock(); let ingress = self.sleepIngresses[handleId]; self.lock.unlock()
      guard let ingress else { throw failed("unknown sleep ingress handle") }
      try ingress.enqueueEncrypted(try decodeKey(envelope))
    }
    AsyncFunction("openSleepIngressEnvelope") { (handleId: String, envelope: String) throws -> String in
      self.lock.lock(); let ingress = self.sleepIngresses[handleId]; self.lock.unlock()
      guard let ingress else { throw failed("unknown sleep ingress handle") }
      let plaintext = try ingress.openEnvelopeBase64(envelope)
      return encodeKey(plaintext)
    }
    AsyncFunction("drainSleepIngress") { (handleId: String) throws -> String in
      self.lock.lock(); let ingress = self.sleepIngresses[handleId]; self.lock.unlock()
      guard let ingress else { throw failed("unknown sleep ingress handle") }
      var error: NSError?
      let raw = ingress.drainJSON(&error)
      if let error { throw error }
      return raw
    }
    AsyncFunction("sleepIngressAckVersion") { () -> Int in 2 }
    AsyncFunction("exportSleepIngressState") { (handleId: String) throws -> String in
      self.lock.lock(); let ingress = self.sleepIngresses[handleId]; self.lock.unlock()
      guard let ingress else { throw failed("unknown sleep ingress handle") }
      return encodeKey(try ingress.exportState())
    }
    AsyncFunction("setSleepIngressLeaseDuration") { (handleId: String, durationMs: Int) throws in
      self.lock.lock(); let ingress = self.sleepIngresses[handleId]; self.lock.unlock()
      guard let ingress else { throw failed("unknown sleep ingress handle") }
      try ingress.setRelayLeaseDuration(durationMs)
    }
    AsyncFunction("releaseSleepIngressLease") { (handleId: String, digest: String) throws in
      self.lock.lock(); let ingress = self.sleepIngresses[handleId]; self.lock.unlock()
      guard let ingress else { throw failed("unknown sleep ingress handle") }
      try ingress.releaseRelayLease(digest)
    }
    AsyncFunction("pullSleepIngressFromRelay") { (options: [String: Any], promise: Promise) in
      self.ioQueue.async {
        do {
          guard let handleId = options["handleId"] as? String,
            let noiseKey = options["noiseKey"] as? String,
            let baseUrl = options["baseUrl"] as? String,
            let accountId = options["accountId"] as? String,
            let deviceId = options["deviceId"] as? String else { throw failed("missing sleep ingress pull options") }
          self.lock.lock(); let ingress = self.sleepIngresses[handleId]; self.lock.unlock()
          guard let ingress else { throw failed("unknown sleep ingress handle") }
          let cursor = (options["cursor"] as? String) ?? ""
          let limit = try self.intOption(options, "limit", defaultValue: 0)
          let autoAck = (options["autoAck"] as? Bool) ?? false
          let timeoutMs = try self.intOption(options, "timeoutMs", defaultValue: 15000)
          let identity = try makeIdentity(decodeKey(noiseKey))
          var error: NSError?
          let raw = PenbridgePullSleepIngressFromRelayJSON(ingress, identity, baseUrl, accountId, deviceId, cursor, limit, autoAck, timeoutMs, &error)
          if let error { throw error }
          promise.resolve(raw)
        } catch {
          promise.reject("ERR_PEN_SLEEP_INGRESS", error.localizedDescription)
        }
      }
    }
    AsyncFunction("ackSleepIngressRelay") { (options: [String: Any], promise: Promise) in
      self.ioQueue.async {
        do {
          guard let noiseKey = options["noiseKey"] as? String,
            let baseUrl = options["baseUrl"] as? String,
            let accountId = options["accountId"] as? String,
            let deviceId = options["deviceId"] as? String,
            let ackIdsCsv = options["ackIdsCsv"] as? String else { throw failed("missing sleep ingress ack options") }
          let timeoutMs = try self.intOption(options, "timeoutMs", defaultValue: 15000)
          let identity = try makeIdentity(decodeKey(noiseKey))
          var error: NSError?
          if !PenbridgeAckSleepIngressRelay(identity, baseUrl, accountId, deviceId, ackIdsCsv, timeoutMs, &error) {
            throw error ?? failed("sleep ingress ack failed")
          }
          promise.resolve(nil)
        } catch {
          promise.reject("ERR_PEN_SLEEP_INGRESS", error.localizedDescription)
        }
      }
    }
    AsyncFunction("ackSleepIngressRelayV2") { (options: [String: Any], promise: Promise) in
      self.ioQueue.async {
        do {
          guard let handleId = options["handleId"] as? String,
            let noiseKey = options["noiseKey"] as? String,
            let baseUrl = options["baseUrl"] as? String,
            let accountId = options["accountId"] as? String,
            let deviceId = options["deviceId"] as? String,
            let ackIdsCsv = options["ackIdsCsv"] as? String else { throw failed("missing sleep ingress ack options") }
          self.lock.lock(); let ingress = self.sleepIngresses[handleId]; self.lock.unlock()
          guard let ingress else { throw failed("unknown sleep ingress handle") }
          let timeoutMs = try self.intOption(options, "timeoutMs", defaultValue: 15000)
          let identity = try makeIdentity(decodeKey(noiseKey))
          var error: NSError?
          if !PenbridgeAckSleepIngressRelayV2(ingress, identity, baseUrl, accountId, deviceId, ackIdsCsv, timeoutMs, &error) {
            throw error ?? failed("sleep ingress ack failed")
          }
          promise.resolve(nil)
        } catch {
          promise.reject("ERR_PEN_SLEEP_INGRESS", error.localizedDescription)
        }
      }
    }
    AsyncFunction("postSealedSleepEnvelope") { (options: [String: Any], promise: Promise) in
      self.ioQueue.async {
        do {
          guard let noiseKey = options["noiseKey"] as? String,
            let baseUrl = options["baseUrl"] as? String,
            let accountId = options["accountId"] as? String,
            let deviceId = options["deviceId"] as? String,
            let envelope = options["envelope"] as? String else { throw failed("missing sleep ingress post options") }
          let timeoutMs = try self.intOption(options, "timeoutMs", defaultValue: 15000)
          let identity = try makeIdentity(decodeKey(noiseKey))
          let envData = try decodeKey(envelope)
          var error: NSError?
          let raw = PenbridgePostSealedSleepEnvelopeJSON(identity, baseUrl, accountId, deviceId, envData, timeoutMs, &error)
          if let error { throw error }
          promise.resolve(raw)
        } catch {
          promise.reject("ERR_PEN_SLEEP_INGRESS", error.localizedDescription)
        }
      }
    }
    AsyncFunction("sealSleepEnvelope") { (recipientPub: String, plaintext: String) throws -> String in
      var error: NSError?
      guard let sealed = PenbridgeSealSleepEnvelope(try decodeKey(recipientPub), try decodeKey(plaintext), &error) else {
        throw error ?? failed("failed to seal sleep envelope")
      }
      return encodeKey(sealed)
    }
    AsyncFunction("sealSleepEnvelopeSigned") { (recipientPub: String, noiseKey: String, plaintext: String) throws -> String in
      let sender = try makeIdentity(decodeKey(noiseKey))
      var error: NSError?
      guard let sealed = PenbridgeSealSleepEnvelopeSigned(try decodeKey(recipientPub), sender, try decodeKey(plaintext), &error) else {
        throw error ?? failed("failed to seal signed sleep envelope")
      }
      return encodeKey(sealed)
    }
    AsyncFunction("stopSleepIngress") { (handleId: String) in
      self.lock.lock(); let ingress = self.sleepIngresses.removeValue(forKey: handleId); self.lock.unlock()
      ingress?.stop()
    }

    OnDestroy {
      self.lock.lock()
      self.destroyed = true
      let opens = Array(self.opens.values); self.opens.removeAll()
      let sockets = Array(self.sockets.values); self.sockets.removeAll()
      self.sendQueues.removeAll()
      let pairings = Array(self.pairings.values); self.pairings.removeAll()
      let rooms = Array(self.accountRooms.values); self.accountRooms.removeAll()
      let admissions = Array(self.phoneAdmissions.values); self.phoneAdmissions.removeAll()
      let ingresses = Array(self.sleepIngresses.values); self.sleepIngresses.removeAll()
      let proxy = self.mediaProxy; self.mediaProxy = nil
      self.lock.unlock()
      self.lanDiscovery.stop()
      self.networkPath.stop()
      self.batchQueue.async { self.batcher.reset() }
      for op in opens { op.cancel() }
      for adm in admissions { adm.cancel() }
      self.ioQueue.async {
        for socket in sockets { try? socket.close(1001, reason: "module destroyed") }
        for stream in pairings { try? stream.close() }
        for room in rooms { room.stop() }
        for ingress in ingresses { ingress.stop() }
        try? proxy?.close()
      }
    }
  }

  // Inbound frames go through the batcher: an idle stream's frame reaches JS at once, a burst within 2 ms goes as one
  // onSocketMessages event (InboundBatcher).
  private func enqueueMessage(id: String, text: String) {
    let byteCount = text.utf8.count
    batchQueue.async { [weak self] in
      guard let self, !self.isDestroyed() else { return }
      self.batcher.enqueue(id, text, bytes: byteCount)
    }
  }

  // On `batchQueue` (the batcher's deliver).
  private func deliver(id: String, texts: [String]) {
    guard !isDestroyed() else { return }
    if texts.count == 1, let single = texts.first {
      sendEvent("onSocketMessage", ["socketId": id, "text": single])
    } else {
      sendEvent("onSocketMessages", ["socketId": id, "texts": texts])
    }
  }

  private func flushAndClearBatch(id: String) {
    batchQueue.sync { self.batcher.finish(id) }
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
