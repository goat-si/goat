import ExpoModulesCore
import Foundation

extension GoatPenRsServiceGroup {
  /// Sleep ingress v2 (relay-hosted sealed queue) on Rust (L2-C-wire).
  static let sleep = GoatPenRsServiceGroup(id: "sleep", jsName: "Sleep", rustVersion: 1, events: [])
}

/// A sleep call's error with its JS code: ERR_PEN_SLEEP_REFUSED, _STOPPED, _UNKNOWN_HANDLE or _FATAL (penSleepIngress.ts
/// settles FATAL, and anything it does not know, as a fatal Rust fault that latches the group).
final class GoatPenRsSleepException: Exception, @unchecked Sendable {
  private let errorCode: String
  private let errorReason: String

  init(_ code: String, _ message: String) {
    self.errorCode = code
    self.errorReason = message
    super.init()
  }

  override var code: String { errorCode }
  override var reason: String { errorReason }

  static func from(_ error: Error) -> GoatPenRsSleepException {
    switch error as? PenSleepError {
    case let .Refused(message)?: return GoatPenRsSleepException("ERR_PEN_SLEEP_REFUSED", message)
    case let .Stopped(message)?: return GoatPenRsSleepException("ERR_PEN_SLEEP_STOPPED", "sleep ingress stopped: \(message)")
    case .UnknownHandle?: return GoatPenRsSleepException("ERR_PEN_SLEEP_UNKNOWN_HANDLE", "unknown sleep ingress handle")
    case let .Fatal(message)?: return GoatPenRsSleepException("ERR_PEN_SLEEP_FATAL", message)
    case nil:
      if let known = error as? GoatPenRsSleepException { return known }
      return GoatPenRsSleepException("ERR_PEN_SLEEP_FATAL", String(describing: error))
    }
  }
}

/// The Rust owner of each live module instance (opened in OnCreate, closed in OnDestroy) and the group's queues.
/// Closing an owner stops every handle it made and cancels their requests, so a JS reload never leaves keys alive.
final class GoatPenRsSleepOwners: @unchecked Sendable {
  static let shared = GoatPenRsSleepOwners()

  /// Local calls: one Rust call each, CPU only (crypto on a bounded envelope, a registry or queue lock held for one
  /// operation), never a wait on the network or another thread.
  let control = DispatchQueue(label: "si.goat.mobile.penrs.sleep.control", qos: .utility)
  /// Pull, ACK and post wait on the relay (bounded by their timeout, at most 4 in flight per owner in Rust, aborted by
  /// stop or OnDestroy). They never run on Expo's shared queue or the control queue, so stop stays prompt.
  let io = DispatchQueue(label: "si.goat.mobile.penrs.sleep.io", qos: .utility, attributes: .concurrent)

  /// A module's owner, or the failure to open one (a Rust fault: calls reject FATAL and JS latches the group).
  private enum OwnerState {
    case open(UInt64)
    case failed(String)
  }

  private let lock = NSLock()
  private var owners: [ObjectIdentifier: OwnerState] = [:]

  func created(_ module: AnyObject) {
    let state: OwnerState
    do {
      state = .open(try penSleepOwnerOpen())
    } catch {
      state = .failed(String(describing: error))
    }
    lock.lock()
    let previous = owners.updateValue(state, forKey: ObjectIdentifier(module))
    lock.unlock()
    if case let .open(owner)? = previous { _ = try? penSleepOwnerClose(owner: owner) }
  }

  func destroyed(_ module: AnyObject) {
    lock.lock()
    let state = owners.removeValue(forKey: ObjectIdentifier(module))
    lock.unlock()
    if case let .open(owner)? = state { _ = try? penSleepOwnerClose(owner: owner) }
  }

  /// The running call retains the module, so its identifier cannot be reused by another instance meanwhile.
  func owner(_ module: AnyObject) throws -> UInt64 {
    lock.lock()
    defer { lock.unlock() }
    switch owners[ObjectIdentifier(module)] {
    case let .open(owner)?:
      return owner
    case let .failed(reason)?:
      throw GoatPenRsSleepException("ERR_PEN_SLEEP_FATAL", "sleep ingress owner could not be opened: \(reason)")
    case nil:
      throw GoatPenRsSleepException("ERR_PEN_SLEEP_STOPPED", "sleep ingress stopped: module destroyed")
    }
  }
}

