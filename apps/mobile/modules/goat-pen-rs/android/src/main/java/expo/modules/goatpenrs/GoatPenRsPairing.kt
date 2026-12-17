package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.PenAccountRoomEvents
import expo.modules.goatpenrs.core.PenChannel
import expo.modules.goatpenrs.core.PenPairingService
import expo.modules.goatpenrs.core.PenServiceDial
import expo.modules.goatpenrs.core.PenServiceException
import expo.modules.goatpenrs.core.defaultPenPairingConfig
import expo.modules.goatpenrs.core.penPairingIdentityFromNoiseKey
import expo.modules.goatpenrs.core.penPairingNewIdentity
import expo.modules.kotlin.Promise
import expo.modules.kotlin.exception.CodedException
import expo.modules.kotlin.modules.ModuleDefinitionBuilder
import java.util.WeakHashMap
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

internal const val PAIRING_PRESENCE_EVENT = "onPairingAccountRoomPresence"
internal const val PAIRING_STATE_EVENT = "onPairingAccountRoomState"
internal const val PAIRING_ERROR_EVENT = "onPairingAccountRoomError"

/** Pairing, device and Apple login, account admission, the room key, the account room and push over Pen (L2-A-wire). */
internal val PAIRING_SERVICE_GROUP = GoatPenRsServiceGroup(id = "pairing", jsName = "Pairing", rustVersion = 1,
  events = listOf(PAIRING_PRESENCE_EVENT, PAIRING_STATE_EVENT, PAIRING_ERROR_EVENT),
)

/** One pairing group call that failed: [code] is the JS error code (the Go bridge's), [message] its constant text. */
internal class GoatPenPairingFailure(val code: String, override val message: String) : Exception(message) {
  companion object {
    fun invalid(what: String) = GoatPenPairingFailure("ERR_PEN_INVALID_ARGUMENT", "invalid $what")
  }
}

/**
 * The pairing service group's native side (Phase 2 L2-A-wire): JS option maps to the Rust [PenPairingService]
 * (crates/goat2-client-ffi/src/pen_pairing_ffi.rs) and back, Rust errors to the Go bridge's JS codes, account room events
 * to module events. Every call blocks its caller (never the JS thread): run it on [pairingExecutor].
 *
 * iOS twin: ios/GoatPenPairingBridge.swift.
 */
