package expo.modules.goatpen

import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.ProcessLifecycleOwner
import expo.modules.kotlin.Promise
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.security.KeyStore
import java.security.SecureRandom
import java.util.ArrayDeque
import java.util.Arrays
import java.util.UUID
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import org.json.JSONObject
import penbridge.AccountRoom
import penbridge.AccountRoomListener
import penbridge.MediaProxy
import penbridge.Op
import penbridge.Pairing
import penbridge.Penbridge
import penbridge.SleepIngress
import penbridge.Socket

private class SerialExecutor(private val delegate: Executor) : Executor {
  private val tasks = ArrayDeque<Runnable>()
  private var active: Runnable? = null

  @Synchronized
  override fun execute(command: Runnable) {
    tasks.offer(Runnable {
      try {
        command.run()
      } finally {
        scheduleNext()
      }
    })
    if (active == null) {
      scheduleNext()
    }
  }

  @Synchronized
  private fun scheduleNext() {
    val next = tasks.poll()
    active = next
    if (next != null) {
      delegate.execute(next)
    }
  }
}

class GoatPenModule : Module() {
  private val lock = Any()
  private val sockets = mutableMapOf<String, Socket>()
  private val sendExecutors = mutableMapOf<String, SerialExecutor>()
  private val pairings = mutableMapOf<String, Pairing>()
  private val opens = mutableMapOf<String, Op>()
  private val accountRooms = mutableMapOf<String, AccountRoom>()
  private val sleepIngresses = mutableMapOf<String, SleepIngress>()
  private var mediaProxy: MediaProxy? = null
  private val readers = Executors.newCachedThreadPool()
  private val ioExecutor = Executors.newCachedThreadPool()
  private val batchScheduler = Executors.newSingleThreadScheduledExecutor()
  // React Native pauses JS timers when the host pauses, so the JS background releases (10 s peer release, 30 s direct
  // socket close) cannot fire while the app is in the background: these native marks run them (onBackgroundQuiesce).
  private val backgroundQuiesce = BackgroundQuiesce(
    schedule = { delay, work ->
      val future = batchScheduler.schedule({ work() }, delay, TimeUnit.MILLISECONDS)
      val cancel: () -> Unit = { future.cancel(false) }
      cancel
    },
    emit = { elapsed -> emitAccountRoomEvent("onBackgroundQuiesce", mapOf("elapsedMs" to elapsed)) },
  )
  // Inbound frame coalescing (2 ms window, 64 frames, 256 KiB); accessed exclusively on `batchScheduler`.
  private val batcher = InboundBatcher<String, String>(
    schedule = { delayNs, work ->
      val future: ScheduledFuture<*> = batchScheduler.schedule({ work() }, delayNs, TimeUnit.NANOSECONDS)
      val cancel: () -> Unit = { future.cancel(false) }
      cancel
    },
    deliver = { id, texts -> if (!isDestroyed()) emitBatch(id, texts) },
  )
  // LAN discovery of direct candidates (PenLanDiscovery); null without an Android context. A new direct address for a
  // node makes JS run that machine's upgrade probe (debounced in LanDiscoveryCore).
  private val lanDiscovery: PenLanDiscovery? by lazy {
    appContext.reactContext?.let { context ->
      PenLanDiscovery(context) { nodeId -> emitAccountRoomEvent("onLanCandidateResolved", mapOf("nodeId" to nodeId)) }
    }
  }
  // Module startup (Go runtime load, the direct-address cache path, LAN discovery, the network monitor) runs here,
  // off the thread that creates the module during app start; OnDestroy's stop runs here too, so it always follows
  // startup and nothing starts behind it. A dial needs no wait: target() sets the cache path and starts discovery.
  private val lifecycleExecutor = Executors.newSingleThreadExecutor()
  // PRD Part 12 P12-15: the process lifecycle drives NativeSuspension, which closes the conversation cache whenever the
  // app leaves the foreground. ProcessLifecycleOwner calls on the main thread and replays the current state to a new
  // observer; NativeSuspension only records the state there and runs the participants on its own thread.
  private val mainHandler = Handler(Looper.getMainLooper())
  private val suspensionObserver = LifecycleEventObserver { _, event ->
    when (event) {
      Lifecycle.Event.ON_START -> NativeSuspension.shared.willEnterForeground()
      Lifecycle.Event.ON_RESUME -> NativeSuspension.shared.didBecomeActive()
      Lifecycle.Event.ON_PAUSE -> NativeSuspension.shared.willResignActive()
      Lifecycle.Event.ON_STOP -> NativeSuspension.shared.didEnterBackground()
      else -> Unit
    }
  }
  // Network and VPN changes for the direct-versus-relay re-race (PenNetworkPath); null without an Android context.
  private val networkPath: PenNetworkPath? by lazy { appContext.reactContext?.let { PenNetworkPath(it) } }
  private var destroyed = false
  private fun decode(s: String): ByteArray = Base64.decode(s, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
  private fun encode(b: ByteArray): String = Base64.encodeToString(b, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)
  private fun makeIdentity(secret: ByteArray) =
    if (secret.size == 64) Penbridge.makeIdentityFromSecret(secret) else Penbridge.makeIdentity(secret)
  private data class Target(val id: mobile.Identity, val node: mobile.Node, val service: String, val timeout: Long)
  private data class DestroyTargets(
    val opens: List<Op>,
    val sockets: List<Socket>,
    val pairings: List<Pairing>,
    val rooms: List<AccountRoom>,
    val ingresses: List<SleepIngress>,
    val mediaProxy: MediaProxy?,
  )
  private fun ensureMediaProxy(): MediaProxy {
    synchronized(lock) {
      check(!destroyed) { "module destroyed" }
      mediaProxy?.let { return it }
    }
    val created = Penbridge.newMediaProxy()
    val winner = synchronized(lock) {
      if (destroyed) {
        null
      } else {
        mediaProxy ?: created.also { mediaProxy = it }
      }
    }
    if (winner == null) {
      runCatching { created.close() }
      error("module destroyed")
    }
    if (winner !== created) {
      runCatching { created.close() }
    }
    return winner
  }
  // penbridge.RefusedCode (4401) and penbridge.OverCapCode (4430) start the message of those open failures.
  private fun openCode(e: Exception) = when {
    e.message?.startsWith("ERR_PEN_REFUSED: ") == true -> "ERR_PEN_REFUSED"
    e.message?.startsWith("ERR_PEN_OVER_CAP: ") == true -> "ERR_PEN_OVER_CAP"
    else -> "ERR_PEN_OPEN"
  }
  private fun emitAccountRoomEvent(name: String, payload: Map<String, Any>) {
    val dead = synchronized(lock) { destroyed }
    if (!dead) sendEvent(name, payload)
  }
  // Expo runs an AsyncFunction without a Promise on "expo.modules.AsyncFunctionQueue": ONE thread shared by every Expo
  // module (SecureStore, SQLite, expo-network, FileSystem...). A Go call there that waits (a lock a dial holds, a relay
  // socket's close handshake after a background stay) holds all of them, and the app froze on foreground resume until
  // a machine connected. Every call into Go that can wait takes a Promise and runs here, on ioExecutor
  // (native-queue.test.ts).
  private fun offModuleQueue(promise: Promise, code: String, block: () -> Any?) {
    ioExecutor.execute {
      try {
        promise.resolve(block())
      } catch (e: Exception) {
        promise.reject(code, e.message, e)
      }
    }
  }
  private fun normalizeFilePath(raw: String): String =
    if (raw.startsWith("file://")) Uri.parse(raw).path ?: raw else raw
  private fun encodeHeaders(raw: Any?): String {
    if (raw == null) return ""
    val map = raw as? Map<*, *> ?: error("invalid headers")
    if (map.isEmpty()) return ""
    val obj = JSONObject()
    for ((k, v) in map) {
      if (k !is String || v !is String) error("invalid header entry")
      obj.put(k, v)
    }
    return obj.toString()
  }
  private fun decodeHeaders(json: String): Map<String, String> {
    if (json.isBlank()) return emptyMap()
    val obj = JSONObject(json)
    val result = mutableMapOf<String, String>()
    val keys = obj.keys()
    while (keys.hasNext()) {
      val key = keys.next()
      result[key] = obj.optString(key, "")
    }
    return result
  }
  // The direct addresses nodes told this phone live in no-backup storage (hints for this device only). Called when the
  // module is created and before each dial, since the React context may not exist yet at creation; Go keeps the cache
  // when the path is unchanged.
  private fun useDirectAddrCacheFile() {
    appContext.reactContext?.let { GoatPenDirectHints.useCacheFile(it) }
  }
  // The owner tag of a request made with a retirable phone key (devlog 2026-12-15-mobile-retired-media-routes.md):
  // "owner" (the key's reference, never key material) and "ownerGen" travel together or not at all.
  private data class OwnerTag(val owner: String, val gen: Long)
  private fun ownerTag(options: Map<String, Any>): OwnerTag? {
    val owner = options["owner"]
    val gen = options["ownerGen"]
    if (owner == null && gen == null) return null
    require(owner is String && owner.isNotEmpty() && gen is Number) { "owner and ownerGen go together" }
    return OwnerTag(owner, gen.toLong())
  }
  private fun target(options: Map<String, Any>): Target {
    val identity = makeIdentity(decode(options["noiseKey"] as String))
    val nodeId = options["nodeId"] as String
    useDirectAddrCacheFile()
    // Direct candidates come from LAN discovery (the first call starts it), from the machine's pairing QR v2 (options
    // "direct", CONTRACT v1.7) and from what the node itself told this phone on an earlier session (penbridge's cache,
    // contract "Direct addresses"); Go drops any that cannot be dialed and the relays stay in the race. A machine paired
    // from a relay-less QR has no relays and only these.
    val discovery = lanDiscovery
    discovery?.start()
    val direct = (options["direct"] as? List<*>)?.filterIsInstance<String>().orEmpty()
    val hints = (listOf(discovery?.candidates(nodeId) ?: "") + direct).joinToString("\n")
    val node = Penbridge.nodeWithDirectHints(nodeId, options["noisePub"] as String, hints, (options["relays"] as List<*>).joinToString("\n"))
    return Target(identity, node, options["service"] as String, (options["timeoutMs"] as Number).toLong())
  }
  override fun definition() = ModuleDefinition {
    Name("GoatPen")
    Events("onSocketMessage", "onSocketMessages", "onSocketClose", "onAccountRoomPresence", "onAccountRoomState", "onAccountRoomError", "onNetworkPathChanged", "onLanCandidateResolved", "onBackgroundQuiesce")
    // Host pause and resume: the same moments React Native's AppState turns "background" and "active" on Android.
    // mDNS browsing keeps the Wi-Fi radio busy with multicast: never in the background; a return opens a window again.
    OnActivityEntersBackground {
      backgroundQuiesce.background()
      lanDiscovery?.pause()
    }
    OnActivityEntersForeground {
      backgroundQuiesce.foreground()
      lanDiscovery?.resume()
    }
    OnCreate {
      lifecycleExecutor.execute {
        if (!isDestroyed()) {
          useDirectAddrCacheFile()
          // Lifecycle observers are added on the main thread; one added after OnDestroy would never be removed.
          mainHandler.post { if (!isDestroyed()) ProcessLifecycleOwner.get().lifecycle.addObserver(suspensionObserver) }
          lanDiscovery?.startIfUsedBefore()
          // Part 8 TS-4: VPN and Tailscale changes for the direct-versus-relay re-race (JS debounces and bounds it).
          // LAN discovery drops the old network's addresses and browses the new one.
          networkPath?.start { summary, satisfied ->
            lanDiscovery?.networkChanged(summary)
            emitAccountRoomEvent("onNetworkPathChanged", mapOf("summary" to summary, "satisfied" to satisfied))
          }
        }
      }
    }
    AsyncFunction("networkPathSummary") { promise: Promise -> offModuleQueue(promise, "ERR_PEN_PATH") { networkPath?.current() } }
    Function("peekAllowedRelays") { peekPenRelays() }
    // What LAN discovery knows of a node (browse, resolution) for the Direct connection view.
    Function("lanCandidates") { nodeId: String ->
      val discovery = lanDiscovery
      discovery?.start()
      discovery?.candidates(nodeId) ?: ""
    }
    AsyncFunction("lanDiscoveryStatus") { nodeId: String, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_PATH") { lanDiscovery?.status(nodeId) ?: emptyMap<String, Any>() }
    }
    AsyncFunction("localTailnet") { promise: Promise -> offModuleQueue(promise, "ERR_PEN_PATH") { Penbridge.localTailnet() } }
    AsyncFunction("forgetRelayWinners") { promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_PATH") { Penbridge.forgetRelayWinners(); null }
    }
    AsyncFunction("forgetNodeRelayWinner") { nodeId: String, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_PATH") { Penbridge.forgetNodeRelayWinner(nodeId); null }
    }
    AsyncFunction("socketPath") { id: String -> synchronized(lock) { sockets[id] }?.path() ?: "" }
    AsyncFunction("allowedRelays") { promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_RELAYS") { penRelayStartup.read() }
    }
    AsyncFunction("forgetDirectAddrs") { nodeId: String, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_PATH") { useDirectAddrCacheFile(); Penbridge.forgetDirectAddrs(nodeId); null }
    }
    AsyncFunction("clearDirectAddrs") { promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_PATH") { useDirectAddrCacheFile(); Penbridge.clearDirectAddrs(); null }
    }
    AsyncFunction("forgetDirectAddrsStoredBefore") { nodeId: String, atMs: Double, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_PATH") { useDirectAddrCacheFile(); Penbridge.forgetDirectAddrsStoredBefore(nodeId, atMs.toLong()); null }
    }
    AsyncFunction("newIdentity") {
      val key = Penbridge.newNoiseKey()
      mapOf("noiseKey" to encode(key), "noisePub" to makeIdentity(key).noisePub())
    }
    AsyncFunction("noisePubFromKey") { key: String -> makeIdentity(decode(key)).noisePub() }
    AsyncFunction("signPubFromKey") { key: String -> makeIdentity(decode(key)).signPub() }
    AsyncFunction("cancelOpen") { requestId: String -> synchronized(lock) { opens[requestId] }?.cancel(); Unit }
    // Called on every foreground resume and network change.
    AsyncFunction("evictPenTunnelSessions") { promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_EVICT") { Penbridge.evictTunnelSessions().toInt() }
    }
    // Owner generations of a retirable phone key (sign-out): a Go map read and an atomic load or increment, and a sweep
    // that closes the retired generation's work without waiting for it.
    AsyncFunction("penOwnerGeneration") { owner: String, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_OWNER") { Penbridge.penOwnerGeneration(owner).toDouble() }
    }
    AsyncFunction("commitPenOwnerRetirement") { owner: String, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_OWNER") { Penbridge.commitPenOwnerRetirement(owner).toDouble() }
    }
    AsyncFunction("sweepPenOwner") { owner: String, belowGen: Double, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_OWNER") { Penbridge.sweepPenOwner(owner, belowGen.toLong()).toInt() }
    }
    AsyncFunction("pair") { options: Map<String, Any>, promise: Promise ->
      val requestId = options["requestId"] as String
      val op = Penbridge.newOp()
      synchronized(lock) { check(!destroyed && requestId.isNotEmpty() && !opens.containsKey(requestId)); opens[requestId] = op }
      ioExecutor.execute {
        try {
          val target = target(options)
          val stream = op.openPairing(target.id, target.node, target.service, decode(options["inviteSecret"] as String), target.timeout)
          // Read the hash before registering, as Swift does: a missing hash closes the stream instead of leaving it in the map.
          val hash = stream.handshakeHash()
          if (hash == null || hash.size != 32) { stream.close(); error("invalid Pen handshake hash") }
          val id = UUID.randomUUID().toString()
          // Closing waits on the network: never under the module lock (OnDestroy and every call on Expo's queue take it).
          val dead = synchronized(lock) { if (!destroyed) pairings[id] = stream; destroyed }
          if (dead) { runCatching { stream.close() }; error("module destroyed") }
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.resolve(mapOf("pairingId" to id, "code" to stream.code(), "sas" to stream.sas(), "handshakeHash" to encode(hash)))
        } catch (e: Exception) {
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.reject(openCode(e), e.message, e)
        }
        finally { synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) } }
      }
    }
    AsyncFunction("pairRequest") { id: String, method: String, path: String, body: String, timeout: Int, promise: Promise ->
      val pairing = synchronized(lock) { pairings[id] }
      if (pairing == null) {
        promise.reject("ERR_PEN_PAIR_REQUEST", "unknown pairing", null)
        return@AsyncFunction
      }
      ioExecutor.execute {
        try {
          val response = pairing.request(method, path, body, timeout.toLong())
          promise.resolve(mapOf("status" to response.status(), "body" to response.body()))
        } catch (e: Exception) {
          promise.reject("ERR_PEN_PAIR_REQUEST", e.message ?: "pair request failed", e)
        }
      }
    }
    AsyncFunction("closePairing") { id: String, promise: Promise ->
      val pairing = synchronized(lock) { pairings.remove(id) }
      if (pairing == null) {
        promise.resolve(null)
        return@AsyncFunction
      }
      ioExecutor.execute {
        try {
          pairing.close()
          promise.resolve(null)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_CLOSE_PAIRING", e.message ?: "close pairing failed", e)
        }
      }
    }
    AsyncFunction("startMobileDeviceLogin") { options: Map<String, Any>, promise: Promise ->
      ioExecutor.execute {
        try {
          val secret = options["noiseKey"] as? String ?: error("missing noiseKey")
          val identity = makeIdentity(decode(secret))
          val loginUrl = (options["loginUrl"] as? String) ?: ""
          val provider = (options["provider"] as? String) ?: "google"
          val deviceName = (options["deviceName"] as? String) ?: "Android"
          val timeout = ((options["timeoutMs"] as? Number)?.toLong()) ?: 15000L
          val raw = Penbridge.startMobileDeviceLogin(identity, loginUrl, provider, deviceName, timeout)
          promise.resolve(raw)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_ACCOUNT_LOGIN", e.message, e)
        }
      }
    }
    AsyncFunction("pollMobileDeviceToken") { options: Map<String, Any>, promise: Promise ->
      ioExecutor.execute {
        try {
          val secret = options["noiseKey"] as? String ?: error("missing noiseKey")
          val deviceCode = options["deviceCode"] as? String ?: error("missing deviceCode")
          val identity = makeIdentity(decode(secret))
          val loginUrl = (options["loginUrl"] as? String) ?: ""
          val timeout = ((options["timeoutMs"] as? Number)?.toLong()) ?: 15000L
          val raw = Penbridge.pollMobileDeviceToken(identity, loginUrl, deviceCode, timeout)
          promise.resolve(raw)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_ACCOUNT_LOGIN", e.message, e)
        }
      }
    }
    AsyncFunction("requestAccountPhoneAdmit") { options: Map<String, Any>, promise: Promise ->
      ioExecutor.execute {
        try {
          val target = target(options)
          val assertionJson = options["assertionJson"] as? String ?: error("missing assertionJson")
          val deviceName = (options["deviceName"] as? String) ?: "Android"
          val platform = (options["platform"] as? String) ?: "android"
          val raw = Penbridge.requestAccountPhoneAdmit(
            target.id,
            target.node,
            assertionJson,
            deviceName,
            platform,
            target.timeout.toLong(),
          )
          promise.resolve(raw)
        } catch (e: Exception) {
          promise.reject(openCode(e), e.message, e)
        }
      }
    }
    AsyncFunction("fetchAccountRoomKey") { options: Map<String, Any>, promise: Promise ->
      ioExecutor.execute {
        try {
          val target = target(options)
          val raw = Penbridge.fetchAccountRoomKey(
            target.id,
            target.node,
            target.service,
            target.timeout.toLong(),
          )
          promise.resolve(raw)
        } catch (e: Exception) {
          promise.reject(openCode(e), e.message, e)
        }
      }
    }
    AsyncFunction("openSocket") { options: Map<String, Any>, promise: Promise ->
      val requestId = options["requestId"] as String
      val op = Penbridge.newOp()
      synchronized(lock) { check(!destroyed && requestId.isNotEmpty() && !opens.containsKey(requestId)); opens[requestId] = op }
      ioExecutor.execute {
        try {
          val target = target(options)
          val socket = op.openSocket(target.id, target.node, target.service, options["path"] as String, target.timeout)
          val id = UUID.randomUUID().toString()
          val dead = synchronized(lock) {
            if (!destroyed) {
              sockets[id] = socket
              sendExecutors[id] = SerialExecutor(ioExecutor)
            }
            destroyed
          }
          if (dead) { runCatching { socket.close(1000, "destroyed") }; error("module destroyed") }
          NativeFrameIngress.shared.opened(id)
          readers.execute { read(socket, id) }
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.resolve(id)
        } catch (e: Exception) {
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.reject(openCode(e), e.message, e)
        }
        finally { synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) } }
      }
    }
    AsyncFunction("sendText") { id: String, text: String, promise: Promise ->
      val pair = synchronized(lock) {
        val sock = sockets[id]
        val exec = sendExecutors[id]
        if (sock != null && exec != null) sock to exec else null
      }
      if (pair == null) {
        promise.reject("ERR_PEN_SEND", "unknown socket", null)
        return@AsyncFunction
      }
      val (socket, sendExec) = pair
      sendExec.execute {
        try {
          socket.sendText(text)
          promise.resolve(null)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_SEND", e.message ?: "send failed", e)
        }
      }
    }
    AsyncFunction("sendSpeech") { id: String, text: String, promise: Promise ->
      val pair = synchronized(lock) {
        val sock = sockets[id]
        val exec = sendExecutors[id]
        if (sock != null && exec != null) sock to exec else null
      }
      if (pair == null) {
        promise.reject("ERR_PEN_SEND", "unknown socket", null)
        return@AsyncFunction
      }
      val (socket, sendExec) = pair
      sendExec.execute {
        try {
          socket.sendSpeech(text)
          promise.resolve(null)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_SEND", e.message ?: "send failed", e)
        }
      }
    }
    AsyncFunction("closeSocket") { id: String, code: Int, reason: String, promise: Promise ->
      val socket = synchronized(lock) {
        sendExecutors.remove(id)
        sockets.remove(id)
      }
      if (socket == null) {
        promise.resolve(null)
        return@AsyncFunction
      }
      ioExecutor.execute {
        try {
          socket.close(code.toLong(), reason)
          promise.resolve(null)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_CLOSE", e.message ?: "close failed", e)
        }
      }
    }
    AsyncFunction("fetchToSink") { options: Map<String, Any>, promise: Promise ->
      val requestId = options["requestId"] as String
      val op = Penbridge.newOp()
      synchronized(lock) { check(!destroyed && requestId.isNotEmpty() && !opens.containsKey(requestId)); opens[requestId] = op }
      ioExecutor.execute {
        try {
          val target = target(options)
          val method = (options["method"] as? String) ?: "GET"
          val path = options["path"] as String
          val headersJson = encodeHeaders(options["headers"])
          val sinkPath = normalizeFilePath(options["sinkPath"] as String)
          val maxBytes = (options["maxBytes"] as? Number)?.toLong() ?: 0L
          val keepPartial = (options["keepPartial"] as? Boolean) ?: false
          val appendOn206 = (options["appendOn206"] as? Boolean) ?: false
          // Tagged right before the Go call, which releases the tag on every exit.
          ownerTag(options)?.let { op.setOwner(it.owner, it.gen) }
          val result = op.fetchToSinkResume(target.id, target.node, target.service, method, path, headersJson, sinkPath, maxBytes, target.timeout, keepPartial, appendOn206)
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.resolve(mapOf(
            "status" to result.status(),
            "headers" to decodeHeaders(result.headersJSON()),
            "contentType" to result.contentType(),
            "bytesWritten" to result.bytesWritten(),
          ))
        } catch (e: Exception) {
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.reject(openCode(e), e.message, e)
        }
        finally { synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) } }
      }
    }
    AsyncFunction("upload") { options: Map<String, Any>, promise: Promise ->
      val requestId = options["requestId"] as String
      val op = Penbridge.newOp()
      synchronized(lock) { check(!destroyed && requestId.isNotEmpty() && !opens.containsKey(requestId)); opens[requestId] = op }
      ioExecutor.execute {
        try {
          val target = target(options)
          val method = (options["method"] as? String) ?: "POST"
          val path = options["path"] as String
          val headersJson = encodeHeaders(options["headers"])
          val sourcePath = (options["sourcePath"] as? String)?.let { normalizeFilePath(it) }
          val tag = ownerTag(options)
          val result = if (sourcePath != null) {
            tag?.let { op.setOwner(it.owner, it.gen) }
            op.uploadFile(target.id, target.node, target.service, method, path, headersJson, sourcePath, target.timeout)
          } else {
            val payload = when {
              options["bodyBase64"] is String -> Base64.decode(options["bodyBase64"] as String, Base64.DEFAULT)
              options["bodyText"] is String -> (options["bodyText"] as String).toByteArray(Charsets.UTF_8)
              else -> ByteArray(0)
            }
            tag?.let { op.setOwner(it.owner, it.gen) }
            op.uploadBytes(target.id, target.node, target.service, method, path, headersJson, payload, target.timeout)
          }
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.resolve(mapOf(
            "status" to result.status(),
            "headers" to decodeHeaders(result.headersJSON()),
            "contentType" to result.contentType(),
            "body" to result.body(),
          ))
        } catch (e: Exception) {
          synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) }
          promise.reject(openCode(e), e.message, e)
        }
        finally { synchronized(lock) { if (opens[requestId] === op) opens.remove(requestId) } }
      }
    }

    AsyncFunction("registerMediaProxyRoute") { options: Map<String, Any>, promise: Promise ->
      ioExecutor.execute {
        try {
          val target = target(options)
          val path = options["path"] as String
          val tag = ownerTag(options)
          val proxy = ensureMediaProxy()
          val url = if (tag != null) {
            proxy.registerOwnedRoute(target.id, target.node, target.service, path, tag.owner, tag.gen)
          } else {
            proxy.registerRoute(target.id, target.node, target.service, path)
          }
          promise.resolve(url)
        } catch (e: Exception) {
          promise.reject(openCode(e), e.message, e)
        }
      }
    }
    AsyncFunction("unregisterMediaProxyRoute") { routeUrl: String, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_MEDIA_PROXY") {
        synchronized(lock) { mediaProxy }?.unregisterRoute(routeUrl)
        null
      }
    }

    // Account Room
    AsyncFunction("subscribeAccountRoom") { options: Map<String, Any>, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_ACCOUNT_ROOM") {
        val identity = makeIdentity(decode(options["noiseKey"] as String))
        val accountId = options["accountId"] as String
        val roomKey = decode(options["roomKey"] as String)
        val relayUrl = options["relayUrl"] as String
        val entitlement = (options["entitlement"] as? String) ?: ""
        val roomId = UUID.randomUUID().toString()
        val listener = object : AccountRoomListener {
          override fun onPresence(snapshotJSON: String?) {
            emitAccountRoomEvent("onAccountRoomPresence", mapOf("roomId" to roomId, "snapshotJson" to (snapshotJSON ?: "{}")))
          }
          override fun onState(state: String?) {
            emitAccountRoomEvent("onAccountRoomState", mapOf("roomId" to roomId, "state" to (state ?: "")))
          }
          override fun onError(message: String?) {
            emitAccountRoomEvent("onAccountRoomError", mapOf("roomId" to roomId, "message" to (message ?: "")))
          }
        }
        val room = Penbridge.subscribeAccountRoom(identity, accountId, roomKey, relayUrl, entitlement, listener)
        val dead = synchronized(lock) {
          if (!destroyed) accountRooms[roomId] = room
          destroyed
        }
        // stop() waits for the room's goroutines: never under the module lock (openSocket takes it on Expo's queue).
        if (dead) {
          room.stop()
          error("module destroyed")
        }
        roomId
      }
    }
    AsyncFunction("publishAccountRoomPresence") { roomId: String, nodeId: String, name: String, online: Boolean, relay: String, promise: Promise ->
      val room = synchronized(lock) { accountRooms[roomId] }
      if (room == null) {
        promise.reject("ERR_PEN_ACCOUNT_ROOM", "unknown account room", null)
        return@AsyncFunction
      }
      ioExecutor.execute {
        try {
          room.publishPresence(nodeId, name, online, relay)
          promise.resolve(null)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_ACCOUNT_ROOM", e.message, e)
        }
      }
    }
    AsyncFunction("updateAccountRoomNetworkState") { roomId: String, state: String, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_ACCOUNT_ROOM") {
        val room = synchronized(lock) { accountRooms[roomId] } ?: error("unknown account room")
        room.updateNetworkState(state)
        null
      }
    }
    AsyncFunction("accountRoomSnapshot") { roomId: String, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_ACCOUNT_ROOM") {
        val room = synchronized(lock) { accountRooms[roomId] } ?: error("unknown account room")
        room.snapshotJSON()
      }
    }
    AsyncFunction("stopAccountRoom") { roomId: String, promise: Promise ->
      offModuleQueue(promise, "ERR_PEN_ACCOUNT_ROOM") {
        synchronized(lock) { accountRooms.remove(roomId) }?.stop()
        null
      }
    }

    // Push Registration & Silent Badge Sync
    AsyncFunction("registerPushDevice") { options: Map<String, Any>, promise: Promise ->
      ioExecutor.execute {
        try {
          val identity = makeIdentity(decode(options["noiseKey"] as String))
          val baseUrl = options["baseUrl"] as String
          val accountId = options["accountId"] as String
          val deviceId = options["deviceId"] as String
          val platform = options["platform"] as String
          val pushToken = options["pushToken"] as String
          val environment = (options["environment"] as? String) ?: ""
          val entitlement = (options["entitlement"] as? String) ?: ""
          val timeoutMs = ((options["timeoutMs"] as? Number) ?: 15000).toLong()
          val reg = Penbridge.registerPushDevice(identity, baseUrl, accountId, deviceId, platform, pushToken, environment, entitlement, timeoutMs)
          promise.resolve(mapOf(
            "deviceId" to reg.deviceID(),
            "statusCode" to reg.statusCode(),
            "registered" to reg.registered(),
            "registeredAtMs" to reg.registeredAtMs(),
          ))
        } catch (e: Exception) {
          promise.reject("ERR_PEN_PUSH", e.message, e)
        }
      }
    }
    AsyncFunction("unregisterPushDevice") { options: Map<String, Any>, promise: Promise ->
      ioExecutor.execute {
        try {
          val identity = makeIdentity(decode(options["noiseKey"] as String))
          val baseUrl = options["baseUrl"] as String
          val accountId = options["accountId"] as String
          val deviceId = options["deviceId"] as String
          val entitlement = (options["entitlement"] as? String) ?: ""
          val timeoutMs = ((options["timeoutMs"] as? Number) ?: 15000).toLong()
          Penbridge.unregisterPushDevice(identity, baseUrl, accountId, deviceId, entitlement, timeoutMs)
          promise.resolve(null)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_PUSH", e.message, e)
        }
      }
    }
    AsyncFunction("encodeSilentBadgeSync") { options: Map<String, Any> ->
      val accountId = options["accountId"] as String
      val unreadCount = (options["unreadCount"] as Number).toLong()
      val needsYouCount = (options["needsYouCount"] as Number).toLong()
      val seq = (options["seq"] as Number).toLong()
      val sentAtMs = (options["sentAtMs"] as Number).toLong()
      Penbridge.encodeSilentBadgeSync(accountId, unreadCount, needsYouCount, seq, sentAtMs)
    }
    AsyncFunction("decodeSilentBadgeSync") { rawJson: String ->
      val badge = Penbridge.decodeSilentBadgeSync(rawJson)
      mapOf(
        "accountId" to badge.accountID(),
        "unreadCount" to badge.unreadCount(),
        "needsYouCount" to badge.needsYouCount(),
        "totalCount" to badge.totalCount(),
        "seq" to badge.seq(),
        "sentAtMs" to badge.sentAtMs(),
        "silent" to badge.silent(),
      )
    }

    // Sleep Ingress (P-256 + Relay-Hosted Sealed Queue)
    AsyncFunction("createSleepIngress") { maxDepth: Int, maxPayload: Int ->
      val ingress = Penbridge.createSleepIngress(maxDepth.toLong(), maxPayload.toLong())
      val privKey = ingress.privateKey() ?: run {
        ingress.stop()
        error("missing sleep ingress private key")
      }
      val publicKey = ingress.publicKeyBase64()
      val handleId = UUID.randomUUID().toString()
      val dead = synchronized(lock) { if (!destroyed) sleepIngresses[handleId] = ingress; destroyed }
      if (dead) {
        ingress.stop()
        error("module destroyed")
      }
      mapOf("handleId" to handleId, "publicKey" to publicKey, "privateKey" to encode(privKey))
    }
    AsyncFunction("restoreSleepIngress") { privateKey: String, maxDepth: Int, maxPayload: Int ->
      val ingress = Penbridge.restoreSleepIngress(decode(privateKey), maxDepth.toLong(), maxPayload.toLong())
      val publicKey = ingress.publicKeyBase64()
      val handleId = UUID.randomUUID().toString()
      val dead = synchronized(lock) { if (!destroyed) sleepIngresses[handleId] = ingress; destroyed }
      if (dead) {
        ingress.stop()
        error("module destroyed")
      }
      mapOf("handleId" to handleId, "publicKey" to publicKey)
    }
    AsyncFunction("addSleepIngressTrustedSender") { handleId: String, ed25519Pub: String ->
      val ingress = synchronized(lock) { sleepIngresses[handleId] } ?: error("unknown sleep ingress handle")
      ingress.addTrustedSender(decode(ed25519Pub))
    }
    AsyncFunction("setSleepIngressRequireAuth") { handleId: String, require: Boolean ->
      val ingress = synchronized(lock) { sleepIngresses[handleId] } ?: error("unknown sleep ingress handle")
      ingress.setRequireAuth(require)
    }
    AsyncFunction("enqueueSleepIngressEnvelope") { handleId: String, envelope: String ->
      val ingress = synchronized(lock) { sleepIngresses[handleId] } ?: error("unknown sleep ingress handle")
      ingress.enqueueEncrypted(decode(envelope))
    }
    AsyncFunction("openSleepIngressEnvelope") { handleId: String, envelope: String ->
      val ingress = synchronized(lock) { sleepIngresses[handleId] } ?: error("unknown sleep ingress handle")
      val plaintext = ingress.openEnvelopeBase64(envelope)
      encode(plaintext)
    }
    AsyncFunction("drainSleepIngress") { handleId: String ->
      val ingress = synchronized(lock) { sleepIngresses[handleId] } ?: error("unknown sleep ingress handle")
      ingress.drainJSON()
    }
    AsyncFunction("sleepIngressAckVersion") { 2 }
    AsyncFunction("exportSleepIngressState") { handleId: String ->
      val ingress = synchronized(lock) { sleepIngresses[handleId] } ?: error("unknown sleep ingress handle")
      encode(ingress.exportState())
    }
    AsyncFunction("setSleepIngressLeaseDuration") { handleId: String, durationMs: Int ->
      val ingress = synchronized(lock) { sleepIngresses[handleId] } ?: error("unknown sleep ingress handle")
      ingress.setRelayLeaseDuration(durationMs.toLong())
    }
    AsyncFunction("releaseSleepIngressLease") { handleId: String, digest: String ->
      val ingress = synchronized(lock) { sleepIngresses[handleId] } ?: error("unknown sleep ingress handle")
      ingress.releaseRelayLease(digest)
    }
    AsyncFunction("pullSleepIngressFromRelay") { options: Map<String, Any>, promise: Promise ->
      ioExecutor.execute {
        try {
          val handleId = options["handleId"] as String
          val ingress = synchronized(lock) { sleepIngresses[handleId] } ?: error("unknown sleep ingress handle")
          val identity = makeIdentity(decode(options["noiseKey"] as String))
          val baseUrl = options["baseUrl"] as String
          val accountId = options["accountId"] as String
          val deviceId = options["deviceId"] as String
          val cursor = (options["cursor"] as? String) ?: ""
          val limit = ((options["limit"] as? Number) ?: 0).toLong()
          val autoAck = (options["autoAck"] as? Boolean) ?: false
          val timeoutMs = ((options["timeoutMs"] as? Number) ?: 15000).toLong()
          val raw = ingress.pullFromRelayJSON(identity, baseUrl, accountId, deviceId, cursor, limit, autoAck, timeoutMs)
          promise.resolve(raw)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_SLEEP_INGRESS", e.message, e)
        }
      }
    }
    AsyncFunction("ackSleepIngressRelay") { options: Map<String, Any>, promise: Promise ->
      ioExecutor.execute {
        try {
          val identity = makeIdentity(decode(options["noiseKey"] as String))
          val baseUrl = options["baseUrl"] as String
          val accountId = options["accountId"] as String
          val deviceId = options["deviceId"] as String
          val ackIdsCsv = options["ackIdsCsv"] as String
          val timeoutMs = ((options["timeoutMs"] as? Number) ?: 15000).toLong()
          Penbridge.ackSleepIngressRelay(identity, baseUrl, accountId, deviceId, ackIdsCsv, timeoutMs)
          promise.resolve(null)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_SLEEP_INGRESS", e.message, e)
        }
      }
    }
    AsyncFunction("ackSleepIngressRelayV2") { options: Map<String, Any>, promise: Promise ->
      ioExecutor.execute {
        try {
          val ingress = synchronized(lock) { sleepIngresses[options["handleId"] as String] } ?: error("unknown sleep ingress handle")
          val identity = makeIdentity(decode(options["noiseKey"] as String))
          val timeoutMs = ((options["timeoutMs"] as? Number) ?: 15000).toLong()
          Penbridge.ackSleepIngressRelayV2(ingress, identity, options["baseUrl"] as String, options["accountId"] as String, options["deviceId"] as String, options["ackIdsCsv"] as String, timeoutMs)
          promise.resolve(null)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_SLEEP_INGRESS", e.message, e)
        }
      }
    }
    AsyncFunction("postSealedSleepEnvelope") { options: Map<String, Any>, promise: Promise ->
      ioExecutor.execute {
        try {
          val identity = makeIdentity(decode(options["noiseKey"] as String))
          val baseUrl = options["baseUrl"] as String
          val accountId = options["accountId"] as String
          val deviceId = options["deviceId"] as String
          val envelope = decode(options["envelope"] as String)
          val timeoutMs = ((options["timeoutMs"] as? Number) ?: 15000).toLong()
          val raw = Penbridge.postSealedSleepEnvelopeJSON(identity, baseUrl, accountId, deviceId, envelope, timeoutMs)
          promise.resolve(raw)
        } catch (e: Exception) {
          promise.reject("ERR_PEN_SLEEP_INGRESS", e.message, e)
        }
      }
    }
    AsyncFunction("sealSleepEnvelope") { recipientPub: String, plaintext: String ->
      encode(Penbridge.sealSleepEnvelope(decode(recipientPub), decode(plaintext)))
    }
    AsyncFunction("sealSleepEnvelopeSigned") { recipientPub: String, noiseKey: String, plaintext: String ->
      encode(Penbridge.sealSleepEnvelopeSigned(decode(recipientPub), makeIdentity(decode(noiseKey)), decode(plaintext)))
    }
    AsyncFunction("stopSleepIngress") { handleId: String ->
      synchronized(lock) { sleepIngresses.remove(handleId) }?.stop()
      Unit
    }
    AsyncFunction("getApprovalSigningKeyStatus") { promise: Promise ->
      offModuleQueue(promise, "ERR_BIOMETRIC_STATUS") {
        approvalSigningKeyStatus()
      }
    }
    AsyncFunction("provisionApprovalSigningKey") { reason: String, promise: Promise ->
      ioExecutor.execute {
        provisionApprovalKeyWithBiometrics(reason, promise)
      }
    }
    AsyncFunction("signApprovalTranscript") { transcriptBase64Url: String, reason: String, promise: Promise ->
      ioExecutor.execute {
        val transcript = try {
          decode(transcriptBase64Url)
        } catch (e: Exception) {
          promise.reject("ERR_INVALID_TRANSCRIPT", "Invalid base64url transcript", e)
          return@execute
        }
        signApprovalWithBiometrics(transcript, reason, promise)
      }
    }
    AsyncFunction("resetApprovalSigningKey") { promise: Promise ->
      offModuleQueue(promise, "ERR_BIOMETRIC_RESET") {
        deleteApprovalSigningMaterial()
        null
      }
    }

    OnDestroy {
      backgroundQuiesce.destroy()
      mainHandler.post { ProcessLifecycleOwner.get().lifecycle.removeObserver(suspensionObserver) }
      // Queued behind startup on the same thread (a shut-down executor still runs what it queued).
      lifecycleExecutor.execute {
        lanDiscovery?.stop()
        networkPath?.stop()
      }
      lifecycleExecutor.shutdown()
      val all = synchronized(lock) {
        destroyed = true
        val pending = opens.values.toList()
        opens.clear()
        sendExecutors.clear()
        val result = DestroyTargets(pending, sockets.values.toList(), pairings.values.toList(), accountRooms.values.toList(), sleepIngresses.values.toList(), mediaProxy)
        sockets.clear()
        pairings.clear()
        accountRooms.clear()
        sleepIngresses.clear()
        mediaProxy = null
        result
      }
      all.opens.forEach { runCatching { it.cancel() } }
      runCatching {
        batchScheduler.execute { batcher.reset() }
      }
      batchScheduler.shutdown()
      ioExecutor.execute {
        all.sockets.forEach { runCatching { it.close(1001, "module destroyed") } }
        all.pairings.forEach { runCatching { it.close() } }
        all.rooms.forEach { runCatching { it.stop() } }
        all.ingresses.forEach { runCatching { it.stop() } }
        all.mediaProxy?.let { runCatching { it.close() } }
      }
      readers.shutdown()
      ioExecutor.shutdown()
    }
  }

  private fun isDestroyed(): Boolean = synchronized(lock) { destroyed }

  private fun utf8ByteLength(text: String): Int {
    var bytes = 0
    var i = 0
    val len = text.length
    while (i < len) {
      val code = text[i].code
      when {
        code < 0x80 -> bytes += 1
        code < 0x800 -> bytes += 2
        code in 0xD800..0xDBFF && i + 1 < len && text[i + 1].code in 0xDC00..0xDFFF -> {
          bytes += 4
          i += 1
        }
        else -> bytes += 3
      }
      i += 1
    }
    return bytes
  }

  // Inbound frames go through the batcher: an idle stream's frame reaches JS at once, a burst within 2 ms goes as one
  // onSocketMessages event (InboundBatcher).
  private fun enqueueMessage(id: String, text: String) {
    val byteCount = utf8ByteLength(text)
    runCatching {
      batchScheduler.execute {
        if (!isDestroyed()) batcher.enqueue(id, text, byteCount)
      }
    }
  }

  // Delivers what the socket holds before its close, on the batch thread, so frames keep their order.
  private fun flushAndClearBatch(id: String) {
    runCatching {
      batchScheduler.submit { batcher.finish(id) }.get()
    }
  }

  private fun emitBatch(id: String, texts: List<String>) {
    if (texts.size == 1) {
      sendEvent("onSocketMessage", mapOf("socketId" to id, "text" to texts[0]))
    } else {
      sendEvent("onSocketMessages", mapOf("socketId" to id, "texts" to texts))
    }
  }

  /**
   * A frame a native sink sends back on the socket (a resync request), on the socket's send executor like sendText.
   * When it cannot go out the sink is released: its item would stay stale, so JavaScript takes the socket's frames from
   * then on.
   */
  private fun sendNative(id: String, text: String) {
    val pair = synchronized(lock) {
      val sock = sockets[id]
      val exec = sendExecutors[id]
      if (sock != null && exec != null) sock to exec else null
    }
    if (pair == null) {
      NativeFrameIngress.shared.closed(id)
      return
    }
    val (socket, sendExec) = pair
    val queued = runCatching {
      sendExec.execute {
        if (runCatching { socket.sendText(text) }.isFailure) NativeFrameIngress.shared.closed(id)
      }
    }
    if (queued.isFailure) NativeFrameIngress.shared.closed(id)
  }

  private fun read(socket: Socket, id: String) {
    try {
      while (true) {
        val text = socket.recvText()
        // A native sink (none unless the Rust client core is on) may keep the frame from JavaScript.
        val decision = NativeFrameIngress.shared.route(id, text)
        decision.reply?.let { sendNative(id, it) }
        if (decision.deliverToJs) enqueueMessage(id, text)
      }
    } catch (e: Exception) {
      flushAndClearBatch(id)
      NativeFrameIngress.shared.closed(id)
      val message = e.message ?: "socket failed"
      val fields = message.split(":", limit = 3)
      val code = if (fields.size == 3 && fields[0] == "closed") fields[1].toIntOrNull() else null
      val event = mutableMapOf<String, Any>("socketId" to id, "code" to (code ?: 1006), "reason" to if (code != null) fields[2] else "", "clean" to (code != null))
      if (code == null) event["error"] = message
      val dead = synchronized(lock) {
        sockets.remove(id)
        sendExecutors.remove(id)
        destroyed
      }
      if (!dead) sendEvent("onSocketClose", event)
    }
  }

  private fun approvalPrefs(): android.content.SharedPreferences? =
    appContext.reactContext?.getSharedPreferences("si.goat.mobile.approvalSignKey.prefs.v1", Context.MODE_PRIVATE)

  private fun isStrongBiometricAvailable(context: Context): Boolean {
    val manager = BiometricManager.from(context)
    return manager.canAuthenticate(BiometricManager.Authenticators.BIOMETRIC_STRONG) ==
      BiometricManager.BIOMETRIC_SUCCESS
  }

  private fun loadApprovalKeystoreSecretKey(createIfMissing: Boolean): SecretKey? {
    val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
    val existing = ks.getKey("si.goat.mobile.approvalSignKey.aes.v1", null) as? SecretKey
    if (existing != null || !createIfMissing) return existing
    val specBuilder = KeyGenParameterSpec.Builder(
      "si.goat.mobile.approvalSignKey.aes.v1",
      KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
    )
      .setKeySize(256)
      .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
      .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
      .setUserAuthenticationRequired(true)
      .setInvalidatedByBiometricEnrollment(true)
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
      specBuilder.setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
    } else {
      @Suppress("DEPRECATION")
      specBuilder.setUserAuthenticationValidityDurationSeconds(-1)
    }
    val keyGen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
    keyGen.init(specBuilder.build())
    return keyGen.generateKey()
  }

  private fun deleteApprovalSigningMaterial() {
    approvalPrefs()?.edit()?.clear()?.commit()
    runCatching {
      val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
      if (ks.containsAlias("si.goat.mobile.approvalSignKey.aes.v1")) {
        ks.deleteEntry("si.goat.mobile.approvalSignKey.aes.v1")
      }
    }
  }

  private fun approvalSigningKeyStatus(): Map<String, Any> {
    val context = appContext.reactContext
    val bioAvailable = context != null && isStrongBiometricAvailable(context)
    val prefs = approvalPrefs()
    val wrapped = prefs?.getString("wrappedSeed", null)
    val signPub = prefs?.getString("signPub", null)
    val hasKey = !wrapped.isNullOrEmpty() && !signPub.isNullOrEmpty() &&
      runCatching { loadApprovalKeystoreSecretKey(false) != null }.getOrDefault(false)
    val result = mutableMapOf<String, Any>(
      "provisioned" to hasKey,
      "biometricAvailable" to bioAvailable,
      "biometricProtection" to if (bioAvailable) "android_keystore_biometric_aes" else "unavailable",
    )
    if (hasKey && signPub != null) {
      result["signPub"] = signPub
    }
    return result
  }

  private fun mapBiometricErrorCode(errorCode: Int): String = when (errorCode) {
    BiometricPrompt.ERROR_USER_CANCELED,
    BiometricPrompt.ERROR_NEGATIVE_BUTTON,
    BiometricPrompt.ERROR_CANCELED -> "ERR_BIOMETRIC_CANCELLED"
    BiometricPrompt.ERROR_HW_NOT_PRESENT,
    BiometricPrompt.ERROR_HW_UNAVAILABLE,
    BiometricPrompt.ERROR_NO_BIOMETRICS,
    BiometricPrompt.ERROR_NO_DEVICE_CREDENTIAL,
    BiometricPrompt.ERROR_LOCKOUT,
    BiometricPrompt.ERROR_LOCKOUT_PERMANENT -> "ERR_BIOMETRIC_UNAVAILABLE"
    else -> "ERR_BIOMETRIC_FAILED"
  }

  private fun authenticateCryptoObject(
    activity: FragmentActivity,
    title: String,
    subtitle: String,
    cipher: Cipher,
    promise: Promise,
    onAuthenticated: (Cipher) -> Unit,
  ) {
    val settled = AtomicBoolean(false)
    val executor = ContextCompat.getMainExecutor(activity)
    val promptInfo = BiometricPrompt.PromptInfo.Builder()
      .setTitle(title)
      .setSubtitle(subtitle)
      .setNegativeButtonText("Cancel")
      .setAllowedAuthenticators(BiometricManager.Authenticators.BIOMETRIC_STRONG)
      .build()
    val callback = object : BiometricPrompt.AuthenticationCallback() {
      override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
        if (settled.compareAndSet(false, true)) {
          promise.reject(mapBiometricErrorCode(errorCode), errString.toString(), null)
        }
      }

      override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
        val authedCipher = result.cryptoObject?.cipher
        if (authedCipher == null) {
          if (settled.compareAndSet(false, true)) {
            promise.reject("ERR_BIOMETRIC_FAILED", "Biometric authentication did not unlock cipher", null)
          }
          return
        }
        ioExecutor.execute {
          try {
            onAuthenticated(authedCipher)
          } catch (e: Exception) {
            if (settled.compareAndSet(false, true)) {
              promise.reject("ERR_BIOMETRIC_CRYPTO", e.message ?: "Biometric operation failed", e)
            }
          }
        }
      }
    }
    activity.runOnUiThread {
      if (activity.isFinishing || activity.isDestroyed) {
        if (settled.compareAndSet(false, true)) {
          promise.reject("ERR_BIOMETRIC_UNAVAILABLE", "Foreground activity is unavailable", null)
        }
        return@runOnUiThread
      }
      val prompt = BiometricPrompt(activity, executor, callback)
      prompt.authenticate(promptInfo, BiometricPrompt.CryptoObject(cipher))
    }
  }

  private fun provisionApprovalKeyWithBiometrics(reason: String, promise: Promise) {
    val context = appContext.reactContext
    val activity = appContext.currentActivity as? FragmentActivity
    if (context == null || activity == null || !isStrongBiometricAvailable(context)) {
      promise.reject(
        "ERR_BIOMETRIC_UNAVAILABLE",
        "Strong biometric authentication is required and must be enrolled on this device.",
        null,
      )
      return
    }
    try {
      deleteApprovalSigningMaterial()
      val aesKey = loadApprovalKeystoreSecretKey(true)
        ?: error("Unable to generate Android Keystore wrapping key")
      val cipher = Cipher.getInstance("AES/GCM/NoPadding")
      cipher.init(Cipher.ENCRYPT_MODE, aesKey)
      val subtitle = reason.trim().ifEmpty { "Protect your GOAT 2 approval key with biometrics" }
      authenticateCryptoObject(
        activity = activity,
        title = "GOAT 2 Approval Key",
        subtitle = subtitle,
        cipher = cipher,
        promise = promise,
      ) { authedCipher ->
        val seed = ByteArray(32)
        try {
          SecureRandom().nextBytes(seed)
          val pub = Ed25519.publicKeyFromSeed(seed)
          val pubB64 = encode(pub)
          val iv = authedCipher.iv
          val ciphertext = authedCipher.doFinal(seed)
          val packed = ByteArray(iv.size + ciphertext.size)
          System.arraycopy(iv, 0, packed, 0, iv.size)
          System.arraycopy(ciphertext, 0, packed, iv.size, ciphertext.size)
          val prefs = approvalPrefs() ?: error("SharedPreferences unavailable")
          val saved = prefs.edit()
            .putString("wrappedSeed", encode(packed))
            .putString("signPub", pubB64)
            .commit()
          if (!saved) error("Failed to persist wrapped approval key")
          promise.resolve(
            mapOf(
              "signPub" to pubB64,
              "biometricProtection" to "android_keystore_biometric_aes",
            ),
          )
        } finally {
          Arrays.fill(seed, 0.toByte())
        }
      }
    } catch (e: Exception) {
      promise.reject("ERR_BIOMETRIC_PROVISION", e.message ?: "Failed to provision approval key", e)
    }
  }

  private fun signApprovalWithBiometrics(transcript: ByteArray, reason: String, promise: Promise) {
    val context = appContext.reactContext
    val activity = appContext.currentActivity as? FragmentActivity
    if (context == null || activity == null || !isStrongBiometricAvailable(context)) {
      promise.reject(
        "ERR_BIOMETRIC_UNAVAILABLE",
        "Strong biometric authentication is unavailable on this device.",
        null,
      )
      return
    }
    val wrappedB64 = approvalPrefs()?.getString("wrappedSeed", null)
    if (wrappedB64.isNullOrEmpty()) {
      promise.reject("ERR_KEY_NOT_PROVISIONED", "Approval signing key has not been provisioned", null)
      return
    }
    try {
      val packed = decode(wrappedB64)
      if (packed.size <= 12) {
        promise.reject("ERR_KEY_NOT_PROVISIONED", "Stored wrapped approval key is malformed", null)
        return
      }
      val iv = packed.copyOfRange(0, 12)
      val ciphertext = packed.copyOfRange(12, packed.size)
      val aesKey = loadApprovalKeystoreSecretKey(false)
      if (aesKey == null) {
        deleteApprovalSigningMaterial()
        promise.reject("ERR_KEY_NOT_PROVISIONED", "Android Keystore key is missing", null)
        return
      }
      val cipher = Cipher.getInstance("AES/GCM/NoPadding")
      try {
        cipher.init(Cipher.DECRYPT_MODE, aesKey, GCMParameterSpec(128, iv))
      } catch (e: KeyPermanentlyInvalidatedException) {
        deleteApprovalSigningMaterial()
        promise.reject("ERR_BIOMETRIC_INVALIDATED", "Biometric enrollment changed; re-bind approval key", e)
        return
      }
      val subtitle = reason.trim().ifEmpty { "Confirm GOAT 2 approval" }
      authenticateCryptoObject(
        activity = activity,
        title = "Confirm GOAT 2 Approval",
        subtitle = subtitle,
        cipher = cipher,
        promise = promise,
      ) { authedCipher ->
        val seed = authedCipher.doFinal(ciphertext)
        try {
          val sig = Ed25519.sign(seed, transcript)
          val pub = Ed25519.publicKeyFromSeed(seed)
          promise.resolve(
            mapOf(
              "signature" to encode(sig),
              "signPub" to encode(pub),
              "biometricProtection" to "android_keystore_biometric_aes",
            ),
          )
        } finally {
          Arrays.fill(seed, 0.toByte())
        }
      }
    } catch (e: Exception) {
      promise.reject("ERR_SIGN_FAILED", e.message ?: "Failed to sign approval transcript", e)
    }
  }

  companion object {
    /**
     * Hands one socket's inbound frames to a native sink (the Rust client core, PRD Part 12 P12-9) before they are
     * queued for JavaScript. Without a registered sink nothing changes. False when another sink holds the socket.
     */
    @JvmStatic
    fun registerSocketIngress(socketId: String, sink: NativeFrameSink): Boolean =
      NativeFrameIngress.shared.register(socketId, sink)

    /** Stops handing the socket's frames to its sink; false when none was registered. */
    @JvmStatic
    fun unregisterSocketIngress(socketId: String): Boolean = NativeFrameIngress.shared.unregister(socketId)
  }
}
