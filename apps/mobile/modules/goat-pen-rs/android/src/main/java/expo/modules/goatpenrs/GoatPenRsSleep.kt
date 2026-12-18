package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.GoatPenSleepFailure
import expo.modules.goatpenrs.core.GoatPenSleepOwners
import expo.modules.goatpenrs.core.penSleepAck
import expo.modules.goatpenrs.core.penSleepCreate
import expo.modules.goatpenrs.core.penSleepDrain
import expo.modules.goatpenrs.core.penSleepEnqueue
import expo.modules.goatpenrs.core.penSleepExportState
import expo.modules.goatpenrs.core.penSleepInt64
import expo.modules.goatpenrs.core.penSleepOpen
import expo.modules.goatpenrs.core.penSleepPinSender
import expo.modules.goatpenrs.core.penSleepPostJson
import expo.modules.goatpenrs.core.penSleepPullJson
import expo.modules.goatpenrs.core.penSleepReleaseDelivery
import expo.modules.goatpenrs.core.penSleepReleaseLease
import expo.modules.goatpenrs.core.penSleepRestore
import expo.modules.goatpenrs.core.penSleepSeal
import expo.modules.goatpenrs.core.penSleepSealSigned
import expo.modules.goatpenrs.core.penSleepSetLeaseDuration
import expo.modules.goatpenrs.core.penSleepSetRequireAuth
import expo.modules.goatpenrs.core.penSleepSettleDrain
import expo.modules.goatpenrs.core.penSleepStop
import expo.modules.goatpenrs.core.penSleepString
import expo.modules.goatpenrs.core.penSleepToken
import expo.modules.goatpenrs.core.penSleepUInt
import expo.modules.goatpenrs.core.penSleepUInt32
import expo.modules.goatpenrs.core.penSleepWithdraw
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.modules.ModuleDefinitionBuilder

/** Sleep ingress v2 (relay-hosted sealed queue) on Rust (L2-C-wire): thin Expo adapter over :goat-pen-core. */
internal val SLEEP_SERVICE_GROUP = GoatPenRsServiceGroup(id = "sleep", jsName = "Sleep", rustVersion = 1)

private inline fun <T> sleepCall(body: () -> T): T = try {
  body()
} catch (error: Throwable) {
  val failure = GoatPenSleepFailure.from(error)
  throw CodedException(failure.code, failure.message, null)
}

internal fun GoatPenRsModule.sleepModuleCreated() = GoatPenSleepOwners.created(this)

/** Called from OnDestroy: closes this instance's owner, stopping its handles and cancelling their requests. */
internal fun GoatPenRsModule.sleepModuleDestroyed() = GoatPenSleepOwners.destroyed(this)

/**
 * GoatPenRs.Sleep: sleep ingress v2 on Rust (crates/goat2-client-ffi/src/pen_sleep_ffi.rs). JS routes here through
 * apps/mobile/src/connection/penSleepIngress.ts when the services switch chose Rust for the group.
 */
