package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.PenOutboxException
import expo.modules.goatpenrs.core.PenOutboxRegistry
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.modules.ModuleDefinitionBuilder

/** The phone's offline approval outbox v3 (L2-D-wire). It has no Go fallback: off until the group is configured rust. */
internal val OUTBOX_SERVICE_GROUP = GoatPenRsServiceGroup(id = "outbox", jsName = "Outbox", rustVersion = 1)

/** Rethrows the Rust outbox error as a coded JS error: error.code is the ERR_* code. */
private inline fun <T> outboxCall(body: () -> T): T =
  try {
    body()
  } catch (error: PenOutboxException.Failed) {
    throw CodedException(error.code, "${error.code}: ${error.reason}", null)
  }

/**
 * GoatPenRs.Outbox: synchronous pass-throughs to one PenOutboxRegistry (crates/goat2-client-ffi/src/pen_outbox_ffi.rs),
 * which validates every argument. The registry belongs to this module instance: a JS reload builds a new module, and the
 * old registry is freed (its outboxes zeroized) when the old module is collected. JS calls go through
 * apps/mobile/src/state/penOfflineOutbox.ts, which takes a pen services ticket for each.
 */
internal fun GoatPenRsModule.outboxDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  val registry = PenOutboxRegistry()
  Class(OUTBOX_SERVICE_GROUP.jsName) {
    StaticFunction("version") { OUTBOX_SERVICE_GROUP.rustVersion }
    StaticFunction("closeAll") { registry.closeAll().toDouble() }
    StaticFunction("close") { handle: Double -> registry.close(handle) }
    StaticFunction("create") { options: String -> outboxCall { registry.create(options).toDouble() } }
    StaticFunction("restore") { sealed: String, dekHex: String, identity: String ->
      outboxCall { registry.restore(sealed, dekHex, identity).toDouble() }
    }
    StaticFunction("recipientPublicKey") { handle: Double -> outboxCall { registry.recipientPublicKey(handle) } }
    StaticFunction("uplinkEpoch") { handle: Double -> outboxCall { registry.uplinkEpoch(handle).toDouble() } }
    StaticFunction("tombstone") { handle: Double -> outboxCall { registry.tombstone(handle) } }
    StaticFunction("openDownlinkJson") { handle: Double, envelope: String, nowMs: Double ->
      outboxCall { registry.openDownlinkJson(handle, envelope, nowMs) }
    }
    StaticFunction("commitDownlink") { handle: Double, seq: Double ->
      outboxCall { registry.commitDownlink(handle, seq) }
      true
    }
    StaticFunction("enqueueApproval") { handle: Double, requestId: String, payload: String, ttlMs: Double, nowMs: Double ->
      outboxCall { registry.enqueueApproval(handle, requestId, payload, ttlMs, nowMs).toDouble() }
    }
    StaticFunction("leaseJson") { handle: Double, max: Double, leaseMs: Double, nowMs: Double ->
      outboxCall { registry.leaseJson(handle, max, leaseMs, nowMs) }
    }
    StaticFunction("ack") { handle: Double, token: String, sequencesCsv: String, nowMs: Double ->
      outboxCall { registry.ack(handle, token, sequencesCsv, nowMs).toDouble() }
    }
    StaticFunction("release") { handle: Double, token: String -> outboxCall { registry.release(handle, token).toDouble() } }
    StaticFunction("purge") { handle: Double, nowMs: Double -> outboxCall { registry.purge(handle, nowMs).toDouble() } }
    StaticFunction("pendingCount") { handle: Double -> outboxCall { registry.pendingCount(handle).toDouble() } }
    StaticFunction("exportSealedState") { handle: Double, dekHex: String ->
      outboxCall { registry.exportSealedState(handle, dekHex) }
    }
    StaticFunction("revoke") { handle: Double, reason: String, nowMs: Double ->
      outboxCall { registry.revoke(handle, reason, nowMs) }
    }
  }
}
