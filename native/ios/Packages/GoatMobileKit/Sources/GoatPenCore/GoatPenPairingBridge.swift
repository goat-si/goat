#if !SWIFT_PACKAGE || canImport(GoatClientCore)
#if canImport(GoatClientCore)
import GoatClientCore
#endif
import Foundation

/// One pairing group call that failed: `code` is the JS error code (the Go bridge's), `message` its constant text.
struct GoatPenPairingFailure: Error, Sendable, Equatable {
  let code: String
  let message: String

  static func invalid(_ what: String) -> GoatPenPairingFailure {
    GoatPenPairingFailure(code: "ERR_PEN_INVALID_ARGUMENT", message: "invalid \(what)")
  }
}

/// The pairing service group's native side (Phase 2 L2-A-wire): JS option dictionaries to the Rust
/// `PenPairingService` (`crates/goat2-client-ffi/src/pen_pairing_ffi.rs`) and back, Rust errors to the Go bridge's
/// JS codes, account room events to module events. Expo-free so the Swift 6 smoke compiles it; `GoatPenRs+Pairing.swift`
/// registers the JS functions. Every call blocks its caller (never the JS thread): run it on a background queue.
final class GoatPenPairingBridge: @unchecked Sendable {
  typealias Emit = @Sendable (_ name: String, _ body: [String: Any]) -> Void

  static let presenceEvent = "onPairingAccountRoomPresence"
  static let stateEvent = "onPairingAccountRoomState"
  static let errorEvent = "onPairingAccountRoomError"
  /// The Go bridge's bound when JS gives none (Apple sign-in, a login call).
  static let defaultTimeoutMs: UInt64 = 15_000

  private final class RoomEvents: PenAccountRoomEvents, @unchecked Sendable {
    let emit: Emit
    init(emit: @escaping Emit) { self.emit = emit }
    func onPresence(roomId: String, snapshotJson: String) {
      emit(GoatPenPairingBridge.presenceEvent, ["roomId": roomId, "snapshotJson": snapshotJson])
    }
    func onState(roomId: String, state: String) {
      emit(GoatPenPairingBridge.stateEvent, ["roomId": roomId, "state": state])
    }
    func onError(roomId: String, message: String) {
      emit(GoatPenPairingBridge.errorEvent, ["roomId": roomId, "message": message])
    }
  }

  private let service: PenPairingService
  private let events: RoomEvents

  init(service: PenPairingService, emit: @escaping Emit) {
    self.service = service
    self.events = RoomEvents(emit: emit)
  }

  /// The production service of `channel` (relay allowlist enforced, no loopback).
  convenience init(channel: PenChannel, emit: @escaping Emit) {
    var config = defaultPenPairingConfig()
    config.channel = channel
    self.init(service: PenPairingService(config: config), emit: emit)
  }

  /// Closes admission, ends in-flight calls and releases every stream and room (the module's OnDestroy).
  func shutdown() { service.shutdown() }

  // MARK: - Pure functions

  static func newIdentity() throws -> [String: Any] {
    let id = try call { try penPairingNewIdentity() }
    return ["noiseKey": id.noiseKeyB64 ?? "", "noisePub": id.noisePubB64, "signPub": id.signPubB64, "nodeId": id.nodeId]
  }

  static func identity(_ o: [String: Any]) throws -> [String: Any] {
    let key = try string(o, "noiseKey")
    let id = try call { try penPairingIdentityFromNoiseKey(noiseKeyB64: key) }
    return ["noisePub": id.noisePubB64, "signPub": id.signPubB64, "nodeId": id.nodeId]
  }

  func compiledRelays() -> [String] { service.compiledRelays() }

  // MARK: - Pairing

  func pairOpen(_ o: [String: Any]) throws -> [String: Any] {
    let dial = try Self.dial(o)
    let secret = try Self.string(o, "inviteSecret")
    let opened = try Self.call { try service.pairOpen(dial: dial, inviteSecretB64: secret) }
    return [
      "pairingId": opened.pairingId, "code": opened.code, "sas": opened.sasB64, "handshakeHash": opened.handshakeHashB64,
    ]
  }