internal fun GoatPenRsModule.sleepDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  val module = this@sleepDefinition
  fun owner() = GoatPenSleepOwners.owner(module)
  Class(SLEEP_SERVICE_GROUP.jsName) {
    StaticFunction("version") { SLEEP_SERVICE_GROUP.rustVersion }

    StaticAsyncFunction("create") { maxDepth: Int, maxPayload: Int ->
      sleepCall {
        val created = penSleepCreate(owner(), penSleepUInt(maxDepth), penSleepUInt(maxPayload))
        mapOf("handleId" to created.handleId, "publicKey" to created.publicKey, "privateKey" to created.privateKey)
      }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("restore") { state: String, maxDepth: Int, maxPayload: Int ->
      sleepCall {
        val restored = penSleepRestore(owner(), state, penSleepUInt(maxDepth), penSleepUInt(maxPayload))
        mapOf("handleId" to restored.handleId, "publicKey" to restored.publicKey)
      }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("exportState") { handleId: String -> sleepCall { penSleepExportState(owner(), handleId) } }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("setLeaseDuration") { handleId: String, durationMs: Double ->
      sleepCall { penSleepSetLeaseDuration(owner(), handleId, penSleepInt64(durationMs)) }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("releaseLease") { handleId: String, digest: String ->
      sleepCall { penSleepReleaseLease(owner(), handleId, digest) }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("releaseDelivery") { handleId: String, delivery: Double ->
      sleepCall { penSleepReleaseDelivery(owner(), handleId, penSleepToken(delivery)).toInt() }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("pinSender") { handleId: String, nodeId: String, signPub: String ->
      sleepCall { penSleepPinSender(owner(), handleId, nodeId, signPub) }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("setRequireAuth") { handleId: String, require: Boolean ->
      sleepCall { penSleepSetRequireAuth(owner(), handleId, require) }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("enqueue") { handleId: String, envelope: String ->
      sleepCall { penSleepEnqueue(owner(), handleId, envelope).toDouble() }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("withdraw") { handleId: String, seq: Double ->
      sleepCall { penSleepWithdraw(owner(), handleId, penSleepToken(seq)) }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("open") { handleId: String, envelope: String ->
      sleepCall { penSleepOpen(owner(), handleId, envelope) }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("drain") { handleId: String ->
      sleepCall {
        val drained = penSleepDrain(owner(), handleId)
        mapOf("token" to drained.token.toDouble(), "json" to drained.json)
      }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("settleDrain") { handleId: String, token: Double, commit: Boolean ->
      sleepCall { penSleepSettleDrain(owner(), handleId, penSleepToken(token), commit) }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("pull") { options: Map<String, Any?> ->
      sleepCall {
        val pulled = penSleepPullJson(
          owner(),
          penSleepString(options, "handleId"),
          penSleepString(options, "noiseKey"),
          penSleepString(options, "baseUrl"),
          penSleepString(options, "accountId"),
          penSleepString(options, "deviceId"),
          penSleepString(options, "cursor", ""),
          penSleepUInt32(options, "limit", 0u),
          options["autoAck"] as? Boolean ?: false,
          penSleepUInt32(options, "timeoutMs", 15_000u),
        )
        mapOf("delivery" to pulled.delivery.toDouble(), "json" to pulled.json)
      }
    }.runOnQueue(GoatPenSleepOwners.io)
    StaticAsyncFunction("ack") { options: Map<String, Any?> ->
      sleepCall {
        penSleepAck(
          owner(),
          penSleepString(options, "handleId"),
          penSleepString(options, "noiseKey"),
          penSleepString(options, "baseUrl"),
          penSleepString(options, "accountId"),
          penSleepString(options, "deviceId"),
          penSleepString(options, "ackIdsCsv"),
          penSleepUInt32(options, "timeoutMs", 15_000u),
        ).toInt()
      }
    }.runOnQueue(GoatPenSleepOwners.io)
    StaticAsyncFunction("post") { options: Map<String, Any?> ->
      sleepCall {
        penSleepPostJson(
          owner(),
          penSleepString(options, "noiseKey"),
          penSleepString(options, "baseUrl"),
          penSleepString(options, "accountId"),
          penSleepString(options, "deviceId"),
          penSleepString(options, "envelope"),
          penSleepUInt32(options, "timeoutMs", 15_000u),
        )
      }
    }.runOnQueue(GoatPenSleepOwners.io)
    StaticAsyncFunction("seal") { recipientPub: String, plaintext: String ->
      sleepCall { penSleepSeal(recipientPub, plaintext) }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("sealSigned") { recipientPub: String, noiseKey: String, plaintext: String ->
      sleepCall { penSleepSealSigned(recipientPub, noiseKey, plaintext) }
    }.runOnQueue(GoatPenSleepOwners.control)
    StaticAsyncFunction("stop") { handleId: String -> sleepCall { penSleepStop(owner(), handleId) } }.runOnQueue(GoatPenSleepOwners.control)
  }
}
