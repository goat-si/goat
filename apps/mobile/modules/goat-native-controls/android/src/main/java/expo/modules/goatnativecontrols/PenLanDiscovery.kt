package expo.modules.goatnativecontrols

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import android.os.Build
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit

/**
 * Finds Pen nodes on the LAN that run a direct listener (mDNS `_pen._tcp`, contract "LAN discovery") and keeps one
 * resolved `ip:port` per node, which the phone races beside the node's relays (mobile PRD Phase 0). A result is only a
 * hint: the Noise handshake with the paired node's key decides who answered, and Go drops a hint that is not a private
 * LAN or overlay address. NsdManager needs no runtime permission; when discovery cannot start, nothing is found and
 * every session uses the relays as before.
 *
 * LanDiscoveryCore holds the state, the bounded browse windows, the resolve timeout and the candidate debounce; this
 * class runs it on one discovery thread and talks to NsdManager, whose callbacks it posts back to that thread. The
 * SharedPreferences and NsdManager lookups happen there too, never on the thread that creates the module. The iOS twin
 * is ios/PenLANDiscovery.swift.
 */
internal class PenLanDiscovery(context: Context, onCandidate: (String) -> Unit) {
  companion object {
    const val SERVICE_TYPE = "_pen._tcp."
    private const val PREFS = "si.goat.mobile.pen"
    /** Set once the phone has browsed, so later launches start browsing at module creation. */
    private const val USED_KEY = "lanDiscovery"

    /** The node id a result advertises a direct listener for: its service name, when TXT names it and lists direct. */
    fun directNode(serviceName: String, txt: Map<String, String>): String? =
      if (serviceName.isNotEmpty() && txt["node"] == serviceName && (txt["caps"] ?: "").split(",").contains("direct")) serviceName else null

    /** `ip:port` (IPv6 in brackets, without zone), or null. */
    fun hostPort(host: InetAddress?, port: Int): String? = when {
      port !in 1..65535 -> null
      host is Inet4Address -> "${host.hostAddress}:$port"
      host is Inet6Address -> host.hostAddress?.substringBefore('%')?.let { "[$it]:$port" }
      else -> null
    }
  }

  private val app = context.applicationContext
  private val thread = ScheduledThreadPoolExecutor(1) { runnable -> Thread(runnable, "goat-pen-lan").apply { isDaemon = true } }.apply {
    // stop() ends discovery for good: pending windows, timeouts and debounces need not run after it.
    executeExistingDelayedTasksAfterShutdownPolicy = false
  }
  // Only touched on `thread`.
  private val nsd by lazy { app.getSystemService(Context.NSD_SERVICE) as? NsdManager }
  private val prefs by lazy { app.getSharedPreferences(PREFS, Context.MODE_PRIVATE) }
  private var discoveryListener: NsdManager.DiscoveryListener? = null
  // What dials and the status call read, published by the discovery thread after each change: no caller ever waits
  // for that thread.
  @Volatile private var published = LanDiscoveryCore.Snapshot.EMPTY

  private val core: LanDiscoveryCore<NsdServiceInfo> = LanDiscoveryCore(object : LanDiscoveryCore.Platform<NsdServiceInfo> {
    override fun schedule(delayMs: Long, work: () -> Unit): () -> Unit {
      val future = thread.schedule({ run(work) }, delayMs, TimeUnit.MILLISECONDS)
      return { future.cancel(false) }
    }
    override fun usedBefore() = prefs.getBoolean(USED_KEY, false)
    override fun markUsed() {
      if (!prefs.getBoolean(USED_KEY, false)) prefs.edit().putBoolean(USED_KEY, true).apply()
    }
    override fun startBrowse(browseId: Long): Boolean {
      val nsd = nsd ?: return false
      val listener = discoveryListener(browseId)
      discoveryListener = listener
      return runCatching { nsd.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, listener) }
        .onFailure { discoveryListener = null }
        .isSuccess
    }
    override fun stopBrowse() {
      val listener = discoveryListener ?: return
      discoveryListener = null
      runCatching { nsd?.stopServiceDiscovery(listener) }
    }
    override fun resolve(service: NsdServiceInfo, token: Long): () -> Unit = resolveService(service, token)
    override fun serviceName(service: NsdServiceInfo): String = service.serviceName ?: ""
    // stopServiceResolution needs API 34; before it a timed-out resolve runs on and holds Android's one resolver.
    override val canCancelResolve = Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE
  }, onCandidate)

  /** Opens a browse window if an earlier launch browsed, unless the app is in the background (module startup). */
  fun startIfUsedBefore() = post { core.startIfUsedBefore() }

  /** Opens a browse window (each dial), or extends the one that runs. */
  fun start() = post { core.start() }

  /** The app went to the background: no multicast browsing there. Resolved addresses stay. */
  fun pause() = post { core.pause() }

  /** The app returned to the foreground: browses again if the phone browsed before. */
  fun resume() = post { core.resume() }

  /** The network changed: the old network's addresses go and, in the foreground, the new network is browsed. */
  fun networkChanged(summary: String) = post { core.networkChanged(summary) }

  /** The node's discovered direct address, or "" when none is known. */
  fun candidates(nodeId: String): String = published.candidates(nodeId)

  /** What discovery knows of one node (LanDiscoveryCore.Snapshot.status). */
  fun status(nodeId: String): Map<String, Any> = published.status(nodeId)

  fun stop() {
    post { core.stop() }
    thread.shutdown()
  }

  private fun post(work: () -> Unit) {
    runCatching { thread.execute { run(work) } }
  }

  // On the discovery thread.
  private fun run(work: () -> Unit) {
    work()
    published = core.snapshot()
  }

  private fun discoveryListener(browseId: Long) = object : NsdManager.DiscoveryListener {
    override fun onDiscoveryStarted(serviceType: String) {
      post { core.browseStarted(browseId) }
    }
    override fun onDiscoveryStopped(serviceType: String) {}
    override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {
      post { core.browseFailed(browseId) }
    }
    override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {}
    override fun onServiceFound(info: NsdServiceInfo) {
      post { core.serviceFound(browseId, info) }
    }
    override fun onServiceLost(info: NsdServiceInfo) {
      post { core.serviceLost(browseId, info.serviceName ?: "") }
    }
  }

  // On `thread`.
  @Suppress("DEPRECATION") // resolveService and NsdServiceInfo.host: their replacements need API 34.
  private fun resolveService(service: NsdServiceInfo, token: Long): () -> Unit {
    val nsd = nsd
    if (nsd == null) {
      post { core.resolveFailed(token) }
      return {}
    }
    val listener = object : NsdManager.ResolveListener {
      override fun onResolveFailed(serviceInfo: NsdServiceInfo, errorCode: Int) {
        post { core.resolveFailed(token) }
      }
      override fun onServiceResolved(resolved: NsdServiceInfo) {
        val txt = resolved.attributes.mapValues { (_, v) -> v?.toString(Charsets.UTF_8) ?: "" }
        val node = directNode(resolved.serviceName ?: "", txt)
        val address = node?.let { hostPort(resolved.host, resolved.port) }
        post { core.resolved(token, LanDiscoveryCore.Resolution(node, address)) }
      }
    }
    if (runCatching { nsd.resolveService(service, listener) }.isFailure) {
      post { core.resolveFailed(token) }
      return {}
    }
    // A timed-out resolve is stopped where Android allows it (API 34); before that its late answer is ignored.
    return {
      if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) runCatching { nsd.stopServiceResolution(listener) }
    }
  }
}
