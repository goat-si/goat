import Foundation

/// GoatPenRs.Pairing (mobile Pen L2-A-wire): the Expo-free bridge over the generated bindings, as the group file calls it.
enum PairingSmoke {
  static func run() throws {
    try identities()
    try refusals()
    try roomEvents()
  }

  /// New identities restore from their key; a bad key fails with the invalid-argument code and never echoes itself.
  static func identities() throws {
    let made = try GoatPenPairingBridge.newIdentity()
    let key = made["noiseKey"] as? String ?? ""
    expect(key.count == 43, "a new identity carries its 32-byte key")
    let again = try GoatPenPairingBridge.identity(["noiseKey": key])
    expect(again["noisePub"] as? String == made["noisePub"] as? String, "the noise key restores the identity")
    expect(again["noiseKey"] == nil, "a derived identity never returns the key")
    do {
      _ = try GoatPenPairingBridge.identity(["noiseKey": "SECRET-SENTINEL"])
      expect(false, "a bad key is refused")
    } catch let failure as GoatPenPairingFailure {
      expect(failure.code == "ERR_PEN_INVALID_ARGUMENT" && !failure.message.contains("SENTINEL"), "\(failure)")
    }
  }

  /// Codes cross as the Go bridge's: unknown streams, missing options, bad timeouts, shutdown.
  static func refusals() throws {
    let bridge = GoatPenPairingBridge(channel: .release) { _, _ in }
    let relays = bridge.compiledRelays()
    expect(!relays.isEmpty && relays.allSatisfy { $0.hasPrefix("https://") }, "release relays: \(relays)")
    func code(_ body: () throws -> Void) -> String {
      do {
        try body()
        return ""
      } catch let failure as GoatPenPairingFailure {
        return failure.code
      } catch {
        return "unexpected"
      }
    }
    let request: [String: Any] = ["pairingId": "pp-404", "method": "GET", "path": "/", "timeoutMs": 1000]
    expect(code { _ = try bridge.pairRequest(request) } == "ERR_PEN_PAIR_REQUEST", "an unknown stream")
    expect(code { _ = try bridge.pairRequest(["pairingId": "pp-1"]) } == "ERR_PEN_INVALID_ARGUMENT", "a missing option")
    var late = request
    late["timeoutMs"] = 120_001
    expect(code { _ = try bridge.pairRequest(late) } == "ERR_PEN_INVALID_ARGUMENT", "a timeout over 120000 ms")
    expect(code { _ = try bridge.signInWithApple([:]) } == "ERR_PEN_APPLE_SIGN_IN", "Apple stays opaque")
    try bridge.pairClose(["pairingId": "pp-404"])
    bridge.shutdown()
    expect(code { _ = try bridge.pairRequest(request) } == "ERR_PEN_RS_SHUT_DOWN", "calls after shutdown")
  }

  /// A room's events reach the module emitter under its room id (a refusing loopback relay: connecting, then errors).
  static func roomEvents() throws {
    var config = defaultPenPairingConfig()
    config.allowLoopback = true
    final class Seen: @unchecked Sendable {
      let lock = NSLock()
      var events: [(String, [String: Any])] = []
    }
    let seen = Seen()
    let bridge = GoatPenPairingBridge(service: PenPairingService(config: config)) { name, body in
      seen.lock.lock()
      seen.events.append((name, body))
      seen.lock.unlock()
    }
    let identity = try GoatPenPairingBridge.newIdentity()
    let room = try bridge.subscribeAccountRoom([
      "noiseKey": identity["noiseKey"] as? String ?? "", "accountId": "acct_smoke",
      "roomKey": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8", "relayUrl": "http://127.0.0.1:9",
    ])
    let deadline = Date().addingTimeInterval(10)
    var found = false
    while !found && Date() < deadline {
      seen.lock.lock()
      found = seen.events.contains { $0.0 == GoatPenPairingBridge.stateEvent && $0.1["roomId"] as? String == room }
      seen.lock.unlock()
      // discipline-allow: test-fixed-sleep the 20 ms step of a poll bounded by the 10 s deadline above
      if !found { Thread.sleep(forTimeInterval: 0.02) }
    }
    expect(found, "a state event names room \(room)")
    try bridge.updateAccountRoomNetworkState(["roomId": room, "state": "offline"])
    try bridge.stopAccountRoom(["roomId": room])
    bridge.shutdown()
  }
}