private func sleepCall<T>(_ body: () throws -> T) throws -> T {
  do {
    return try body()
  } catch {
    throw GoatPenRsSleepException.from(error)
  }
}

/// A JS number carrying a Rust u64 token (sequences, reservations and deliveries stay far below 2^53).
private func sleepToken(_ value: Double) throws -> UInt64 {
  guard value >= 0, value <= 9_007_199_254_740_991, value.rounded() == value else {
    throw GoatPenRsSleepException("ERR_PEN_SLEEP_REFUSED", "invalid sleep ingress token")
  }
  return UInt64(value)
}

private func sleepInt64(_ value: Double) throws -> Int64 {
  guard value.isFinite, value.rounded() == value, abs(value) <= 9_007_199_254_740_991 else {
    throw GoatPenRsSleepException("ERR_PEN_SLEEP_REFUSED", "invalid sleep ingress duration")
  }
  return Int64(value)
}

private func sleepString(_ options: [String: Any], _ key: String, _ fallback: String? = nil) throws -> String {
  if let value = options[key] as? String { return value }
  if let fallback { return fallback }
  throw GoatPenRsSleepException("ERR_PEN_SLEEP_REFUSED", "missing sleep ingress option \(key)")
}

private func sleepUInt32(_ options: [String: Any], _ key: String, _ fallback: UInt32) throws -> UInt32 {
  guard let raw = options[key] else { return fallback }
  guard let number = raw as? NSNumber, number.doubleValue >= 0, number.doubleValue <= Double(UInt32.max),
    number.doubleValue.rounded() == number.doubleValue else {
    throw GoatPenRsSleepException("ERR_PEN_SLEEP_REFUSED", "invalid sleep ingress option \(key)")
  }
  return number.uint32Value
}

extension GoatPenRsModule {
  /// Called from OnCreate: opens this instance's Rust owner.
  func sleepModuleCreated() { GoatPenRsSleepOwners.shared.created(self) }

  /// Called from OnDestroy: closes this instance's owner, stopping its handles and cancelling their requests.
  func sleepModuleDestroyed() { GoatPenRsSleepOwners.shared.destroyed(self) }