  func pairRequest(_ o: [String: Any]) throws -> [String: Any] {
    let (id, method, path) = (try Self.string(o, "pairingId"), try Self.string(o, "method"), try Self.string(o, "path"))
    let body = (o["body"] as? String) ?? ""
    let timeout = try Self.timeout(o)
    let response = try Self.call {
      try service.pairRequest(pairingId: id, method: method, path: path, body: body, timeoutMs: timeout)
    }
    return ["status": Int(response.status), "body": response.body]
  }

  func pairClose(_ o: [String: Any]) throws {
    service.pairClose(pairingId: try Self.string(o, "pairingId"))
  }

  func pairProbe(_ o: [String: Any]) throws -> Bool {
    let dial = try Self.dial(o)
    let path = try Self.string(o, "path")
    return try Self.call { try service.pairProbe(dial: dial, wsPath: path) }
  }

  func readFirstFrame(_ o: [String: Any]) throws -> String {
    let dial = try Self.dial(o)
    let path = try Self.string(o, "path")
    return try Self.call { try service.pairReadFirstFrame(dial: dial, wsPath: path, timeoutMs: dial.timeoutMs) }
  }

  // MARK: - Login and admission

  func startDeviceLogin(_ o: [String: Any]) throws -> String {
    let key = try Self.string(o, "noiseKey")
    let url = try Self.string(o, "loginUrl")
    let provider = (o["provider"] as? String) ?? "google"
    let name = (o["deviceName"] as? String) ?? "iPhone"
    let timeout = try Self.timeout(o)
    return try Self.call {
      try service.startDeviceLogin(noiseKeyB64: key, loginUrl: url, provider: provider, deviceName: name, timeoutMs: timeout)
    }
  }

  func pollDeviceToken(_ o: [String: Any]) throws -> String {
    let (key, url, code) = (try Self.string(o, "noiseKey"), try Self.string(o, "loginUrl"), try Self.string(o, "deviceCode"))
    let timeout = try Self.timeout(o)
    return try Self.call {
      try service.pollDeviceToken(noiseKeyB64: key, loginUrl: url, deviceCode: code, timeoutMs: timeout)
    }
  }

  /// Every failure, missing input included, is the one opaque Apple error.
  func signInWithApple(_ o: [String: Any]) throws -> String {
    let opaque = GoatPenPairingFailure(code: "ERR_PEN_APPLE_SIGN_IN", message: "Apple sign-in could not be completed.")
    guard let key = o["noiseKey"] as? String, let url = o["loginUrl"] as? String,
          let name = o["deviceName"] as? String, let token = o["identityToken"] as? String,
          let nonce = o["nonce"] as? String else { throw opaque }
    let authorization = (o["authorizationCode"] as? String) ?? ""
    return try Self.call {
      try service.signInWithApple(
        noiseKeyB64: key, loginUrl: url, deviceName: name, identityToken: token, authorizationCode: authorization,
        nonce: nonce, timeoutMs: Self.defaultTimeoutMs)
    }
  }

  func requestAccountPhoneAdmit(_ o: [String: Any]) throws -> String {
    let dial = try Self.dial(o)
    let assertion = try Self.string(o, "assertionJson")
    let name = (o["deviceName"] as? String) ?? "iPhone"
    let platform = (o["platform"] as? String) ?? "ios"
    return try Self.call {
      try service.requestAccountPhoneAdmit(dial: dial, assertionJson: assertion, deviceName: name, platform: platform)
    }
  }

  func fetchAccountRoomKey(_ o: [String: Any]) throws -> String {
    let dial = try Self.dial(o)
    return try Self.call { try service.fetchAccountRoomKey(dial: dial) }
  }

  // MARK: - Account room

