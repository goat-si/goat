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
import expo.modules.kotlin.Promise
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.modules.ModuleDefinitionBuilder
import java.util.IdentityHashMap
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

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
      is PenSleepException.Refused -> GoatPenRsSleepException("ERR_PEN_SLEEP_REFUSED", error.message)
      is PenSleepException.Stopped -> GoatPenRsSleepException("ERR_PEN_SLEEP_STOPPED", "sleep ingress stopped: ${error.message}")
      is PenSleepException.UnknownHandle -> GoatPenRsSleepException("ERR_PEN_SLEEP_UNKNOWN_HANDLE", "unknown sleep ingress handle")
      is PenSleepException.Fatal -> GoatPenRsSleepException("ERR_PEN_SLEEP_FATAL", error.message)
      else -> GoatPenRsSleepException("ERR_PEN_SLEEP_FATAL", error.toString())
    }
  }
}

/**
 * The Rust owner of each live module instance (opened in OnCreate, closed in OnDestroy) and the group's I/O pool. Closing
 * an owner stops every handle it made and cancels their requests, so a JS reload never leaves keys alive.
 */
internal object GoatPenRsSleepOwners {
  /** Pull, ACK and post wait on the network; they never run on Expo's queue, so stop and the other calls stay prompt. */
  val io: ExecutorService = Executors.newFixedThreadPool(4) { task ->
    Thread(task, "goat-penrs-sleep-io").apply { isDaemon = true }
  }

  private val owners = IdentityHashMap<GoatPenRsModule, ULong>()

  fun created(module: GoatPenRsModule) {
    val owner = runCatching { penSleepOwnerOpen() }.getOrNull() ?: return
    val previous = synchronized(owners) { owners.put(module, owner) }
    if (previous != null) runCatching { penSleepOwnerClose(previous) }
  }

  fun destroyed(module: GoatPenRsModule) {
    val owner = synchronized(owners) { owners.remove(module) } ?: return
    runCatching { penSleepOwnerClose(owner) }
  }

  fun owner(module: GoatPenRsModule): ULong =
    synchronized(owners) { owners[module] }
      ?: throw GoatPenRsSleepException("ERR_PEN_SLEEP_STOPPED", "sleep ingress stopped: module destroyed")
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

/** Runs a network call on the group's I/O pool and settles its promise there. */
private fun GoatPenRsModule.sleepIo(promise: Promise, body: (ULong) -> Any?) {
  val owner = try {
    GoatPenRsSleepOwners.owner(this)
  } catch (error: Throwable) {
    promise.reject(GoatPenRsSleepException.from(error))
    return
  }
  GoatPenRsSleepOwners.io.execute {
    try {
      promise.resolve(sleepCall { body(owner) })
    } catch (error: Throwable) {
      promise.reject(GoatPenRsSleepException.from(error))
    }
  }
}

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
    }
    StaticAsyncFunction("restore") { state: String, maxDepth: Int, maxPayload: Int ->
      sleepCall {
        val restored = penSleepRestore(owner(), state, sleepUInt(maxDepth), sleepUInt(maxPayload))
        mapOf("handleId" to restored.handleId, "publicKey" to restored.publicKey)
      }
    }
    StaticAsyncFunction("exportState") { handleId: String -> sleepCall { penSleepExportState(owner(), handleId) } }
    StaticAsyncFunction("setLeaseDuration") { handleId: String, durationMs: Double ->
      sleepCall { penSleepSetLeaseDuration(owner(), handleId, sleepInt64(durationMs)) }
    }
    StaticAsyncFunction("releaseLease") { handleId: String, digest: String ->
      sleepCall { penSleepReleaseLease(owner(), handleId, digest) }
    }
    StaticAsyncFunction("releaseDelivery") { handleId: String, delivery: Double ->
      sleepCall { penSleepReleaseDelivery(owner(), handleId, sleepToken(delivery)).toInt() }
    }
    StaticAsyncFunction("pinSender") { handleId: String, nodeId: String, signPub: String ->
      sleepCall { penSleepPinSender(owner(), handleId, nodeId, signPub) }
    }
    StaticAsyncFunction("setRequireAuth") { handleId: String, require: Boolean ->
      sleepCall { penSleepSetRequireAuth(owner(), handleId, require) }
    }
    StaticAsyncFunction("enqueue") { handleId: String, envelope: String ->
      sleepCall { penSleepEnqueue(owner(), handleId, envelope).toDouble() }
    }
    StaticAsyncFunction("withdraw") { handleId: String, seq: Double ->
      sleepCall { penSleepWithdraw(owner(), handleId, sleepToken(seq)) }
    }
    StaticAsyncFunction("open") { handleId: String, envelope: String ->
      sleepCall { penSleepOpen(owner(), handleId, envelope) }
    }
    StaticAsyncFunction("drain") { handleId: String ->
      sleepCall {
        val drained = penSleepDrain(owner(), handleId)
        mapOf("token" to drained.token.toDouble(), "json" to drained.json)
      }
    }
    StaticAsyncFunction("settleDrain") { handleId: String, token: Double, commit: Boolean ->
      sleepCall { penSleepSettleDrain(owner(), handleId, sleepToken(token), commit) }
    }
    StaticAsyncFunction("pull") { options: Map<String, Any?>, promise: Promise ->
      module.sleepIo(promise) { owner ->
        val pulled = penSleepPullJson(
          owner,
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
    }
    StaticAsyncFunction("ack") { options: Map<String, Any?>, promise: Promise ->
      module.sleepIo(promise) { owner ->
        penSleepAck(
          owner,
          sleepString(options, "handleId"),
          sleepString(options, "noiseKey"),
          sleepString(options, "baseUrl"),
          sleepString(options, "accountId"),
          sleepString(options, "deviceId"),
          sleepString(options, "ackIdsCsv"),
          sleepUInt32(options, "timeoutMs", 15_000u),
        ).toInt()
      }
    }
    StaticAsyncFunction("post") { options: Map<String, Any?>, promise: Promise ->
      module.sleepIo(promise) { owner ->
        penSleepPostJson(
          owner,
          sleepString(options, "noiseKey"),
          sleepString(options, "baseUrl"),
          sleepString(options, "accountId"),
          sleepString(options, "deviceId"),
          sleepString(options, "envelope"),
          sleepUInt32(options, "timeoutMs", 15_000u),
        )
      }
    }
    StaticAsyncFunction("seal") { recipientPub: String, plaintext: String ->
      sleepCall { penSleepSeal(recipientPub, plaintext) }
    }
    StaticAsyncFunction("sealSigned") { recipientPub: String, noiseKey: String, plaintext: String ->
      sleepCall { penSleepSealSigned(recipientPub, noiseKey, plaintext) }
    }
    StaticAsyncFunction("stop") { handleId: String -> sleepCall { penSleepStop(owner(), handleId) } }
  }
}