  /// GoatPenRs.Sleep: sleep ingress v2 on Rust (crates/goat2-client-ffi/src/pen_sleep_ffi.rs). JS routes here through
  /// apps/mobile/src/connection/penSleepIngress.ts when the services switch chose Rust for the group.
  func sleepDefinition() -> ClassDefinition {
    let group = GoatPenRsServiceGroup.sleep
    let owners = GoatPenRsSleepOwners.shared
    return Class(group.jsName) {
      StaticFunction("version") { group.rustVersion }

      StaticAsyncFunction("create") { (maxDepth: Int, maxPayload: Int) throws -> [String: String] in
        try sleepCall {
          let created = try penSleepCreate(
            owner: owners.owner(self), maxDepth: UInt32(clamping: maxDepth), maxPayload: UInt32(clamping: maxPayload))
          return ["handleId": created.handleId, "publicKey": created.publicKey, "privateKey": created.privateKey]
        }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("restore") { (state: String, maxDepth: Int, maxPayload: Int) throws -> [String: String] in
        try sleepCall {
          let restored = try penSleepRestore(
            owner: owners.owner(self), stateB64: state, maxDepth: UInt32(clamping: maxDepth),
            maxPayload: UInt32(clamping: maxPayload))
          return ["handleId": restored.handleId, "publicKey": restored.publicKey]
        }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("exportState") { (handleId: String) throws -> String in
        try sleepCall { try penSleepExportState(owner: owners.owner(self), handleId: handleId) }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("setLeaseDuration") { (handleId: String, durationMs: Double) throws in
        try sleepCall {
          try penSleepSetLeaseDuration(owner: owners.owner(self), handleId: handleId, durationMs: sleepInt64(durationMs))
        }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("releaseLease") { (handleId: String, digest: String) throws in
        try sleepCall { try penSleepReleaseLease(owner: owners.owner(self), handleId: handleId, digest: digest) }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("releaseDelivery") { (handleId: String, delivery: Double) throws -> Int in
        try sleepCall {
          Int(try penSleepReleaseDelivery(owner: owners.owner(self), handleId: handleId, delivery: sleepToken(delivery)))
        }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("pinSender") { (handleId: String, nodeId: String, signPub: String) throws in
        try sleepCall {
          try penSleepPinSender(owner: owners.owner(self), handleId: handleId, nodeId: nodeId, signPubB64: signPub)
        }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("setRequireAuth") { (handleId: String, require: Bool) throws in
        try sleepCall { try penSleepSetRequireAuth(owner: owners.owner(self), handleId: handleId, require: require) }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("enqueue") { (handleId: String, envelope: String) throws -> Double in
        try sleepCall {
          Double(try penSleepEnqueue(owner: owners.owner(self), handleId: handleId, envelopeB64: envelope))
        }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("withdraw") { (handleId: String, seq: Double) throws -> Bool in
        try sleepCall { try penSleepWithdraw(owner: owners.owner(self), handleId: handleId, seq: sleepToken(seq)) }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("open") { (handleId: String, envelope: String) throws -> String in
        try sleepCall { try penSleepOpen(owner: owners.owner(self), handleId: handleId, envelopeB64: envelope) }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("drain") { (handleId: String) throws -> [String: Any] in
        try sleepCall {
          let drained = try penSleepDrain(owner: owners.owner(self), handleId: handleId)
          return ["token": Double(drained.token), "json": drained.json]
        }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("settleDrain") { (handleId: String, token: Double, commit: Bool) throws -> Bool in
        try sleepCall {
          try penSleepSettleDrain(owner: owners.owner(self), handleId: handleId, token: sleepToken(token), commit: commit)
        }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("pull") { (options: [String: Any]) throws -> [String: Any] in
        try sleepCall {
          let pulled = try penSleepPullJson(
            owner: owners.owner(self), handleId: try sleepString(options, "handleId"),
            noiseKeyB64: try sleepString(options, "noiseKey"), baseUrl: try sleepString(options, "baseUrl"),
            accountId: try sleepString(options, "accountId"), deviceId: try sleepString(options, "deviceId"),
            cursor: try sleepString(options, "cursor", ""), limit: try sleepUInt32(options, "limit", 0),
            autoAck: (options["autoAck"] as? Bool) ?? false, timeoutMs: try sleepUInt32(options, "timeoutMs", 15_000))
          return ["delivery": Double(pulled.delivery), "json": pulled.json]
        }
      }.runOnQueue(owners.io)
      StaticAsyncFunction("ack") { (options: [String: Any]) throws -> Int in
        try sleepCall {
          Int(try penSleepAck(
            owner: owners.owner(self), handleId: try sleepString(options, "handleId"),
            noiseKeyB64: try sleepString(options, "noiseKey"), baseUrl: try sleepString(options, "baseUrl"),
            accountId: try sleepString(options, "accountId"), deviceId: try sleepString(options, "deviceId"),
            digestCsv: try sleepString(options, "ackIdsCsv"), timeoutMs: try sleepUInt32(options, "timeoutMs", 15_000)))
        }
      }.runOnQueue(owners.io)
      StaticAsyncFunction("post") { (options: [String: Any]) throws -> String in
        try sleepCall {
          try penSleepPostJson(
            owner: owners.owner(self), noiseKeyB64: try sleepString(options, "noiseKey"),
            baseUrl: try sleepString(options, "baseUrl"), accountId: try sleepString(options, "accountId"),
            deviceId: try sleepString(options, "deviceId"), envelopeB64: try sleepString(options, "envelope"),
            timeoutMs: try sleepUInt32(options, "timeoutMs", 15_000))
        }
      }.runOnQueue(owners.io)
      StaticAsyncFunction("seal") { (recipientPub: String, plaintext: String) throws -> String in
        try sleepCall { try penSleepSeal(recipientPubB64: recipientPub, plaintextB64: plaintext) }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("sealSigned") { (recipientPub: String, noiseKey: String, plaintext: String) throws -> String in
        try sleepCall { try penSleepSealSigned(recipientPubB64: recipientPub, noiseKeyB64: noiseKey, plaintextB64: plaintext) }
      }.runOnQueue(owners.control)
      StaticAsyncFunction("stop") { (handleId: String) throws -> Bool in
        try sleepCall { try penSleepStop(owner: owners.owner(self), handleId: handleId) }
      }.runOnQueue(owners.control)
    }
  }
}
