package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.PenSleepException
import expo.modules.goatpenrs.core.penSleepAck
import expo.modules.goatpenrs.core.penSleepCreate
import expo.modules.goatpenrs.core.penSleepDrain
import expo.modules.goatpenrs.core.penSleepEnqueue
import expo.modules.goatpenrs.core.penSleepExportState
import expo.modules.goatpenrs.core.penSleepOpen
import expo.modules.goatpenrs.core.penSleepOwnerClose
import expo.modules.goatpenrs.core.penSleepOwnerOpen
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
import expo.modules.goatpenrs.core.penSleepWithdraw
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.modules.ModuleDefinitionBuilder
import java.util.IdentityHashMap
import java.util.concurrent.Executors
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher

/** Sleep ingress v2 (relay-hosted sealed queue) on Rust (L2-C-wire). */
internal val SLEEP_SERVICE_GROUP = GoatPenRsServiceGroup(id = "sleep", jsName = "Sleep", rustVersion = 1)

/**
 * A sleep call's error with its JS code: ERR_PEN_SLEEP_REFUSED, _STOPPED, _UNKNOWN_HANDLE or _FATAL (penSleepIngress.ts
 * settles FATAL, and anything it does not know, as a fatal Rust fault that latches the group).
 */
internal class GoatPenRsSleepException(code: String, message: String) : CodedException(code, message, null) {
  companion object {
    fun from(error: Throwable): GoatPenRsSleepException = when (error) {
      is GoatPenRsSleepException -> error
      is PenSleepException.Refused -> GoatPenRsSleepException("ERR_PEN_SLEEP_REFUSED", error.detail)
      is PenSleepException.Stopped -> GoatPenRsSleepException("ERR_PEN_SLEEP_STOPPED", "sleep ingress stopped: ${error.detail}")
      is PenSleepException.UnknownHandle -> GoatPenRsSleepException("ERR_PEN_SLEEP_UNKNOWN_HANDLE", "unknown sleep ingress handle")
      is PenSleepException.Fatal -> GoatPenRsSleepException("ERR_PEN_SLEEP_FATAL", error.detail)
      else -> GoatPenRsSleepException("ERR_PEN_SLEEP_FATAL", error.toString())
    }
  }
}

/**
 * The Rust owner of each live module instance (opened in OnCreate, closed in OnDestroy) and the group's I/O pool. Closing
 * an owner stops every handle it made and cancels their requests, so a JS reload never leaves keys alive.
 */
internal object GoatPenRsSleepOwners {
  /**
   * Local calls: one Rust call each, CPU only (crypto on a bounded envelope, a registry or queue lock held for one
   * operation), never a wait on the network or another thread.
   */
  val control = CoroutineScope(
    SupervisorJob() + Executors.newSingleThreadExecutor { task ->
      Thread(task, "goat-penrs-sleep-control").apply { isDaemon = true }
    }.asCoroutineDispatcher(),
  )

  /**
   * Pull, ACK and post wait on the relay (bounded by their timeout, at most 4 in flight per owner in Rust, aborted by stop
   * or OnDestroy) on four threads of their own, never Expo's shared queue or the control queue, so stop stays prompt.
   */
  val io = CoroutineScope(
    SupervisorJob() + Executors.newFixedThreadPool(4) { task ->
      Thread(task, "goat-penrs-sleep-io").apply { isDaemon = true }
    }.asCoroutineDispatcher(),
  )

  /** A module's owner, or why opening it failed (a Rust fault: calls reject FATAL and JS latches the group). */
  private val owners = IdentityHashMap<GoatPenRsModule, Result<ULong>>()

  fun created(module: GoatPenRsModule) {
    val state = runCatching { penSleepOwnerOpen() }
    val previous = synchronized(owners) { owners.put(module, state) }
    previous?.getOrNull()?.let { runCatching { penSleepOwnerClose(it) } }
  }