  func subscribeAccountRoom(_ o: [String: Any]) throws -> String {
    let key = try Self.string(o, "noiseKey")
    let (account, roomKey, relay) = (try Self.string(o, "accountId"), try Self.string(o, "roomKey"), try Self.string(o, "relayUrl"))
    let entitlement = (o["entitlement"] as? String) ?? ""
    let events = self.events
    return try Self.call {
      try service.subscribeAccountRoom(
        noiseKeyB64: key, accountId: account, roomKeyB64: roomKey, relayUrl: relay, entitlement: entitlement, events: events)
    }
  }

  func updateAccountRoomNetworkState(_ o: [String: Any]) throws {
    let (room, state) = (try Self.string(o, "roomId"), try Self.string(o, "state"))
    try Self.call { try service.updateAccountRoomNetworkState(roomId: room, state: state) }
  }

  func stopAccountRoom(_ o: [String: Any]) throws {
    service.stopAccountRoom(roomId: try Self.string(o, "roomId"))
  }

  // MARK: - Push

  func registerPushDevice(_ o: [String: Any]) throws -> [String: Any] {
    let key = try Self.string(o, "noiseKey")
    let (base, account, device) = (try Self.string(o, "baseUrl"), try Self.string(o, "accountId"), try Self.string(o, "deviceId"))
    let (platform, token) = (try Self.string(o, "platform"), try Self.string(o, "pushToken"))
    let environment = (o["environment"] as? String) ?? "production"
    let entitlement = (o["entitlement"] as? String) ?? ""
    let timeout = try Self.timeout(o)
    let r = try Self.call {
      try service.registerPushDevice(
        noiseKeyB64: key, baseUrl: base, accountId: account, deviceId: device, platform: platform, pushToken: token,
        environment: environment, entitlement: entitlement, timeoutMs: timeout)
    }
    return [
      "deviceId": r.deviceId, "statusCode": Int(r.statusCode), "registered": r.registered,
      "registeredAtMs": Double(r.registeredAtMs),
    ]
  }

  func unregisterPushDevice(_ o: [String: Any]) throws {
    let key = try Self.string(o, "noiseKey")
    let (base, account, device) = (try Self.string(o, "baseUrl"), try Self.string(o, "accountId"), try Self.string(o, "deviceId"))
    let entitlement = (o["entitlement"] as? String) ?? ""
    let timeout = try Self.timeout(o)
    try Self.call {
      try service.unregisterPushDevice(
        noiseKeyB64: key, baseUrl: base, accountId: account, deviceId: device, entitlement: entitlement, timeoutMs: timeout)
    }
  }

  // MARK: - Decoding

  /// Rust errors become their JS code and constant message; anything else is a fault (JS latches the group).
  static func call<T>(_ body: () throws -> T) throws -> T {
    do {
      return try body()
    } catch let PenServiceError.Failed(code, detail) {
      throw GoatPenPairingFailure(code: code, message: detail)
    } catch let failure as GoatPenPairingFailure {
      throw failure
    } catch {
      throw GoatPenPairingFailure(code: "ERR_PEN_RS_FAULT", message: "the Rust pairing service failed")
    }
  }

  static func string(_ o: [String: Any], _ key: String) throws -> String {
    guard let value = o[key] as? String else { throw GoatPenPairingFailure.invalid(key) }
    return value
  }

  /// 1..=120000 ms (the Go bridge's checkTimeout); 15000 when absent.
  static func timeout(_ o: [String: Any]) throws -> UInt64 {
    guard let raw = o["timeoutMs"] else { return defaultTimeoutMs }
    guard let number = raw as? NSNumber, let value = Int64(exactly: number.doubleValue), (1...120_000).contains(value)
    else { throw GoatPenPairingFailure.invalid("timeoutMs") }
    return UInt64(value)
  }

  static func dial(_ o: [String: Any]) throws -> PenServiceDial {
    let relays = o["relays"] as? [String] ?? []
    let direct = o["direct"] as? [String] ?? []
    return PenServiceDial(
      nodeId: try string(o, "nodeId"), remoteNoisePubB64: try string(o, "noisePub"),
      localNoiseKeyB64: try string(o, "noiseKey"), relays: relays, direct: direct,
      service: (o["service"] as? String) ?? "goat2", timeoutMs: try timeout(o))
  }
}
#endif
