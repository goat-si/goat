import CryptoKit
import ExpoModulesCore
import Foundation
import GoatNativeControls
import GoatPen
import LocalAuthentication
import Security
import UIKit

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

public class GoatPenModule: Module {
  /// Hands one socket's inbound frames to a native sink (the Rust client core, PRD Part 12 P12-9) before they are
  /// queued for JavaScript. Without a registered sink nothing changes. False when another sink holds the socket.
  @discardableResult
  public static func registerSocketIngress(_ socketId: String, sink: any NativeFrameSink) -> Bool {
    NativeFrameIngress.shared.register(socketId: socketId, sink: sink)
  }

  /// Stops handing the socket's frames to its sink; false when none was registered.
  @discardableResult
  public static func unregisterSocketIngress(_ socketId: String) -> Bool {
    NativeFrameIngress.shared.unregister(socketId: socketId)
  }

  private let lock = NSLock()
  private let ioQueue = DispatchQueue(label: "si.goat.mobile.pen.io", qos: .utility, attributes: .concurrent)
  private let batchQueue = DispatchQueue(label: "si.goat.mobile.pen.batch", qos: .utility)
  private var sockets: [String: PenbridgeSocket] = [:]
  private var sendQueues: [String: DispatchQueue] = [:]
  private var pairings: [String: PenbridgePairing] = [:]
  private var opens: [String: PenbridgeOp] = [:]
  private var accountRooms: [String: PenbridgeAccountRoom] = [:]
  private var sleepIngresses: [String: PenbridgeSleepIngress] = [:]
  private var mediaProxy: PenbridgeMediaProxy?
  private var destroyed = false
#if targetEnvironment(simulator)
  private var simulatorApprovalSeed: Data?
#endif
  /// This module's listeners on the process-wide shell (PenShell), forwarded under GoatPen's legacy event names for
  /// older JS. LAN discovery and the path monitor themselves belong to the shell and outlive this module.
  private var shellTokens: (path: Int, lan: Int)?

  // Inbound frame coalescing (2 ms window, 64 frames, 256 KiB); only touched on `batchQueue`.
  private lazy var batcher = InboundBatcher<String, String>(
    schedule: InboundBatcher<String, String>.dispatch(on: batchQueue),
    deliver: { [weak self] id, texts in self?.deliver(id: id, texts: texts) }
  )

  private func isDestroyed() -> Bool {
    lock.lock(); defer { lock.unlock() }
    return destroyed
  }

