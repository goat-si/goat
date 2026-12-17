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
 * The module instance's PenOutboxRegistry, built on the first call that needs it, so a phone whose outbox group is off
 * (the default) never constructs the Rust registry; version never touches it.
 */
private class OutboxRegistryCell {
  private var registry: PenOutboxRegistry? = null

  @Synchronized fun get(): PenOutboxRegistry = registry ?: PenOutboxRegistry().also { registry = it }

  @Synchronized fun existing(): PenOutboxRegistry? = registry
}

/**
 * GoatPenRs.Outbox: synchronous pass-throughs to one PenOutboxRegistry (crates/goat2-client-ffi/src/pen_outbox_ffi.rs),
 * which validates every argument. The registry belongs to this module instance: a JS reload builds a new module, and the
 * old registry is freed (its outboxes zeroized) when the old module is collected. JS calls go through
 * apps/mobile/src/state/penOfflineOutbox.ts, which takes a pen services ticket for each.
 */
internal fun GoatPenRsModule.outboxDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  val cell = OutboxRegistryCell()
  Class(OUTBOX_SERVICE_GROUP.jsName) {
    StaticFunction("version") { OUTBOX_SERVICE_GROUP.rustVersion }
    StaticFunction("closeAll") { (cell.existing()?.closeAll() ?: 0u).toDouble() }
    StaticFunction("close") { handle: Double -> cell.existing()?.close(handle) ?: false }
    StaticFunction("create") { options: String -> outboxCall { cell.get().create(options).toDouble() } }
    StaticFunction("restore") { sealed: String, dekHex: String, identity: String ->
      outboxCall { cell.get().restore(sealed, dekHex, identity).toDouble() }
    }
    StaticFunction("recipientPublicKey") { handle: Double -> outboxCall { cell.get().recipientPublicKey(handle) } }
    StaticFunction("uplinkEpoch") { handle: Double -> outboxCall { cell.get().uplinkEpoch(handle).toDouble() } }
    StaticFunction("tombstone") { handle: Double -> outboxCall { cell.get().tombstone(handle) } }
    StaticFunction("openDownlinkJson") { handle: Double, envelope: String, nowMs: Double ->
      outboxCall { cell.get().openDownlinkJson(handle, envelope, nowMs) }
    }
    StaticFunction("commitDownlink") { handle: Double, seq: Double ->
      outboxCall { cell.get().commitDownlink(handle, seq) }
      true
    }
    StaticFunction("enqueueApproval") { handle: Double, requestId: String, payload: String, ttlMs: Double, nowMs: Double ->
      outboxCall { cell.get().enqueueApproval(handle, requestId, payload, ttlMs, nowMs).toDouble() }
    }
    StaticFunction("leaseJson") { handle: Double, max: Double, leaseMs: Double, nowMs: Double ->
      outboxCall { cell.get().leaseJson(handle, max, leaseMs, nowMs) }
    }
    StaticFunction("ack") { handle: Double, token: String, sequencesCsv: String, nowMs: Double ->
      outboxCall { cell.get().ack(handle, token, sequencesCsv, nowMs).toDouble() }
    }
    StaticFunction("release") { handle: Double, token: String -> outboxCall { cell.get().release(handle, token).toDouble() } }
    StaticFunction("purge") { handle: Double, nowMs: Double -> outboxCall { cell.get().purge(handle, nowMs).toDouble() } }
    StaticFunction("pendingCount") { handle: Double -> outboxCall { cell.get().pendingCount(handle).toDouble() } }
    StaticFunction("exportSealedState") { handle: Double, dekHex: String ->
      outboxCall { cell.get().exportSealedState(handle, dekHex) }
    }
    StaticFunction("revoke") { handle: Double, reason: String, nowMs: Double ->
      outboxCall { cell.get().revoke(handle, reason, nowMs) }
    }
  }
}
