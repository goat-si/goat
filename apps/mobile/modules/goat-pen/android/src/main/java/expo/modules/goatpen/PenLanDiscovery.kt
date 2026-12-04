package expo.modules.goatpen

import android.content.Context
import android.net.nsd.NsdManager
import android.net.nsd.NsdServiceInfo
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress

/**
 * Finds Pen nodes on the LAN that run a direct listener (mDNS `_pen._tcp`, contract "LAN discovery") and keeps one
 * resolved `ip:port` per node, which the phone races beside the node's relays (mobile PRD Phase 0). A result is only a
 * hint: the Noise handshake with the paired node's key decides who answered, and Go drops a hint that is not a private
 * LAN or overlay address. NsdManager needs no runtime permission; when discovery cannot start, nothing is found and
 * every session uses the relays as before. The iOS twin is ios/PenLANDiscovery.swift.
 */
internal class PenLanDiscovery(context: Context) {
  companion object {
    const val SERVICE_TYPE = "_pen._tcp."
    private const val PREFS = "si.goat.mobile.pen"
    /** Set once the phone has browsed, so later launches start browsing at module creation. */
    private const val USED_KEY = "lanDiscovery"
    private const val MAX_NODES = 32
    private const val MAX_QUEUED = 64
    private const val MAX_TRACKED = 256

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
  private val nsd = app.getSystemService(Context.NSD_SERVICE) as? NsdManager
  private val prefs = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
  private val lock = Any()
  private val addressByNode = HashMap<String, String>()
  // Services found and not lost since, each with the generation of its latest sighting: a resolution counts only if
  // its service is still present under the generation it was started for. Bounded by MAX_TRACKED.
  private val present = HashMap<String, Long>()
  private var generation = 0L
  private val queue = ArrayDeque<Pair<NsdServiceInfo, Long>>()
  private var resolving = false
  private var listener: NsdManager.DiscoveryListener? = null
  private var stopped = false

  fun startIfUsedBefore() {
    if (prefs.getBoolean(USED_KEY, false)) start()
  }

  /** Starts discovery (once; again after it failed to start). */
  fun start() {
    val nsd = nsd ?: return
    val created = synchronized(lock) {
      if (listener != null || stopped) return
      prefs.edit().putBoolean(USED_KEY, true).apply()
      newListener().also { listener = it }
    }
    runCatching { nsd.discoverServices(SERVICE_TYPE, NsdManager.PROTOCOL_DNS_SD, created) }
      .onFailure { synchronized(lock) { if (listener === created) listener = null } }
  }

  /** The node's discovered direct address, or "" when none is known. */
  fun candidates(nodeId: String): String = synchronized(lock) { addressByNode[nodeId] ?: "" }

  fun stop() {
    val current = synchronized(lock) {
      stopped = true
      queue.clear()
      present.clear()
      addressByNode.clear()
      listener.also { listener = null }
    }
    if (current != null) runCatching { nsd?.stopServiceDiscovery(current) }
  }

  private fun newListener() = object : NsdManager.DiscoveryListener {
    override fun onDiscoveryStarted(serviceType: String) {}
    override fun onDiscoveryStopped(serviceType: String) {}
    override fun onStartDiscoveryFailed(serviceType: String, errorCode: Int) {
      synchronized(lock) { if (listener === this) listener = null }
    }
    override fun onStopDiscoveryFailed(serviceType: String, errorCode: Int) {}
    override fun onServiceFound(info: NsdServiceInfo) = schedule(info)
    override fun onServiceLost(info: NsdServiceInfo) {
      synchronized(lock) {
        present.remove(info.serviceName)
        addressByNode.remove(info.serviceName)
        queue.removeAll { it.first.serviceName == info.serviceName }
      }
    }
  }

  // NsdManager resolves one service at a time on older Android versions, so resolutions run in turn. A sighting gets a
  // new generation only once its resolution is scheduled: a service already queued is replaced in place, and one that
  // finds the queue (or the tracked set) full is dropped without touching what is tracked.
  private fun schedule(info: NsdServiceInfo) {
    val next = synchronized(lock) {
      val name = info.serviceName
      if (stopped || (name !in present && present.size >= MAX_TRACKED)) return
      val queued = queue.indexOfFirst { it.first.serviceName == name }
      if (queued < 0 && resolving && queue.size >= MAX_QUEUED) return
      generation += 1
      present[name] = generation
      val entry = info to generation
      when {
        queued >= 0 -> queue[queued] = entry
        resolving -> queue.addLast(entry)
        else -> {
          resolving = true
          return@synchronized entry
        }
      }
      null
    } ?: return
    resolve(next.first, next.second)
  }

  private fun resolveNext() {
    val next = synchronized(lock) {
      if (stopped || queue.isEmpty()) {
        resolving = false
        null
      } else {
        queue.removeFirst()
      }
    } ?: return
    resolve(next.first, next.second)
  }

  @Suppress("DEPRECATION") // resolveService and NsdServiceInfo.host: their replacements need API 34.
  private fun resolve(info: NsdServiceInfo, gen: Long) {
    val nsd = nsd
    if (nsd == null) {
      resolveNext()
      return
    }
    val listener = object : NsdManager.ResolveListener {
      override fun onResolveFailed(serviceInfo: NsdServiceInfo, errorCode: Int) = resolveNext()
      override fun onServiceResolved(resolved: NsdServiceInfo) {
        val txt = resolved.attributes.mapValues { (_, v) -> v?.toString(Charsets.UTF_8) ?: "" }
        val node = directNode(resolved.serviceName, txt)
        val address = node?.let { hostPort(resolved.host, resolved.port) }
        synchronized(lock) {
          when {
            stopped || present[resolved.serviceName] != gen -> {}
            node == null || address == null -> addressByNode.remove(resolved.serviceName)
            addressByNode.containsKey(node) || addressByNode.size < MAX_NODES -> addressByNode[node] = address
          }
        }
        resolveNext()
      }
    }
    runCatching { nsd.resolveService(info, listener) }.onFailure { resolveNext() }
  }
}
