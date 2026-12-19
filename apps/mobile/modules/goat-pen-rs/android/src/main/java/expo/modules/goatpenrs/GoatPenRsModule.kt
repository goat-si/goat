package expo.modules.goatpenrs

import android.util.Base64
import android.content.ComponentCallbacks2
import android.content.res.Configuration
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import expo.modules.goatnativecontrols.PenDirectHintOwnership
import expo.modules.goatpenrs.core.GoatBoardBridge
import expo.modules.goatpenrs.core.GoatClientCoreSockets
import expo.modules.goatpenrs.core.GoatFeedReducerBridge
import expo.modules.goatpenrs.core.GoatPenRustHintProvider
import expo.modules.goatpenrs.core.GoatPenTransportBridge
import expo.modules.goatpenrs.core.PenChannel
import expo.modules.goatpenrs.core.resolvePenChannel
import expo.modules.goatpenrs.core.PenOpenOptions
import expo.modules.goatpenrs.core.clientWsZstdOffer
import expo.modules.goatpenrs.core.decodeClientWsZstd
import expo.modules.goatpenrs.core.defaultPenTransportConfig
import expo.modules.goatpenrs.core.penCompiledRelays
import expo.modules.goatpenrs.core.penDirectHintCacheOpen
import expo.modules.goatpenrs.core.penForgetPaths
import expo.modules.goatpenrs.core.penNewIdentity
import expo.modules.goatpenrs.core.penRetireTunnels
import expo.modules.goatthreadfeed.FeedReducerRegistry
import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import si.goat.mobile.pen.MemoryTrimDispatcher

/** The events GoatPenRsModule itself sends; service groups add theirs through [GoatPenRsServiceGroups.events]. */
internal val GOAT_PEN_RS_CORE_EVENTS = listOf(
  "onTransportActivity",
  "onCoreError",
  "onPenSocketOpen",
  "onPenSocketMessage",
  "onPenSocketMessages",
  "onPenSocketBinary",
  "onPenSocketClose",
)

/**
 * Expo entrypoint of the Rust client core (PRD Part 12). One engine per attached Pen socket ([GoatClientCoreSockets]),
 * fed by the socket's reader thread through GoatNativeControls' NativeFrameIngress; every onTransportActivity event names the
 * socket it counts, so JS touches only that socket's watchdog and lease. Linked only into builds whose Rust artifacts
 * match the sources (plugins/withGoatPenRs.cjs).
 */
class GoatPenRsModule : Module() {
  /** Built on the first attachSocket. Guarded by this module's monitor. */
  private var sockets: GoatClientCoreSockets? = null
  /** Pairing, idle launches and recovery launches do not construct a transport. */
  private var transport: GoatPenTransportBridge? = null
  private var board: GoatBoardBridge? = null
  private var destroyed = false
  private val trimExecutor = Executors.newSingleThreadExecutor { task -> Thread(task, "goat-core-trim") }
  private val trim = MemoryTrimDispatcher(listOf({ existingSockets()?.trimMemory() }))
  private val memoryCallbacks = object : ComponentCallbacks2 {
    override fun onTrimMemory(level: Int) {
      if (level < ComponentCallbacks2.TRIM_MEMORY_RUNNING_LOW) return
      try { trimExecutor.execute { trim.trim(level) } } catch (_: RejectedExecutionException) { }
    }
    override fun onLowMemory() = onTrimMemory(ComponentCallbacks2.TRIM_MEMORY_COMPLETE)
    override fun onConfigurationChanged(configuration: Configuration) = Unit
  }

  @Synchronized
  private fun boardBridge(): GoatBoardBridge? {
    if (destroyed) return null
    return board ?: GoatBoardBridge().also { board = it }
  }

  private fun boardDestroyed(): Map<String, Any?> = mapOf("ok" to false, "rejection" to mapOf("code" to "scope_not_attached", "message" to "module destroyed"))

  @Synchronized
  private fun existingSockets(): GoatClientCoreSockets? = sockets

  @Synchronized
  private fun existingTransport(): GoatPenTransportBridge? = transport

  private fun channel(): PenChannel =
    resolvePenChannel(appContext.applicationContext.packageName)

  private fun fenceDirectHints(nodeId: String) {
    existingTransport()?.let { bridge ->
      bridge.forgetDirectAddrs(nodeId)
      bridge.forgetNodeRelayWinner(nodeId)
    }
  }