internal class GoatPenPairingBridge(
  private val service: PenPairingService,
  emit: (name: String, body: Map<String, Any?>) -> Unit,
) {
  private class RoomEvents(private val emit: (String, Map<String, Any?>) -> Unit) : PenAccountRoomEvents {
    override fun onPresence(roomId: String, snapshotJson: String) =
      emit(PAIRING_PRESENCE_EVENT, mapOf("roomId" to roomId, "snapshotJson" to snapshotJson))

    override fun onState(roomId: String, state: String) = emit(PAIRING_STATE_EVENT, mapOf("roomId" to roomId, "state" to state))

    override fun onError(roomId: String, message: String) =
      emit(PAIRING_ERROR_EVENT, mapOf("roomId" to roomId, "message" to message))
  }

  private val events = RoomEvents(emit)

  /** Closes admission, ends in-flight calls and releases every stream and room (the module's OnDestroy). */
  fun shutdown() = service.shutdown()

  fun compiledRelays(): List<String> = service.compiledRelays()

  fun pairOpen(o: Map<String, Any?>): Map<String, Any?> {
    val dial = dial(o)
    val secret = string(o, "inviteSecret")
    val opened = call { service.pairOpen(dial, secret) }
    return mapOf(
      "pairingId" to opened.pairingId,
      "code" to opened.code,
      "sas" to opened.sasB64,
      "handshakeHash" to opened.handshakeHashB64,
    )
  }

  fun pairRequest(o: Map<String, Any?>): Map<String, Any?> {
    val id = string(o, "pairingId")
    val method = string(o, "method")
    val path = string(o, "path")
    val body = o["body"] as? String ?: ""
    val timeout = timeout(o)
    val response = call { service.pairRequest(id, method, path, body, timeout) }
    return mapOf("status" to response.status.toInt(), "body" to response.body)
  }

  fun pairClose(o: Map<String, Any?>) = service.pairClose(string(o, "pairingId"))

  fun pairProbe(o: Map<String, Any?>): Boolean {
    val dial = dial(o)
    val path = string(o, "path")
    return call { service.pairProbe(dial, path) }
  }

  fun readFirstFrame(o: Map<String, Any?>): String {
    val dial = dial(o)
    val path = string(o, "path")
    return call { service.pairReadFirstFrame(dial, path, dial.timeoutMs) }
  }

  fun startDeviceLogin(o: Map<String, Any?>): String {
    val key = string(o, "noiseKey")
    val url = string(o, "loginUrl")
    val provider = o["provider"] as? String ?: "google"
    val name = o["deviceName"] as? String ?: "Android"
    val timeout = timeout(o)
    return call { service.startDeviceLogin(key, url, provider, name, timeout) }
  }

  fun pollDeviceToken(o: Map<String, Any?>): String {
    val key = string(o, "noiseKey")
    val url = string(o, "loginUrl")
    val code = string(o, "deviceCode")
    val timeout = timeout(o)
    return call { service.pollDeviceToken(key, url, code, timeout) }
  }

  /** Every failure, missing input included, is the one opaque Apple error. */
  fun signInWithApple(o: Map<String, Any?>): String {
    val opaque = GoatPenPairingFailure("ERR_PEN_APPLE_SIGN_IN", "Apple sign-in could not be completed.")
    val key = o["noiseKey"] as? String ?: throw opaque
    val url = o["loginUrl"] as? String ?: throw opaque
    val name = o["deviceName"] as? String ?: throw opaque
    val token = o["identityToken"] as? String ?: throw opaque
    val nonce = o["nonce"] as? String ?: throw opaque
    val authorization = o["authorizationCode"] as? String ?: ""
    return call { service.signInWithApple(key, url, name, token, authorization, nonce, DEFAULT_TIMEOUT_MS) }
  }

  fun requestAccountPhoneAdmit(o: Map<String, Any?>): String {
    val dial = dial(o)
    val assertion = string(o, "assertionJson")
    val name = o["deviceName"] as? String ?: "Android"
    val platform = o["platform"] as? String ?: "android"
    return call { service.requestAccountPhoneAdmit(dial, assertion, name, platform) }
  }

  fun fetchAccountRoomKey(o: Map<String, Any?>): String {
    val dial = dial(o)
    return call { service.fetchAccountRoomKey(dial) }
  }

  fun subscribeAccountRoom(o: Map<String, Any?>): String {
    val key = string(o, "noiseKey")
    val account = string(o, "accountId")
    val roomKey = string(o, "roomKey")
    val relay = string(o, "relayUrl")
    val entitlement = o["entitlement"] as? String ?: ""
    return call { service.subscribeAccountRoom(key, account, roomKey, relay, entitlement, events) }
  }

  fun updateAccountRoomNetworkState(o: Map<String, Any?>) {
    val room = string(o, "roomId")
    val state = string(o, "state")
    call { service.updateAccountRoomNetworkState(room, state) }
  }

  fun stopAccountRoom(o: Map<String, Any?>) = service.stopAccountRoom(string(o, "roomId"))

  fun registerPushDevice(o: Map<String, Any?>): Map<String, Any?> {
    val key = string(o, "noiseKey")
    val base = string(o, "baseUrl")
    val account = string(o, "accountId")
    val device = string(o, "deviceId")
    val platform = string(o, "platform")
    val token = string(o, "pushToken")
    val environment = o["environment"] as? String ?: "production"
    val entitlement = o["entitlement"] as? String ?: ""
    val timeout = timeout(o)
    val r = call { service.registerPushDevice(key, base, account, device, platform, token, environment, entitlement, timeout) }
    return mapOf(
      "deviceId" to r.deviceId,
      "statusCode" to r.statusCode.toInt(),
      "registered" to r.registered,
      "registeredAtMs" to r.registeredAtMs.toDouble(),
    )
  }

  fun unregisterPushDevice(o: Map<String, Any?>) {
    val key = string(o, "noiseKey")
    val base = string(o, "baseUrl")
    val account = string(o, "accountId")
    val device = string(o, "deviceId")
    val entitlement = o["entitlement"] as? String ?: ""
    val timeout = timeout(o)
    call { service.unregisterPushDevice(key, base, account, device, entitlement, timeout) }
  }

  companion object {
    /** The Go bridge's bound when JS gives none. */
    val DEFAULT_TIMEOUT_MS: ULong = 15_000uL

    /** The production service of [channel] (relay allowlist enforced, no loopback). */
    fun production(channel: PenChannel, emit: (String, Map<String, Any?>) -> Unit): GoatPenPairingBridge =
      GoatPenPairingBridge(PenPairingService(defaultPenPairingConfig().copy(channel = channel)), emit)

    fun newIdentity(): Map<String, Any?> {
      val id = call { penPairingNewIdentity() }
      return mapOf("noiseKey" to (id.noiseKeyB64 ?: ""), "noisePub" to id.noisePubB64, "signPub" to id.signPubB64, "nodeId" to id.nodeId)
    }

    fun identity(o: Map<String, Any?>): Map<String, Any?> {
      val key = string(o, "noiseKey")
      val id = call { penPairingIdentityFromNoiseKey(key) }
      return mapOf("noisePub" to id.noisePubB64, "signPub" to id.signPubB64, "nodeId" to id.nodeId)
    }

    /** Rust errors become their JS code and constant message; anything else is a fault (JS latches the group). */
    fun <T> call(body: () -> T): T = try {
      body()
    } catch (e: PenServiceException.Failed) {
      throw GoatPenPairingFailure(e.code, e.detail)
    } catch (e: GoatPenPairingFailure) {
      throw e
    } catch (e: Exception) {
      throw GoatPenPairingFailure("ERR_PEN_RS_FAULT", "the Rust pairing service failed")
    }

    fun string(o: Map<String, Any?>, key: String): String = o[key] as? String ?: throw GoatPenPairingFailure.invalid(key)

    /** 1..=120000 ms (the Go bridge's checkTimeout); 15000 when absent. */
    fun timeout(o: Map<String, Any?>): ULong {
      val raw = o["timeoutMs"] ?: return DEFAULT_TIMEOUT_MS
      val value = (raw as? Number)?.toDouble() ?: throw GoatPenPairingFailure.invalid("timeoutMs")
      if (value != Math.floor(value) || value < 1.0 || value > 120_000.0) throw GoatPenPairingFailure.invalid("timeoutMs")
      return value.toLong().toULong()
    }

    fun dial(o: Map<String, Any?>): PenServiceDial = PenServiceDial(
      nodeId = string(o, "nodeId"),
      remoteNoisePubB64 = string(o, "noisePub"),
      localNoiseKeyB64 = string(o, "noiseKey"),
      relays = (o["relays"] as? List<*>)?.filterIsInstance<String>() ?: emptyList(),
      direct = (o["direct"] as? List<*>)?.filterIsInstance<String>() ?: emptyList(),
      service = o["service"] as? String ?: "goat2",
      timeoutMs = timeout(o),
    )
  }
}

