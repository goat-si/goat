package expo.modules.goatpenrs

import expo.modules.goatpenrs.core.GoatPenPairingBridge
import expo.modules.goatpenrs.core.GoatPenPairingFailure
import expo.modules.goatpenrs.core.PAIRING_ERROR_EVENT
import expo.modules.goatpenrs.core.PAIRING_PRESENCE_EVENT
import expo.modules.goatpenrs.core.PAIRING_STATE_EVENT
import expo.modules.goatpenrs.core.resolvePenChannel
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.ModuleDefinitionBuilder
import java.util.WeakHashMap
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/** Pairing, device and Apple login, account admission, the room key, the account room and push over Pen (L2-A-wire). */
internal val PAIRING_SERVICE_GROUP = GoatPenRsServiceGroup(id = "pairing", jsName = "Pairing", rustVersion = 1,
  events = listOf(PAIRING_PRESENCE_EVENT, PAIRING_STATE_EVENT, PAIRING_ERROR_EVENT),
)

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
    resolvePenChannel(appContext.applicationContext.packageName)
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

/** GoatPenRs.Pairing: this group's static functions. Each takes one options object. */
internal fun GoatPenRsModule.pairingDefinition(builder: ModuleDefinitionBuilder) = with(builder) {
  Class(PAIRING_SERVICE_GROUP.jsName) {
    StaticFunction("version") { PAIRING_SERVICE_GROUP.rustVersion }
    // Promise-based like the rest, so a failure keeps its code.
    StaticAsyncFunction("newIdentity") { p: Promise -> pairingCall(p) { GoatPenPairingBridge.newIdentity() } }
    StaticAsyncFunction("identityFromNoiseKey").AsyncBody { o: Map<String, Any?>, p: Promise ->
      pairingCall(p) { GoatPenPairingBridge.identity(o) }
    }
    StaticAsyncFunction("compiledRelays") { p: Promise -> pairingCall(p) { it.compiledRelays() } }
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