  /// Installs Go's direct-hint owner adapter before the first Go hint use: a dial's node (node()) or a forget/clear.
  /// Go resolves the owner on that use, never at install (go/direct_share.go), so a launch whose machine sockets run on
  /// Rust and that makes no Go request installs nothing and makes no Go call.
  private func ensureDirectAddrOwner() {
    GoatPenDirectHints.installOnce()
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
    PenGoUse.shared.note("mediaProxy", transport: true)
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

  /// The owner tag of a request made with a retirable phone key (devlog 2026-12-15-mobile-retired-media-routes.md):
  /// "owner" (the key's reference, never key material) and "ownerGen" travel together or not at all.
  private func ownerTag(_ options: [String: Any]) throws -> (owner: String, gen: Int64)? {
    let owner = options["owner"]
    let gen = options["ownerGen"]
    if owner == nil && gen == nil { return nil }
    guard let name = owner as? String, !name.isEmpty, let number = gen as? NSNumber else {
      throw failed("owner and ownerGen go together")
    }
    return (owner: name, gen: number.int64Value)
  }

  private func node(_ options: [String: Any]) throws -> (MobileIdentity, MobileNode, String, Int) {
    // a JS number arrives as a Double or NSNumber, never a Swift Int: timeoutMs goes through intOption
    guard let secret = options["noiseKey"] as? String, let nodeId = options["nodeId"] as? String,
      let noise = options["noisePub"] as? String, let relays = options["relays"] as? [String],
      let service = options["service"] as? String else { throw failed("missing Pen node option") }
    let timeout = try intOption(options, "timeoutMs")
    let identity = try makeIdentity(decodeKey(secret))
    // Every Go dial (socket, pairing, HTTP, media, account admission) builds its node here: the hint owner is installed
    // first, and the shell records that Go now holds transport state (relay winners, MagicDNS answers, sessions).
    ensureDirectAddrOwner()
    PenGoUse.shared.note("dial", transport: true)
    // Direct candidates come from LAN discovery (the first call starts it), from the machine's pairing QR v2 (options
    // "direct", CONTRACT v1.7) and from what the node itself told this phone on an earlier session (penbridge's cache,
    // contract "Direct addresses"); Go drops any that cannot be dialed and the relays stay in the race. A machine paired
    // from a relay-less QR has no relays and only these.
    let direct = (options["direct"] as? [String]) ?? []
    let hints = ([PenShell.shared.lanCandidates(for: nodeId)] + direct).joined(separator: "\n")
    var error: NSError?
    guard let target = PenbridgeNodeWithDirectHints(nodeId, noise, hints, relays.joined(separator: "\n"), &error) else { throw error ?? failed() }
    return (identity, target, service, timeout)
  }

  public func definition() -> ModuleDefinition {
    Name("GoatPen")
    Events("onSocketMessage", "onSocketMessages", "onSocketClose", "onAccountRoomPresence", "onAccountRoomState", "onAccountRoomError", "onNetworkPathChanged", "onLanCandidateResolved")
    OnCreate {
      // Expo creates this module on every launch, before any JS: no Go call here (mobile Pen L1-E). The direct-hint
      // owner is installed on the first Go hint use (ensureDirectAddrOwner); LAN discovery and the path monitor belong
      // to the Go-free shell, whose events this module forwards under its legacy names for older JS.
      let shell = PenShell.shared
      shell.start(
        background: UIApplication.didEnterBackgroundNotification,
        foreground: UIApplication.willEnterForegroundNotification
      )
      let path = shell.pathEvents.add { [weak self] event in
        self?.emitAccountRoomEvent("onNetworkPathChanged", payload: ["summary": event.summary, "satisfied": event.satisfied])
      }
      // A new direct address for a node: JS runs that machine's upgrade probe (debounced in PenLANDiscovery).
      let lan = shell.lanEvents.add { [weak self] nodeId in
        self?.emitAccountRoomEvent("onLanCandidateResolved", payload: ["nodeId": nodeId])
      }
      self.lock.lock()
      self.shellTokens = (path, lan)
      self.lock.unlock()
    }
    // Expo runs an AsyncFunction without its own queue on "expo.modules.AsyncFunctionQueue": ONE serial queue shared by
    // every Expo module (SecureStore, SQLite, expo-network, FileSystem...). A Go call there that waits (a lock a dial
    // holds, a relay socket's close handshake after a background stay) holds all of them, and the app froze on
    // foreground resume until a machine connected. Every call into Go that can wait runs on ioQueue
    // (`.runOnQueue(self.ioQueue)`) or takes a Promise and dispatches to it (native-queue.test.ts).
    AsyncFunction("networkPathSummary") { () -> String? in
      PenShell.shared.pathSummary()
    }.runOnQueue(self.ioQueue)
    Function("peekAllowedRelays") { () -> [String]? in peekPenRelays() }
    // What LAN discovery knows of a node (Local Network permission, browse, resolution) for the Direct connection view.
    Function("lanCandidates") { (nodeId: String) -> String in
      PenShell.shared.lanCandidates(for: nodeId)
    }
    AsyncFunction("lanDiscoveryStatus") { (nodeId: String) -> [String: Any] in
      PenShell.shared.lanStatus(for: nodeId)
    }.runOnQueue(self.ioQueue)
    // The Go-free check (PenTailnet), same rule as pen/mobile LocalTailnet.
    AsyncFunction("localTailnet") { () -> Bool in
      PenShell.shared.localTailnet()
    }.runOnQueue(self.ioQueue)
    AsyncFunction("forgetRelayWinners") { () in
      PenbridgeForgetRelayWinners()
    }.runOnQueue(self.ioQueue)
    AsyncFunction("forgetNodeRelayWinner") { (nodeId: String) in
      PenbridgeForgetNodeRelayWinner(nodeId)
    }.runOnQueue(self.ioQueue)
    AsyncFunction("socketPath") { (id: String) -> String in
      self.lock.lock(); let socket = self.sockets[id]; self.lock.unlock()
      return socket?.path() ?? ""
    }
    AsyncFunction("allowedRelays") { () -> [String] in
      penRelayStartup.read()
    }.runOnQueue(self.ioQueue)
    AsyncFunction("forgetDirectAddrs") { (nodeId: String) in
      self.ensureDirectAddrOwner()
      PenbridgeForgetDirectAddrs(nodeId)
    }.runOnQueue(self.ioQueue)
    AsyncFunction("clearDirectAddrs") { () in
      self.ensureDirectAddrOwner()
      PenbridgeClearDirectAddrs()
    }.runOnQueue(self.ioQueue)
    AsyncFunction("forgetDirectAddrsStoredBefore") { (nodeId: String, atMs: Double) throws in
      guard atMs.isFinite, atMs >= 0, atMs < Double(Int64.max) else { throw failed("invalid direct hint cutoff") }
      self.ensureDirectAddrOwner()
      PenbridgeForgetDirectAddrsStoredBefore(nodeId, Int64(atMs))
    }.runOnQueue(self.ioQueue)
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
    // Called on every foreground resume and network change.
    AsyncFunction("evictPenTunnelSessions") { () -> Int in
      PenbridgeEvictTunnelSessions()
    }.runOnQueue(self.ioQueue)
    // Before a Rust socket's dial when this process made Go dials (mobile Pen L2-E): this key's idle Go HTTP sessions at
    // the node give their phone slots back. Marks no Go transport use of its own.
    AsyncFunction("closeIdleTunnelSessionsForNode") { (noiseKey: String, nodeId: String) throws in
      PenbridgeCloseIdleTunnelSessionsForNode(try makeIdentity(decodeKey(noiseKey)).noisePub(), nodeId)
    }.runOnQueue(self.ioQueue)
    // Owner generations of a retirable phone key (sign-out): a Go map read and an atomic load or increment, and a sweep
    // that closes the retired generation's work without waiting for it.
    AsyncFunction("penOwnerGeneration") { (owner: String) -> Double in
      Double(PenbridgePenOwnerGeneration(owner))
    }.runOnQueue(self.ioQueue)
    AsyncFunction("commitPenOwnerRetirement") { (owner: String) -> Double in
      Double(PenbridgeCommitPenOwnerRetirement(owner))
    }.runOnQueue(self.ioQueue)
    AsyncFunction("sweepPenOwner") { (owner: String, belowGen: Double) -> Int in
      PenbridgeSweepPenOwner(owner, Int64(belowGen))
    }.runOnQueue(self.ioQueue)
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
    AsyncFunction("startMobileDeviceLogin") { (options: [String: Any], promise: Promise) in
      self.ioQueue.async {
        do {
          guard let secret = options["noiseKey"] as? String else { throw failed("missing noiseKey") }
          let identity = try makeIdentity(decodeKey(secret))
          var error: NSError?
          let loginUrl = (options["loginUrl"] as? String) ?? ""
          let provider = (options["provider"] as? String) ?? "google"
          let deviceName = (options["deviceName"] as? String) ?? "iPhone"
          let timeout = try self.intOption(options, "timeoutMs", defaultValue: 15000)
          let raw = PenbridgeStartMobileDeviceLogin(identity, loginUrl, provider, deviceName, timeout, &error)
          if let error {
            promise.reject("ERR_PEN_ACCOUNT_LOGIN", error.localizedDescription)
            return
          }
          promise.resolve(raw)
        } catch {
          promise.reject("ERR_PEN_ACCOUNT_LOGIN", error.localizedDescription)
        }
      }
    }
    AsyncFunction("pollMobileDeviceToken") { (options: [String: Any], promise: Promise) in
      self.ioQueue.async {
        do {
          guard let secret = options["noiseKey"] as? String,
                let deviceCode = options["deviceCode"] as? String, !deviceCode.isEmpty else {
            throw failed("missing noiseKey or deviceCode")
          }
          let identity = try makeIdentity(decodeKey(secret))
          var error: NSError?
          let loginUrl = (options["loginUrl"] as? String) ?? ""
          let timeout = try self.intOption(options, "timeoutMs", defaultValue: 15000)
          let raw = PenbridgePollMobileDeviceToken(identity, loginUrl, deviceCode, timeout, &error)
          if let error {
            promise.reject("ERR_PEN_ACCOUNT_LOGIN", error.localizedDescription)
            return
          }
          promise.resolve(raw)
        } catch {
          promise.reject("ERR_PEN_ACCOUNT_LOGIN", error.localizedDescription)
        }
      }
    }
    AsyncFunction("requestAccountPhoneAdmit") { (options: [String: Any], promise: Promise) in
      self.ioQueue.async {
        do {
          let (identity, target, _, timeout) = try self.node(options)
          guard let assertionJson = options["assertionJson"] as? String, !assertionJson.isEmpty else {
            throw failed("missing assertionJson")
          }
          let deviceName = (options["deviceName"] as? String) ?? "iPhone"
          let platform = (options["platform"] as? String) ?? "ios"
          var error: NSError?
          let raw = PenbridgeRequestAccountPhoneAdmit(identity, target, assertionJson, deviceName, platform, timeout, &error)
          if let error {
            let (code, message) = openFailure(error)
            promise.reject(code, message)
            return
          }
          promise.resolve(raw)
        } catch {
          let (code, message) = openFailure(error)
          promise.reject(code, message)
        }
      }
    }
    AsyncFunction("fetchAccountRoomKey") { (options: [String: Any], promise: Promise) in
      self.ioQueue.async {
        do {
          let (identity, target, service, timeout) = try self.node(options)
          var error: NSError?
          let raw = PenbridgeFetchAccountRoomKey(identity, target, service, timeout, &error)
          if let error {
            let (code, message) = openFailure(error)
            promise.reject(code, message)
            return
          }
          promise.resolve(raw)
        } catch {
          let (code, message) = openFailure(error)
          promise.reject(code, message)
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
          NativeFrameIngress.shared.opened(socketId: id)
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
    AsyncFunction("sendSpeech") { (id: String, text: String, promise: Promise) in
      self.lock.lock()
      let socket = self.sockets[id]
      let sendQueue = self.sendQueues[id]
      self.lock.unlock()
      guard let socket, let sendQueue else { promise.reject(failed()); return }
      sendQueue.async {
        do {
          try socket.sendSpeech(text)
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
          let sinkPath = normalizeFilePath(rawSinkPath)
          // Tagged right before the Go call, which releases the tag on every exit.
          if let tag = try self.ownerTag(options) { try op.setOwner(tag.owner, gen: tag.gen) }
          let result = try op.fetch(toSinkResume: identity, node: target, service: service, method: method, path: path, headersJSON: headersJSON, sinkPath: sinkPath, maxBytes: maxBytes, timeoutMs: timeout, keepPartial: keepPartial, appendOn206: appendOn206)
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
          let tag = try self.ownerTag(options)
          let result: PenbridgeHTTPUploadResult
          if let rawSourcePath = options["sourcePath"] as? String {
            let sourcePath = normalizeFilePath(rawSourcePath)
            if let tag { try op.setOwner(tag.owner, gen: tag.gen) }
            result = try op.uploadFile(identity, node: target, service: service, method: method, path: path, headersJSON: headersJSON, sourcePath: sourcePath, timeoutMs: timeout)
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
            if let tag { try op.setOwner(tag.owner, gen: tag.gen) }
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
          let tag = try self.ownerTag(options)
          let proxy = try self.ensureMediaProxy()
          var error: NSError?
          let url: String
          if let tag {
            url = proxy.registerOwnedRoute(identity, node: target, service: service, reqPath: path, owner: tag.owner, gen: tag.gen, error: &error)
          } else {
            url = proxy.registerRoute(identity, node: target, service: service, reqPath: path, error: &error)
          }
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
    }.runOnQueue(self.ioQueue)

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
    }.runOnQueue(self.ioQueue)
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
    }.runOnQueue(self.ioQueue)
    AsyncFunction("accountRoomSnapshot") { (roomId: String) throws -> String in
      self.lock.lock(); let room = self.accountRooms[roomId]; self.lock.unlock()
      guard let room else { throw failed("unknown account room") }
      return room.snapshotJSON()
    }.runOnQueue(self.ioQueue)
    AsyncFunction("stopAccountRoom") { (roomId: String) in
      self.lock.lock(); let room = self.accountRooms.removeValue(forKey: roomId); self.lock.unlock()
      room?.stop()
    }.runOnQueue(self.ioQueue)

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
    AsyncFunction("getApprovalSigningKeyStatus") { (promise: Promise) in
      self.ioQueue.async {
        promise.resolve(self.approvalSigningKeyStatusSnapshot())
      }
    }
    AsyncFunction("provisionApprovalSigningKey") { (reason: String, promise: Promise) in
      self.ioQueue.async {
        do {
          let result = try self.provisionApprovalKey(reason: reason)
          promise.resolve(result)
        } catch let err as NSError {
          let code = (err.userInfo["goatCode"] as? String) ?? "ERR_BIOMETRIC_PROVISION"
          promise.reject(code, err.localizedDescription)
        }
      }
    }
    AsyncFunction("signApprovalTranscript") { (transcriptBase64Url: String, reason: String, promise: Promise) in
      self.ioQueue.async {
        let transcript: Data
        do {
          transcript = try decodeKey(transcriptBase64Url)
        } catch {
          promise.reject("ERR_INVALID_TRANSCRIPT", "Invalid base64url transcript")
          return
        }
        self.signApprovalWithBiometrics(transcript: transcript, reason: reason, promise: promise)
      }
    }
    AsyncFunction("resetApprovalSigningKey") { (promise: Promise) in
      self.ioQueue.async {
        self.deleteApprovalSigningKeyMaterial()
        promise.resolve(nil)
      }
    }

    OnDestroy {
      self.lock.lock()
      self.destroyed = true
      let opens = Array(self.opens.values); self.opens.removeAll()
      let sockets = Array(self.sockets.values); self.sockets.removeAll()
      self.sendQueues.removeAll()
      let pairings = Array(self.pairings.values); self.pairings.removeAll()
      let rooms = Array(self.accountRooms.values); self.accountRooms.removeAll()
      let ingresses = Array(self.sleepIngresses.values); self.sleepIngresses.removeAll()
      let proxy = self.mediaProxy; self.mediaProxy = nil
      let tokens = self.shellTokens; self.shellTokens = nil
      self.lock.unlock()
      if let tokens {
        PenShell.shared.pathEvents.remove(tokens.path)
        PenShell.shared.lanEvents.remove(tokens.lan)
      }
      self.batchQueue.async { self.batcher.reset() }
      for op in opens { op.cancel() }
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

  /// A frame a native sink sends back on the socket (a resync request), on the socket's send queue like sendText. When
  /// it cannot go out the sink is released: its item would stay stale, so JavaScript takes the socket's frames from
  /// then on.
  private func sendNative(id: String, text: String) {
    lock.lock()
    let socket = sockets[id]
    let sendQueue = sendQueues[id]
    lock.unlock()
    guard let socket, let sendQueue else {
      NativeFrameIngress.shared.closed(socketId: id)
      return
    }
    sendQueue.async {
      do {
        try socket.sendText(text)
      } catch {
        NativeFrameIngress.shared.closed(socketId: id)
      }
    }
  }

  private func read(_ socket: PenbridgeSocket, id: String) {
    do {
      while true {
        var error: NSError?
        let text = socket.recvText(&error)
        if let error { throw error }
        // A native sink (none unless the Rust client core is on) may keep the frame from JavaScript.
        let decision = NativeFrameIngress.shared.route(socketId: id, text: text)
        if let reply = decision.reply { sendNative(id: id, text: reply) }
        if decision.deliverToJS { enqueueMessage(id: id, text: text) }
      }
    } catch {
      flushAndClearBatch(id: id)
      NativeFrameIngress.shared.closed(socketId: id)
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

  private static let approvalSignKeyService = "si.goat.mobile.approvalSignKey.v1"
  private static let approvalSignPubService = "si.goat.mobile.approvalSignPub.v1"
  private static let approvalKeyAccount = "default"

  private static func zeroData(_ data: inout Data) {
    let count = data.count
    guard count > 0 else { return }
    data.withUnsafeMutableBytes { buf in
      if let base = buf.baseAddress {
        _ = memset_s(base, count, 0, count)
      }
    }
  }

  private static func approvalError(_ code: String, _ message: String) -> NSError {
    NSError(
      domain: "GoatPenApproval",
      code: 1,
      userInfo: [NSLocalizedDescriptionKey: message, "goatCode": code]
    )
  }

  private func isBiometryAvailable() -> Bool {
    let context = LAContext()
    var error: NSError?
    return context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error)
  }

  private func deleteApprovalSigningKeyMaterial() {
#if targetEnvironment(simulator)
    lock.lock()
    if var existing = simulatorApprovalSeed {
      Self.zeroData(&existing)
      simulatorApprovalSeed = nil
    }
    lock.unlock()
#endif
    let keyQuery: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.approvalSignKeyService,
      kSecAttrAccount as String: Self.approvalKeyAccount,
    ]
    SecItemDelete(keyQuery as CFDictionary)
    let pubQuery: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.approvalSignPubService,
      kSecAttrAccount as String: Self.approvalKeyAccount,
    ]
    SecItemDelete(pubQuery as CFDictionary)
  }

  private func readNonSecretApprovalSignPub() -> String? {
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.approvalSignPubService,
      kSecAttrAccount as String: Self.approvalKeyAccount,
      kSecReturnData as String: true,
      kSecMatchLimit as String: kSecMatchLimitOne,
    ]
    var item: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &item)
    guard status == errSecSuccess, let data = item as? Data, data.count == 32 else {
      return nil
    }
    return encodeKey(data)
  }

  private func hasPrivateApprovalKeyInKeychain() -> Bool {
    let checkCtx = LAContext()
    checkCtx.interactionNotAllowed = true
    let query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.approvalSignKeyService,
      kSecAttrAccount as String: Self.approvalKeyAccount,
      kSecUseAuthenticationContext as String: checkCtx,
      kSecReturnAttributes as String: true,
      kSecMatchLimit as String: kSecMatchLimitOne,
    ]
    var item: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &item)
    return status == errSecSuccess || status == errSecInteractionNotAllowed
  }

  private func approvalSigningKeyStatusSnapshot() -> [String: Any] {
#if targetEnvironment(simulator)
    lock.lock()
    var seedCopy = simulatorApprovalSeed
    lock.unlock()
    if var seed = seedCopy {
      defer { Self.zeroData(&seed) }
      if let priv = try? Curve25519.Signing.PrivateKey(rawRepresentation: seed) {
        return [
          "provisioned": true,
          "signPub": encodeKey(priv.publicKey.rawRepresentation),
          "biometricAvailable": true,
          "biometricProtection": "simulator_memory",
        ]
      }
    }
    return [
      "provisioned": false,
      "biometricAvailable": true,
      "biometricProtection": "simulator_memory",
    ]
#else
    let biometricAvailable = isBiometryAvailable()
    let hasPrivate = hasPrivateApprovalKeyInKeychain()
    let signPub = hasPrivate ? readNonSecretApprovalSignPub() : nil
    var out: [String: Any] = [
      "provisioned": hasPrivate && signPub != nil,
      "biometricAvailable": biometricAvailable,
      "biometricProtection": biometricAvailable ? "ios_keychain_biometry" : "unavailable",
    ]
    if let signPub, hasPrivate {
      out["signPub"] = signPub
    }
    return out
#endif
  }

  private func provisionApprovalKey(reason _: String) throws -> [String: Any] {
    let priv = Curve25519.Signing.PrivateKey()
    let pubData = priv.publicKey.rawRepresentation
    let pubB64 = encodeKey(pubData)
#if targetEnvironment(simulator)
    var rawSeed = priv.rawRepresentation
    lock.lock()
    if var prev = simulatorApprovalSeed {
      Self.zeroData(&prev)
    }
    simulatorApprovalSeed = rawSeed
    lock.unlock()
    Self.zeroData(&rawSeed)
    return [
      "signPub": pubB64,
      "biometricProtection": "simulator_memory",
    ]
#else
    guard isBiometryAvailable() else {
      throw Self.approvalError(
        "ERR_BIOMETRIC_UNAVAILABLE",
        "Face ID or Touch ID is required and must be enrolled on this device."
      )
    }
    var cfError: Unmanaged<CFError>?
    guard let accessControl = SecAccessControlCreateWithFlags(
      kCFAllocatorDefault,
      kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly,
      .biometryCurrentSet,
      &cfError
    ) else {
      let msg = cfError?.takeRetainedValue().localizedDescription ?? "Unable to create biometric access control"
      throw Self.approvalError("ERR_BIOMETRIC_UNAVAILABLE", msg)
    }
    deleteApprovalSigningKeyMaterial()
    var rawSeed = priv.rawRepresentation
    defer { Self.zeroData(&rawSeed) }
    let keyAttrs: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.approvalSignKeyService,
      kSecAttrAccount as String: Self.approvalKeyAccount,
      kSecValueData as String: rawSeed,
      kSecAttrAccessControl as String: accessControl,
    ]
    let addKeyStatus = SecItemAdd(keyAttrs as CFDictionary, nil)
    guard addKeyStatus == errSecSuccess else {
      throw Self.approvalError("ERR_KEYCHAIN_SAVE", "Failed to store approval signing key (OSStatus \(addKeyStatus))")
    }
    let pubAttrs: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: Self.approvalSignPubService,
      kSecAttrAccount as String: Self.approvalKeyAccount,
      kSecValueData as String: pubData,
      kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
    ]
    let addPubStatus = SecItemAdd(pubAttrs as CFDictionary, nil)
    guard addPubStatus == errSecSuccess else {
      deleteApprovalSigningKeyMaterial()
      throw Self.approvalError("ERR_KEYCHAIN_SAVE", "Failed to store approval public key (OSStatus \(addPubStatus))")
    }
    return [
      "signPub": pubB64,
      "biometricProtection": "ios_keychain_biometry",
    ]
#endif
  }