/**
 * The pairing bridge of each live module instance: made on its first call, shut down by its OnDestroy
 * ([pairingTeardown]); after that the instance's calls fail, so a JS reload never reuses a torn-down one.
 */
private object GoatPenPairingOwners {
  private class Entry {
    var bridge: GoatPenPairingBridge? = null
    var destroyed = false
  }

  private val entries = WeakHashMap<GoatPenRsModule, Entry>()

  @Synchronized
  fun bridge(module: GoatPenRsModule, make: () -> GoatPenPairingBridge): GoatPenPairingBridge {
    val entry = entries.getOrPut(module) { Entry() }
    if (entry.destroyed) throw GoatPenPairingFailure("ERR_PEN_RS_SHUT_DOWN", "the pairing service has shut down")
    return entry.bridge ?: make().also { entry.bridge = it }
  }

  fun teardown(module: GoatPenRsModule) {
    val bridge = synchronized(this) {
      val entry = entries.getOrPut(module) { Entry() }
      entry.destroyed = true
      entry.bridge.also { entry.bridge = null }
    }
    bridge?.shutdown()
  }
}

/** Pairing calls block on Rust (a pairing long poll holds 35 s): never on the JS thread or Expo's module queue. */
private val pairingExecutor: ExecutorService = Executors.newCachedThreadPool { work ->
  Thread(work, "goat-pen-rs-pairing").apply { isDaemon = true }
}

private fun GoatPenRsModule.pairingBridge(): GoatPenPairingBridge = GoatPenPairingOwners.bridge(this) {
  val channel =
    if (appContext.applicationContext.packageName.startsWith("si.goat.goat2.mobile.dev")) PenChannel.DEV else PenChannel.RELEASE
  GoatPenPairingBridge.production(channel) { name, body -> sendEvent(name, body) }
}