  @Synchronized
  private fun ensureTransport(): GoatPenTransportBridge {
    if (destroyed) throw IllegalStateException("module destroyed")
    return transport ?: run {
      val channel = channel()
      val cfg = defaultPenTransportConfig().copy(
        channel = channel,
        enforceRelayAllowlist = true,
      )
      GoatPenTransportBridge(
        config = cfg,
        emit = { name, body ->
          if (channel == PenChannel.DEV && name == "onPenSocketOpen") {
            android.util.Log.i("GoatPenRs", "GoatPenRs machine socket opened")
          }
          sendEvent(name, body)
        },
      ).also { transport = it }
    }
  }

  /**
   * Attaches under the module monitor, so an attach either finishes before OnDestroy takes the table (which then detaches
   * it) or sees the module destroyed and attaches nothing.
   */
  @Synchronized
  private fun attach(socketId: String): Boolean {
    if (destroyed) return false
    val table = sockets ?: GoatClientCoreSockets(
      onActivity = { id, activity ->
        sendEvent(
          "onTransportActivity",
          mapOf(
            "socketId" to id,
            "sequence" to activity.sequence.toDouble(),
            "frames" to activity.frames.toDouble(),
            "bytes" to activity.bytes.toDouble(),
          ),
        )
      },
      onError = { id, error ->
        sendEvent("onCoreError", mapOf("socketId" to id, "message" to error.toString()))
      },
    ).also { sockets = it }
    return table.attach(socketId)
  }

  @Synchronized
  private fun takeForDestroy(): Pair<GoatClientCoreSockets?, GoatPenTransportBridge?> {
    destroyed = true
    val s = sockets.also { sockets = null }
    val t = transport.also { transport = null }
    board?.destroy()
    board = null
    return Pair(s, t)
  }