  fun destroyed(module: GoatPenRsModule) {
    val state = synchronized(owners) { owners.remove(module) } ?: return
    state.getOrNull()?.let { runCatching { penSleepOwnerClose(it) } }
  }

  fun owner(module: GoatPenRsModule): ULong {
    val state = synchronized(owners) { owners[module] }
      ?: throw GoatPenRsSleepException("ERR_PEN_SLEEP_STOPPED", "sleep ingress stopped: module destroyed")
    return state.getOrElse {
      throw GoatPenRsSleepException("ERR_PEN_SLEEP_FATAL", "sleep ingress owner could not be opened: $it")
    }
  }
}

private inline fun <T> sleepCall(body: () -> T): T = try {
  body()
} catch (error: Throwable) {
  throw GoatPenRsSleepException.from(error)
}

/** A JS number carrying a Rust u64 token (sequences, reservations and deliveries stay far below 2^53). */
private fun sleepToken(value: Double): ULong {
  if (!(value >= 0.0 && value <= 9_007_199_254_740_991.0 && Math.rint(value) == value)) {
    throw GoatPenRsSleepException("ERR_PEN_SLEEP_REFUSED", "invalid sleep ingress token")
  }
  return value.toLong().toULong()
}

private fun sleepInt64(value: Double): Long {
  if (!(value.isFinite() && Math.rint(value) == value && Math.abs(value) <= 9_007_199_254_740_991.0)) {
    throw GoatPenRsSleepException("ERR_PEN_SLEEP_REFUSED", "invalid sleep ingress duration")
  }
  return value.toLong()
}

private fun sleepUInt(value: Int): UInt = if (value < 0) 0u else value.toUInt()

private fun sleepString(options: Map<String, Any?>, key: String, fallback: String? = null): String =
  options[key] as? String ?: fallback
    ?: throw GoatPenRsSleepException("ERR_PEN_SLEEP_REFUSED", "missing sleep ingress option $key")

private fun sleepUInt32(options: Map<String, Any?>, key: String, fallback: UInt): UInt {
  val raw = options[key] ?: return fallback
  val number = (raw as? Number)?.toDouble()
  if (number == null || number < 0.0 || number > UInt.MAX_VALUE.toDouble() || Math.rint(number) != number) {
    throw GoatPenRsSleepException("ERR_PEN_SLEEP_REFUSED", "invalid sleep ingress option $key")
  }
  return number.toLong().toUInt()
}

/** Called from OnCreate: opens this instance's Rust owner. */
internal fun GoatPenRsModule.sleepModuleCreated() = GoatPenRsSleepOwners.created(this)

/** Called from OnDestroy: closes this instance's owner, stopping its handles and cancelling their requests. */
internal fun GoatPenRsModule.sleepModuleDestroyed() = GoatPenRsSleepOwners.destroyed(this)

/**
 * GoatPenRs.Sleep: sleep ingress v2 on Rust (crates/goat2-client-ffi/src/pen_sleep_ffi.rs). JS routes here through
 * apps/mobile/src/connection/penSleepIngress.ts when the services switch chose Rust for the group.
 */
