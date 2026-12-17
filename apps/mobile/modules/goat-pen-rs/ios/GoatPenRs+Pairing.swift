import ExpoModulesCore
import Foundation

extension GoatPenRsServiceGroup {
  /// Pairing, device and Apple login, account admission, the room key, the account room and push over Pen (L2-A-wire).
  static let pairing = GoatPenRsServiceGroup(id: "pairing", jsName: "Pairing", rustVersion: 1, events: [
    GoatPenPairingBridge.presenceEvent, GoatPenPairingBridge.stateEvent, GoatPenPairingBridge.errorEvent,
  ])
}

/// The pairing bridge of each live module instance. A module's bridge is made on its first call and shut down by its
/// OnDestroy (`pairingTeardown`); after that the instance's calls fail, so a JS reload never reuses a torn-down one.
private final class GoatPenPairingOwners: @unchecked Sendable {
  static let shared = GoatPenPairingOwners()

  private final class Entry {
    weak var module: GoatPenRsModule?
    var bridge: GoatPenPairingBridge?
    var destroyed = false
    init(module: GoatPenRsModule) { self.module = module }
  }

  private let lock = NSLock()
  private var entries: [Entry] = []

  func bridge(for module: GoatPenRsModule, make: () -> GoatPenPairingBridge) throws -> GoatPenPairingBridge {
    lock.lock()
    defer { lock.unlock() }
    entries.removeAll { $0.module == nil }
    let entry = entries.first { $0.module === module } ?? {
      let created = Entry(module: module)
      entries.append(created)
      return created
    }()
    if entry.destroyed {
      throw GoatPenPairingFailure(code: "ERR_PEN_RS_SHUT_DOWN", message: "the pairing service has shut down")
    }
    if let bridge = entry.bridge { return bridge }
    let created = make()
    entry.bridge = created
    return created
  }

  func teardown(_ module: GoatPenRsModule) {
    lock.lock()
    let entry = entries.first { $0.module === module }
    let bridge = entry?.bridge
    entry?.bridge = nil
    entry?.destroyed = true
    if entry == nil {
      let tombstone = Entry(module: module)
      tombstone.destroyed = true
      entries.append(tombstone)
    }
    lock.unlock()
    bridge?.shutdown()
  }
}

/// Pairing calls block on Rust (a pairing long poll holds 35 s): never on the JS thread or Expo's module queue.
private let pairingQueue = DispatchQueue(label: "goat.pen-rs.pairing", qos: .userInitiated, attributes: .concurrent)

extension GoatPenRsModule {
  private var pairingChannel: PenChannel {
    Bundle.main.bundleIdentifier?.hasPrefix("si.goat.goat2.mobile.dev") == true ? .dev : .release
  }

  private func pairingBridge() throws -> GoatPenPairingBridge {
    try GoatPenPairingOwners.shared.bridge(for: self) {
      let channel = pairingChannel
      return GoatPenPairingBridge(channel: channel) { [weak self] name, body in
        self?.sendEvent(name, body)
      }
    }
  }

  /// OnDestroy: close admission, end in-flight calls, release every pairing stream and account room.
  func pairingTeardown() {
    GoatPenPairingOwners.shared.teardown(self)
  }

  /// Runs `body` on the pairing queue and settles `promise` with its value or its Go-bridge error code.
  private func pairingCall(_ promise: Promise, _ body: @escaping (GoatPenPairingBridge) throws -> Any?) {
    pairingQueue.async {
      do {
        promise.resolve(try body(try self.pairingBridge()))
      } catch let failure as GoatPenPairingFailure {
        promise.reject(failure.code, failure.message)
      } catch {
        promise.reject("ERR_PEN_RS_FAULT", "the Rust pairing service failed")
      }
    }
  }

  /// `GoatPenRs.Pairing`: this group's static functions. Each takes one options object.
  func pairingDefinition() -> ClassDefinition {
    let group = GoatPenRsServiceGroup.pairing
    return Class(group.jsName) {
      StaticFunction("version") { group.rustVersion }
      // Promise-based like the rest, so a failure keeps its code (a sync throw reaches JS as UnexpectedException).
      StaticAsyncFunction("newIdentity") { (p: Promise) in self.pairingCall(p) { _ in try GoatPenPairingBridge.newIdentity() } }
      StaticAsyncFunction("identityFromNoiseKey") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { _ in try GoatPenPairingBridge.identity(o) }
      }
      StaticAsyncFunction("compiledRelays") { (p: Promise) in self.pairingCall(p) { $0.compiledRelays() } }
      StaticAsyncFunction("pairOpen") { (o: [String: Any], p: Promise) in self.pairingCall(p) { try $0.pairOpen(o) } }
      StaticAsyncFunction("pairRequest") { (o: [String: Any], p: Promise) in self.pairingCall(p) { try $0.pairRequest(o) } }
      StaticAsyncFunction("pairClose") { (o: [String: Any], p: Promise) in self.pairingCall(p) { try $0.pairClose(o); return nil } }
      StaticAsyncFunction("pairProbe") { (o: [String: Any], p: Promise) in self.pairingCall(p) { try $0.pairProbe(o) } }
      StaticAsyncFunction("readFirstFrame") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { try $0.readFirstFrame(o) }
      }
      StaticAsyncFunction("startDeviceLogin") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { try $0.startDeviceLogin(o) }
      }
      StaticAsyncFunction("pollDeviceToken") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { try $0.pollDeviceToken(o) }
      }
      StaticAsyncFunction("signInWithApple") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { try $0.signInWithApple(o) }
      }
      StaticAsyncFunction("requestAccountPhoneAdmit") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { try $0.requestAccountPhoneAdmit(o) }
      }
      StaticAsyncFunction("fetchAccountRoomKey") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { try $0.fetchAccountRoomKey(o) }
      }
      StaticAsyncFunction("subscribeAccountRoom") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { try $0.subscribeAccountRoom(o) }
      }
      StaticAsyncFunction("updateAccountRoomNetworkState") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { try $0.updateAccountRoomNetworkState(o); return nil }
      }
      StaticAsyncFunction("stopAccountRoom") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { try $0.stopAccountRoom(o); return nil }
      }
      StaticAsyncFunction("registerPushDevice") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { try $0.registerPushDevice(o) }
      }
      StaticAsyncFunction("unregisterPushDevice") { (o: [String: Any], p: Promise) in
        self.pairingCall(p) { try $0.unregisterPushDevice(o); return nil }
      }
    }
  }
}