  private func signApprovalWithBiometrics(transcript: Data, reason: String, promise: Promise) {
#if targetEnvironment(simulator)
    lock.lock()
    var seedCopy = simulatorApprovalSeed
    lock.unlock()
    guard var seed = seedCopy else {
      promise.reject("ERR_KEY_NOT_PROVISIONED", "Approval signing key has not been provisioned")
      return
    }
    defer { Self.zeroData(&seed) }
    do {
      let priv = try Curve25519.Signing.PrivateKey(rawRepresentation: seed)
      let sig = try priv.signature(for: transcript)
      promise.resolve([
        "signature": encodeKey(sig),
        "signPub": encodeKey(priv.publicKey.rawRepresentation),
        "biometricProtection": "simulator_memory",
      ])
    } catch {
      promise.reject("ERR_SIGN_FAILED", error.localizedDescription)
    }
#else
    let context = LAContext()
    context.localizedFallbackTitle = ""
    var canEvalError: NSError?
    guard context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &canEvalError) else {
      promise.reject(
        "ERR_BIOMETRIC_UNAVAILABLE",
        canEvalError?.localizedDescription ?? "Biometric authentication is unavailable"
      )
      return
    }
    let trimmedReason = reason.trimmingCharacters(in: .whitespacesAndNewlines)
    let promptReason = trimmedReason.isEmpty ? "Confirm GOAT 2 approval" : trimmedReason
    context.evaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, localizedReason: promptReason) { [weak self] success, authError in
      guard let self else { return }
      self.ioQueue.async {
        if !success {
          let nsErr = authError as NSError?
          let laCode = nsErr.flatMap { LAError.Code(rawValue: $0.code) }
          let code: String
          switch laCode {
          case .userCancel, .appCancel, .systemCancel:
            code = "ERR_BIOMETRIC_CANCELLED"
          case .biometryNotAvailable, .biometryNotEnrolled, .biometryLockout, .passcodeNotSet:
            code = "ERR_BIOMETRIC_UNAVAILABLE"
          default:
            code = "ERR_BIOMETRIC_FAILED"
          }
          promise.reject(code, nsErr?.localizedDescription ?? "Biometric authentication did not succeed")
          return
        }
        let query: [String: Any] = [
          kSecClass as String: kSecClassGenericPassword,
          kSecAttrService as String: Self.approvalSignKeyService,
          kSecAttrAccount as String: Self.approvalKeyAccount,
          kSecUseAuthenticationContext as String: context,
          kSecReturnData as String: true,
          kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecItemNotFound {
          promise.reject("ERR_KEY_NOT_PROVISIONED", "Approval signing key has not been provisioned")
          return
        }
        guard status == errSecSuccess, var seed = item as? Data, seed.count == 32 else {
          promise.reject("ERR_KEYCHAIN_READ", "Could not unlock approval signing key (OSStatus \(status))")
          return
        }
        defer { Self.zeroData(&seed) }
        do {
          let priv = try Curve25519.Signing.PrivateKey(rawRepresentation: seed)
          let sig = try priv.signature(for: transcript)
          promise.resolve([
            "signature": encodeKey(sig),
            "signPub": encodeKey(priv.publicKey.rawRepresentation),
            "biometricProtection": "ios_keychain_biometry",
          ])
        } catch {
          promise.reject("ERR_SIGN_FAILED", error.localizedDescription)
        }
      }
    }
#endif
  }
}