internal fun GoatPenRsModule.sleepDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  val module = this@sleepDefinition
  fun owner() = GoatPenRsSleepOwners.owner(module)
  Class(SLEEP_SERVICE_GROUP.jsName) {
    StaticFunction("version") { SLEEP_SERVICE_GROUP.rustVersion }

    StaticAsyncFunction("create") { maxDepth: Int, maxPayload: Int ->
      sleepCall {
        val created = penSleepCreate(owner(), sleepUInt(maxDepth), sleepUInt(maxPayload))
        mapOf("handleId" to created.handleId, "publicKey" to created.publicKey, "privateKey" to created.privateKey)
      }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("restore") { state: String, maxDepth: Int, maxPayload: Int ->
      sleepCall {
        val restored = penSleepRestore(owner(), state, sleepUInt(maxDepth), sleepUInt(maxPayload))
        mapOf("handleId" to restored.handleId, "publicKey" to restored.publicKey)
      }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("exportState") { handleId: String -> sleepCall { penSleepExportState(owner(), handleId) } }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("setLeaseDuration") { handleId: String, durationMs: Double ->
      sleepCall { penSleepSetLeaseDuration(owner(), handleId, sleepInt64(durationMs)) }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("releaseLease") { handleId: String, digest: String ->
      sleepCall { penSleepReleaseLease(owner(), handleId, digest) }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("releaseDelivery") { handleId: String, delivery: Double ->
      sleepCall { penSleepReleaseDelivery(owner(), handleId, sleepToken(delivery)).toInt() }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("pinSender") { handleId: String, nodeId: String, signPub: String ->
      sleepCall { penSleepPinSender(owner(), handleId, nodeId, signPub) }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("setRequireAuth") { handleId: String, require: Boolean ->
      sleepCall { penSleepSetRequireAuth(owner(), handleId, require) }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("enqueue") { handleId: String, envelope: String ->
      sleepCall { penSleepEnqueue(owner(), handleId, envelope).toDouble() }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("withdraw") { handleId: String, seq: Double ->
      sleepCall { penSleepWithdraw(owner(), handleId, sleepToken(seq)) }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("open") { handleId: String, envelope: String ->
      sleepCall { penSleepOpen(owner(), handleId, envelope) }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("drain") { handleId: String ->
      sleepCall {
        val drained = penSleepDrain(owner(), handleId)
        mapOf("token" to drained.token.toDouble(), "json" to drained.json)
      }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("settleDrain") { handleId: String, token: Double, commit: Boolean ->
      sleepCall { penSleepSettleDrain(owner(), handleId, sleepToken(token), commit) }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("pull") { options: Map<String, Any?> ->
      sleepCall {
        val pulled = penSleepPullJson(
          owner(),
          sleepString(options, "handleId"),
          sleepString(options, "noiseKey"),
          sleepString(options, "baseUrl"),
          sleepString(options, "accountId"),
          sleepString(options, "deviceId"),
          sleepString(options, "cursor", ""),
          sleepUInt32(options, "limit", 0u),
          options["autoAck"] as? Boolean ?: false,
          sleepUInt32(options, "timeoutMs", 15_000u),
        )
        mapOf("delivery" to pulled.delivery.toDouble(), "json" to pulled.json)
      }
    }.runOnQueue(GoatPenRsSleepOwners.io)
    StaticAsyncFunction("ack") { options: Map<String, Any?> ->
      sleepCall {
        penSleepAck(
          owner(),
          sleepString(options, "handleId"),
          sleepString(options, "noiseKey"),
          sleepString(options, "baseUrl"),
          sleepString(options, "accountId"),
          sleepString(options, "deviceId"),
          sleepString(options, "ackIdsCsv"),
          sleepUInt32(options, "timeoutMs", 15_000u),
        ).toInt()
      }
    }.runOnQueue(GoatPenRsSleepOwners.io)
    StaticAsyncFunction("post") { options: Map<String, Any?> ->
      sleepCall {
        penSleepPostJson(
          owner(),
          sleepString(options, "noiseKey"),
          sleepString(options, "baseUrl"),
          sleepString(options, "accountId"),
          sleepString(options, "deviceId"),
          sleepString(options, "envelope"),
          sleepUInt32(options, "timeoutMs", 15_000u),
        )
      }
    }.runOnQueue(GoatPenRsSleepOwners.io)
    StaticAsyncFunction("seal") { recipientPub: String, plaintext: String ->
      sleepCall { penSleepSeal(recipientPub, plaintext) }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("sealSigned") { recipientPub: String, noiseKey: String, plaintext: String ->
      sleepCall { penSleepSealSigned(recipientPub, noiseKey, plaintext) }
    }.runOnQueue(GoatPenRsSleepOwners.control)
    StaticAsyncFunction("stop") { handleId: String -> sleepCall { penSleepStop(owner(), handleId) } }.runOnQueue(GoatPenRsSleepOwners.control)
  }
}