  override fun definition() = ModuleDefinition {
    Name("GoatPenRs")
    // One declaration for the module and every service group: on Android, Expo keeps only the last one.
    Events(GoatPenRsServiceGroups.events(GOAT_PEN_RS_CORE_EVENTS))

    // goat.mobile.pen_services.v1 groups, one class each (GoatPenRs<Group>.kt). Group lanes edit only their file.
    pairingDefinition(this)
    httpMediaDefinition(this)
    sleepDefinition(this)
    outboxDefinition(this)

    OnCreate {
      appContext.applicationContext.registerComponentCallbacks(memoryCallbacks)
      FeedReducerRegistry.register(GoatFeedReducerBridge::create)
      sleepModuleCreated()
    }

    OnDestroy {
      appContext.applicationContext.unregisterComponentCallbacks(memoryCallbacks)
      trimExecutor.shutdown()
      sleepModuleDestroyed()
      val (s, t) = takeForDestroy()
      pairingTeardown()
      t?.destroy()
      s?.detachAll()
    }

    Function("claimDirectHints") {
      val ownership = PenDirectHintOwnership.shared
      ownership.claimRust {
        val path = ownership.cacheFilePath(appContext.applicationContext)
        GoatPenRustHintProvider(penDirectHintCacheOpen(path, channel()))
      } != null
    }

    // Whether this process already has the Rust provider (a JS reload inherits it): read only, opens nothing.
    Function("directHintsClaimed") { PenDirectHintOwnership.shared.rustProvider is GoatPenRustHintProvider }

    // A JS runtime that did not claim the file forgets by deleting it, never loading it; false once a provider owns it
    // (mobile Pen L3-A). On the hint queue, behind any forget already queued.
    AsyncFunction("discardDirectHints") {
      val ownership = PenDirectHintOwnership.shared
      ownership.discardUnclaimed(ownership.cacheFilePath(appContext.applicationContext))
    }.runOnQueue(GoatPenRustHintProvider.queue)

    AsyncFunction("directHintsReady") { timeoutMs: Int ->
      GoatPenRustHintProvider.claimed().cache.waitLoaded(timeoutMs.coerceAtLeast(0).toUInt())
    }.runOnQueue(GoatPenRustHintProvider.queue)

    AsyncFunction("directHintsForget") { nodeIds: List<String> ->
      nodeIds.forEach(::fenceDirectHints)
      GoatPenRustHintProvider.claimed().cache.forgetNodes(nodeIds)
    }.runOnQueue(GoatPenRustHintProvider.queue)

    AsyncFunction("directHintsForgetStoredBefore") { nodeIds: List<String>, atMs: Double ->
      require(atMs.isFinite() && atMs >= 0 && atMs < Long.MAX_VALUE.toDouble()) { "invalid direct hint cutoff" }
      nodeIds.forEach(::fenceDirectHints)
      GoatPenRustHintProvider.claimed().cache.forgetNodesStoredBefore(nodeIds, atMs.toLong())
    }.runOnQueue(GoatPenRustHintProvider.queue)

    AsyncFunction("directHintsClear") {
      existingTransport()?.let { bridge ->
        bridge.clearDirectAddrs()
        bridge.forgetRelayWinners()
      }
      GoatPenRustHintProvider.claimed().clear()
    }.runOnQueue(GoatPenRustHintProvider.queue)

    AsyncFunction("directHintsNetworkChanged") {
      existingTransport()?.forgetRelayWinners()
      // Every Rust dialer and the MagicDNS names (process-wide), with or without a transport this launch.
      penForgetPaths()
      GoatPenRustHintProvider.claimed().noteNetworkChanged()
    }.runOnQueue(GoatPenRustHintProvider.queue)

    // Direct WebSocket codec only. The Go Pen reader cannot deliver raw Z1 messages.
    Function("offerClientWsZstd") { reqId: String -> clientWsZstdOffer(reqId) }
    Function("decodeClientWsZstd") { bytes: ByteArray, mode: String ->
      decodeClientWsZstd(bytes, mode)
    }

    // Each call takes one map lookup and one short engine call; none waits on I/O or another thread.
    Function("attachBoard") { scope: Map<String, Any?>, json: String -> boardBridge()?.attachBoard(scope, json) ?: boardDestroyed() }
    Function("applyBoard") { scope: Map<String, Any?>, json: String -> boardBridge()?.applyBoard(scope, json) ?: boardDestroyed() }
    Function("drainBoard") { scope: Map<String, Any?>, revision: Double -> boardBridge()?.drainBoard(scope, revision) ?: boardDestroyed() }
    Function("markBoardRead") { scope: Map<String, Any?>, seq: Double -> boardBridge()?.markRead(scope, seq) ?: boardDestroyed() }
    Function("detachBoard") { scope: Map<String, Any?> -> boardBridge()?.detachBoard(scope) ?: boardDestroyed() }
    Function("attachSocket") { socketId: String ->
      attach(socketId)
    }

    Function("detachSocket") { socketId: String ->
      existingSockets()?.detach(socketId) ?: false
    }

    Function("routeSubscription") { socketId: String, subId: String, scope: Map<String, Any?> ->
      val parsed = GoatClientCoreSockets.scope(scope) ?: throw IllegalArgumentException("invalid scope")
      existingSockets()?.route(socketId, subId, parsed) ?: false
    }

    Function("unrouteSubscription") { socketId: String, subId: String ->
      existingSockets()?.unroute(socketId, subId) ?: false
    }

    Function("stats") { socketId: String ->
      val stats = existingSockets()?.engine(socketId)?.stats() ?: return@Function null
      mapOf(
        "revision" to stats.revision.toDouble(),
        "pendingChanges" to stats.pendingChanges.toDouble(),
        "scopes" to stats.scopes.toDouble(),
        "routes" to stats.routes.toDouble(),
        "jsItems" to stats.jsItems.toDouble(),
        "rawConsumed" to stats.rawConsumed.toDouble(),
        "rawRejected" to stats.rawRejected.toDouble(),
        "activityListeners" to stats.activityListeners.toDouble(),
        "listenerFailures" to stats.listenerFailures.toDouble(),
      )
    }

    // Default transport for machine WebSockets on linked builds.
    Function("penTransportAvailable") { true }
    // The relays compiled into this build's channel (pen_compiled_relays): the machine socket path's list, read without
    // the Go module (mobile Pen L1-E). Static data in this library; no I/O.
    Function("penCompiledRelays") { penCompiledRelays(channel()) }

    Function("penNewIdentity") {
      val keys = penNewIdentity()
      mapOf(
        "nodeId" to keys.nodeId,
        "noisePub" to keys.noisePubB64,
        "noiseKey" to keys.noiseKeyB64,
        "signPub" to keys.signPubB64,
        "signKey" to keys.signKeyB64,
      )
    }

    Function("penOpenSocket") { raw: Map<String, Any?> ->
      val socketId = raw["socketId"] as? String ?: throw IllegalArgumentException("missing socketId")
      val nodeId = raw["nodeId"] as? String ?: throw IllegalArgumentException("missing nodeId")
      val remoteNoisePub = raw["remoteNoisePub"] as? String ?: throw IllegalArgumentException("missing remoteNoisePub")
      val localNoiseKey = raw["localNoiseKey"] as? String ?: throw IllegalArgumentException("missing localNoiseKey")
      val localSignKey = (raw["localSignKey"] as? String) ?: ""
      val service = raw["service"] as? String ?: throw IllegalArgumentException("missing service")
      val wsPath = raw["wsPath"] as? String ?: throw IllegalArgumentException("missing wsPath")
      val generation = ((raw["generation"] as? Number)?.toLong() ?: 0L).coerceAtLeast(0L).toULong()
      val timeoutMs = ((raw["timeoutMs"] as? Number)?.toLong() ?: 15_000L).coerceAtLeast(0L).toULong()
      val relays = (raw["relays"] as? List<*>)?.filterIsInstance<String>() ?: emptyList()
      val fallbackRelays = (raw["fallbackRelays"] as? List<*>)?.filterIsInstance<String>() ?: emptyList()
      val direct = (raw["direct"] as? List<*>)?.filterIsInstance<String>() ?: emptyList()
      val opts = PenOpenOptions(
        socketId = socketId,
        generation = generation,
        nodeId = nodeId,
        remoteNoisePubB64 = remoteNoisePub,
        localNoiseKeyB64 = localNoiseKey,
        localSignKeyB64 = localSignKey,
        relays = relays,
        fallbackRelays = fallbackRelays,
        direct = direct,
        service = service,
        wsPath = wsPath,
        timeoutMs = timeoutMs,
      )
      ensureTransport().openSocket(opts)
      true
    }

    Function("penCancelOpen") { socketId: String, generation: Double ->
      existingTransport()?.cancelOpen(socketId, generation.toLong().coerceAtLeast(0L).toULong()) ?: false
    }

    Function("penSendText") { socketId: String, text: String ->
      ensureTransport().sendText(socketId, text)
      true
    }

    Function("penSendBinary") { socketId: String, dataBase64: String ->
      // Base64 length of the largest permitted 16 KiB PCM16 chunk.
      require(dataBase64.length <= 21_848) { "speech frame too large" }
      val bytes = Base64.decode(dataBase64, Base64.DEFAULT)
      ensureTransport().sendBinary(socketId, bytes)
      true
    }

    Function("penOfferSchemaBinary") { socketId: String, reqId: String ->
      ensureTransport().offerSchemaBinary(socketId, reqId)
      true
    }

    Function("penOfferClientWsZstd") { socketId: String, reqId: String, includeSchemaBinary: Boolean ->
      ensureTransport().offerClientWsZstd(socketId, reqId, includeSchemaBinary)
      true
    }

    Function("penSendSchemaBinary") { socketId: String, text: String ->
      ensureTransport().sendSchemaBinary(socketId, text)
      true
    }

    Function("penCloseSocket") { socketId: String, code: Int, reason: String ->
      val safeCode = code.coerceIn(0, 65535).toUShort()
      existingTransport()?.closeSocket(socketId, safeCode, reason) ?: false
    }

    Function("penSocketPath") { socketId: String ->
      existingTransport()?.socketPath(socketId) ?: "unknown"
    }

    // What the person is looking at (penTransportBridge.ts): other threads and background sockets wait
    // the offscreen window. No transport yet means no queued frames, so there is nothing to scope.
    Function("penSetActiveScope") { socketIds: List<String>, threadId: String? ->
      val transport = existingTransport() ?: return@Function false
      transport.setActiveScope(socketIds, threadId)
      true
    }

    Function("penClearActiveScope") {
      val transport = existingTransport() ?: return@Function false
      transport.clearActiveScope()
      true
    }

    Function("penForgetRelayWinners") {
      existingTransport()?.forgetRelayWinners()
      penForgetPaths()
    }

    // Process-wide path signals (L2-E): no transport or service is created for them.
    Function("penForgetPaths") {
      penForgetPaths()
    }

    Function("penRetireTunnels") {
      penRetireTunnels().toInt()
    }

    Function("penForgetNodeRelayWinner") { nodeId: String ->
      existingTransport()?.forgetNodeRelayWinner(nodeId)
    }

    Function("penForgetDirectAddrs") { nodeId: String ->
      existingTransport()?.forgetDirectAddrs(nodeId)
    }

    Function("penClearDirectAddrs") {
      existingTransport()?.clearDirectAddrs()
    }

    Function("penTransportStats") {
      existingTransport()?.stats()
    }
  }
}
