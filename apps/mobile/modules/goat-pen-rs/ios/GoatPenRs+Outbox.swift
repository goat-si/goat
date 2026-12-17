import ExpoModulesCore
import Foundation

extension GoatPenRsServiceGroup {
  /// The phone's offline approval outbox v3 (L2-D-wire). It has no Go fallback: off until the group is configured rust.
  static let outbox = GoatPenRsServiceGroup(id: "outbox", jsName: "Outbox", rustVersion: 1, events: [])
}

/// Rethrows the Rust outbox error as a coded JS error: `error.code` is the ERR_* code
/// (`apps/mobile/src/state/encrypted-approval-outbox.ts` `offlineErrorCode`).
private func outboxCall<T>(_ body: () throws -> T) throws -> T {
  do {
    return try body()
  } catch let PenOutboxError.Failed(code, reason) {
    throw Exception(name: code, description: "\(code): \(reason)", code: code)
  }
}

/// The module instance's `PenOutboxRegistry`, built on the first call that needs it, so a phone whose outbox group is off
/// (the default) never constructs the Rust registry; `version` never touches it.
private final class OutboxRegistryCell: @unchecked Sendable {
  private let lock = NSLock()
  private var registry: PenOutboxRegistry?

  func get() -> PenOutboxRegistry {
    lock.lock()
    defer { lock.unlock() }
    if let registry { return registry }
    let made = PenOutboxRegistry()
    registry = made
    return made
  }

  func existing() -> PenOutboxRegistry? {
    lock.lock()
    defer { lock.unlock() }
    return registry
  }
}

extension GoatPenRsModule {
  /// `GoatPenRs.Outbox`: synchronous pass-throughs to one `PenOutboxRegistry` (crates/goat2-client-ffi/src/pen_outbox_ffi.rs),
  /// which validates every argument. The registry belongs to this module instance: a JS reload builds a new module, and
  /// releasing this one drops the registry and zeroizes its outboxes. JS calls go through
  /// `apps/mobile/src/state/penOfflineOutbox.ts`, which takes a pen services ticket for each.
  func outboxDefinition() -> ClassDefinition {
    let group = GoatPenRsServiceGroup.outbox
    let cell = OutboxRegistryCell()
    return Class(group.jsName) {
      StaticFunction("version") { group.rustVersion }
      StaticFunction("closeAll") { () -> Double in Double(cell.existing()?.closeAll() ?? 0) }
      StaticFunction("close") { (handle: Double) -> Bool in cell.existing()?.close(handle: handle) ?? false }
      StaticFunction("create") { (options: String) throws -> Double in
        try outboxCall { Double(try cell.get().create(optionsJson: options)) }
      }
      StaticFunction("restore") { (sealed: String, dekHex: String, identity: String) throws -> Double in
        try outboxCall { Double(try cell.get().restore(sealed: sealed, dekHex: dekHex, identityJson: identity)) }
      }
      StaticFunction("recipientPublicKey") { (handle: Double) throws -> String in
        try outboxCall { try cell.get().recipientPublicKey(handle: handle) }
      }
      StaticFunction("uplinkEpoch") { (handle: Double) throws -> Double in
        try outboxCall { Double(try cell.get().uplinkEpoch(handle: handle)) }
      }
      StaticFunction("tombstone") { (handle: Double) throws -> String in
        try outboxCall { try cell.get().tombstone(handle: handle) }
      }
      StaticFunction("openDownlinkJson") { (handle: Double, envelope: String, nowMs: Double) throws -> String in
        try outboxCall { try cell.get().openDownlinkJson(handle: handle, envelope: envelope, nowMs: nowMs) }
      }
      StaticFunction("commitDownlink") { (handle: Double, seq: Double) throws -> Bool in
        try outboxCall { try cell.get().commitDownlink(handle: handle, seq: seq) }
        return true
      }
      StaticFunction("enqueueApproval") {
        (handle: Double, requestId: String, payload: String, ttlMs: Double, nowMs: Double) throws -> Double in
        try outboxCall {
          Double(try cell.get().enqueueApproval(handle: handle, requestId: requestId, payload: payload, ttlMs: ttlMs, nowMs: nowMs))
        }
      }
      StaticFunction("leaseJson") { (handle: Double, max: Double, leaseMs: Double, nowMs: Double) throws -> String in
        try outboxCall { try cell.get().leaseJson(handle: handle, max: max, leaseMs: leaseMs, nowMs: nowMs) }
      }
      StaticFunction("ack") { (handle: Double, token: String, sequencesCsv: String, nowMs: Double) throws -> Double in
        try outboxCall { Double(try cell.get().ack(handle: handle, token: token, seqCsv: sequencesCsv, nowMs: nowMs)) }
      }
      StaticFunction("release") { (handle: Double, token: String) throws -> Double in
        try outboxCall { Double(try cell.get().release(handle: handle, token: token)) }
      }
      StaticFunction("purge") { (handle: Double, nowMs: Double) throws -> Double in
        try outboxCall { Double(try cell.get().purge(handle: handle, nowMs: nowMs)) }
      }
      StaticFunction("pendingCount") { (handle: Double) throws -> Double in
        try outboxCall { Double(try cell.get().pendingCount(handle: handle)) }
      }
      StaticFunction("exportSealedState") { (handle: Double, dekHex: String) throws -> String in
        try outboxCall { try cell.get().exportSealedState(handle: handle, dekHex: dekHex) }
      }
      StaticFunction("revoke") { (handle: Double, reason: String, nowMs: Double) throws -> String in
        try outboxCall { try cell.get().revoke(handle: handle, reason: reason, nowMs: nowMs) }
      }
    }
  }
}
