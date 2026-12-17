import ExpoModulesCore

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

extension GoatPenRsModule {
  /// `GoatPenRs.Outbox`: synchronous pass-throughs to one `PenOutboxRegistry` (crates/goat2-client-ffi/src/pen_outbox_ffi.rs),
  /// which validates every argument. The registry belongs to this module instance: a JS reload builds a new module, and
  /// releasing this one drops the registry and zeroizes its outboxes. JS calls go through
  /// `apps/mobile/src/state/penOfflineOutbox.ts`, which takes a pen services ticket for each.
  func outboxDefinition() -> ClassDefinition {
    let group = GoatPenRsServiceGroup.outbox
    let registry = PenOutboxRegistry()
    return Class(group.jsName) {
      StaticFunction("version") { group.rustVersion }
      StaticFunction("closeAll") { () -> Double in Double(registry.closeAll()) }
      StaticFunction("close") { (handle: Double) -> Bool in registry.close(handle: handle) }
      StaticFunction("create") { (options: String) throws -> Double in
        try outboxCall { Double(try registry.create(optionsJson: options)) }
      }
      StaticFunction("restore") { (sealed: String, dekHex: String, identity: String) throws -> Double in
        try outboxCall { Double(try registry.restore(sealed: sealed, dekHex: dekHex, identityJson: identity)) }
      }
      StaticFunction("recipientPublicKey") { (handle: Double) throws -> String in
        try outboxCall { try registry.recipientPublicKey(handle: handle) }
      }
      StaticFunction("uplinkEpoch") { (handle: Double) throws -> Double in
        try outboxCall { Double(try registry.uplinkEpoch(handle: handle)) }
      }
      StaticFunction("tombstone") { (handle: Double) throws -> String in
        try outboxCall { try registry.tombstone(handle: handle) }
      }
      StaticFunction("openDownlinkJson") { (handle: Double, envelope: String, nowMs: Double) throws -> String in
        try outboxCall { try registry.openDownlinkJson(handle: handle, envelope: envelope, nowMs: nowMs) }
      }
      StaticFunction("commitDownlink") { (handle: Double, seq: Double) throws -> Bool in
        try outboxCall { try registry.commitDownlink(handle: handle, seq: seq) }
        return true
      }
      StaticFunction("enqueueApproval") {
        (handle: Double, requestId: String, payload: String, ttlMs: Double, nowMs: Double) throws -> Double in
        try outboxCall {
          Double(try registry.enqueueApproval(handle: handle, requestId: requestId, payload: payload, ttlMs: ttlMs, nowMs: nowMs))
        }
      }
      StaticFunction("leaseJson") { (handle: Double, max: Double, leaseMs: Double, nowMs: Double) throws -> String in
        try outboxCall { try registry.leaseJson(handle: handle, max: max, leaseMs: leaseMs, nowMs: nowMs) }
      }
      StaticFunction("ack") { (handle: Double, token: String, sequencesCsv: String, nowMs: Double) throws -> Double in
        try outboxCall { Double(try registry.ack(handle: handle, token: token, seqCsv: sequencesCsv, nowMs: nowMs)) }
      }
      StaticFunction("release") { (handle: Double, token: String) throws -> Double in
        try outboxCall { Double(try registry.release(handle: handle, token: token)) }
      }
      StaticFunction("purge") { (handle: Double, nowMs: Double) throws -> Double in
        try outboxCall { Double(try registry.purge(handle: handle, nowMs: nowMs)) }
      }
      StaticFunction("pendingCount") { (handle: Double) throws -> Double in
        try outboxCall { Double(try registry.pendingCount(handle: handle)) }
      }
      StaticFunction("exportSealedState") { (handle: Double, dekHex: String) throws -> String in
        try outboxCall { try registry.exportSealedState(handle: handle, dekHex: dekHex) }
      }
      StaticFunction("revoke") { (handle: Double, reason: String, nowMs: Double) throws -> String in
        try outboxCall { try registry.revoke(handle: handle, reason: reason, nowMs: nowMs) }
      }
    }
  }
}