/** OnDestroy: close admission, end in-flight calls, release every pairing stream and account room. */
internal fun GoatPenRsModule.pairingTeardown() = GoatPenPairingOwners.teardown(this)

/** Runs [body] on the pairing executor and settles [promise] with its value or its Go-bridge error code. */
private fun GoatPenRsModule.pairingCall(promise: Promise, body: (GoatPenPairingBridge) -> Any?) {
  pairingExecutor.execute {
    try {
      promise.resolve(body(pairingBridge()))
    } catch (failure: GoatPenPairingFailure) {
      promise.reject(failure.code, failure.message, null)
    } catch (e: Exception) {
      promise.reject("ERR_PEN_RS_FAULT", "the Rust pairing service failed", null)
    }
  }
}

private fun syncCall(body: () -> Any?): Any? = try {
  body()
} catch (failure: GoatPenPairingFailure) {
  throw CodedException(failure.code, failure.message, null)
}

/** GoatPenRs.Pairing: this group's static functions. Each takes one options object. */
internal fun GoatPenRsModule.pairingDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  Class(PAIRING_SERVICE_GROUP.jsName) {
    StaticFunction("version") { PAIRING_SERVICE_GROUP.rustVersion }
    StaticFunction("newIdentity") { syncCall { GoatPenPairingBridge.newIdentity() } }
    StaticFunction("identityFromNoiseKey") { o: Map<String, Any?> -> syncCall { GoatPenPairingBridge.identity(o) } }
    StaticFunction("compiledRelays") { syncCall { pairingBridge().compiledRelays() } }
    StaticAsyncFunction("pairOpen").AsyncBody { o: Map<String, Any?>, p: Promise -> pairingCall(p) { it.pairOpen(o) } }
    StaticAsyncFunction("pairRequest").AsyncBody { o: Map<String, Any?>, p: Promise -> pairingCall(p) { it.pairRequest(o) } }
    StaticAsyncFunction("pairClose").AsyncBody { o: Map<String, Any?>, p: Promise ->
      pairingCall(p) {
        it.pairClose(o)
        null
      }
    }
    StaticAsyncFunction("pairProbe").AsyncBody { o: Map<String, Any?>, p: Promise -> pairingCall(p) { it.pairProbe(o) } }
    StaticAsyncFunction("readFirstFrame").AsyncBody { o: Map<String, Any?>, p: Promise -> pairingCall(p) { it.readFirstFrame(o) } }
    StaticAsyncFunction("startDeviceLogin").AsyncBody { o: Map<String, Any?>, p: Promise -> pairingCall(p) { it.startDeviceLogin(o) } }
    StaticAsyncFunction("pollDeviceToken").AsyncBody { o: Map<String, Any?>, p: Promise -> pairingCall(p) { it.pollDeviceToken(o) } }
    StaticAsyncFunction("signInWithApple").AsyncBody { o: Map<String, Any?>, p: Promise -> pairingCall(p) { it.signInWithApple(o) } }
    StaticAsyncFunction("requestAccountPhoneAdmit").AsyncBody { o: Map<String, Any?>, p: Promise ->
      pairingCall(p) { it.requestAccountPhoneAdmit(o) }
    }
    StaticAsyncFunction("fetchAccountRoomKey").AsyncBody { o: Map<String, Any?>, p: Promise ->
      pairingCall(p) { it.fetchAccountRoomKey(o) }
    }
    StaticAsyncFunction("subscribeAccountRoom").AsyncBody { o: Map<String, Any?>, p: Promise ->
      pairingCall(p) { it.subscribeAccountRoom(o) }
    }
    StaticAsyncFunction("updateAccountRoomNetworkState").AsyncBody { o: Map<String, Any?>, p: Promise ->
      pairingCall(p) {
        it.updateAccountRoomNetworkState(o)
        null
      }
    }
    StaticAsyncFunction("stopAccountRoom").AsyncBody { o: Map<String, Any?>, p: Promise ->
      pairingCall(p) {
        it.stopAccountRoom(o)
        null
      }
    }
    StaticAsyncFunction("registerPushDevice").AsyncBody { o: Map<String, Any?>, p: Promise ->
      pairingCall(p) { it.registerPushDevice(o) }
    }
    StaticAsyncFunction("unregisterPushDevice").AsyncBody { o: Map<String, Any?>, p: Promise ->
      pairingCall(p) {
        it.unregisterPushDevice(o)
        null
      }
    }
  }
}
