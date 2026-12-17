package expo.modules.goatnativecontrols

/**
 * LAN discovery's state and timing, free of Android types so it runs in plain JVM tests (PenLanDiscovery is the
 * NsdManager side). Every method runs on one discovery thread: the platform's schedule() and the NsdManager callbacks
 * the adapter posts back all run there, so nothing here locks.
 *
 * Browsing runs in bounded windows (BROWSE_WINDOW_MS), never continuously: each dial (start), a return to the
 * foreground and a network change open one, and pause() ends it when the app goes to the background. Resolutions run
 * one at a time (NsdManager allows one on older Android versions), each bounded by RESOLVE_TIMEOUT_MS so a resolve that
 * never answers cannot stall the queue. Resolved addresses outlive a window and are dropped when the network changes.
 * The iOS twin is ios/PenLANDiscovery.swift.
 */
internal class LanDiscoveryCore<S>(
  private val platform: Platform<S>,
  private var onCandidate: ((String) -> Unit)?,
) {
  companion object {
    const val BROWSE_WINDOW_MS = 15_000L
    const val RESOLVE_TIMEOUT_MS = 5_000L
    /**
     * Before API 34 a timed-out resolve cannot be cancelled and Android runs one at a time: the next waits for its
     * answer, at most this long after it started, so a resolve that never answers cannot block the queue for good.
     */
    const val STALLED_RESOLVE_MS = 30_000L
    const val CANDIDATE_DEBOUNCE_MS = 500L
    private const val MAX_NODES = 32
    private const val MAX_QUEUED = 32
  }

  interface Platform<S> {
    /** Runs work on the discovery thread after delayMs; returns a cancel. */
    fun schedule(delayMs: Long, work: () -> Unit): () -> Unit
    fun usedBefore(): Boolean
    fun markUsed()
    /** Starts a browse whose callbacks carry browseId; false when it cannot start. */
    fun startBrowse(browseId: Long): Boolean
    fun stopBrowse()
    /** Starts resolving the service; its answer comes back as resolved/resolveFailed with token. Returns a cancel. */
    fun resolve(service: S, token: Long): () -> Unit
    fun serviceName(service: S): String
    /** Whether resolve()'s cancel stops the platform's resolution (API 34); before that it keeps running. */
    val canCancelResolve: Boolean
  }

  /** What a resolution found: the node a direct listener advertises (null: not one) and its usable `ip:port`. */
  data class Resolution(val node: String?, val address: String?)

  private class Resolving(val name: String, val token: Long, val cancel: () -> Unit, val timeout: () -> Unit)

  /** A resolution given up on that the platform still runs (it could not be cancelled). */
  private class Outstanding(val token: Long, val release: () -> Unit)

  private val addressByNode = HashMap<String, String>()
  private val advertised = HashSet<String>()
  private val lastResult = HashMap<String, String>()
  private val pendingEvents = HashSet<String>()
  private val queue = LinkedHashMap<String, S>()
  private var resolving: Resolving? = null
  private var outstanding: Outstanding? = null
  private var nextToken = 0L
  private var browseId = 0L
  private var browsing = false
  private var browseStarted = false
  private var windowEnd: (() -> Unit)? = null
  private var pathSummary: String? = null
  private var paused = false
  /** Set by pause() and cleared by resume() only: the host lifecycle, which no automatic start overrides. */
  private var background = false
  private var stopped = false

  /** Opens a browse window if an earlier launch browsed, unless the app is in the background. */
  fun startIfUsedBefore() {
    if (!background && platform.usedBefore()) start()
  }

  /** Opens a browse window, or extends the one that runs. */
  fun start() {
    paused = false
    openWindow()
  }

  /** The app went to the background: ends the browse window and the resolution in flight. Addresses stay. */
  fun pause() {
    background = true
    paused = true
    endBrowse()
  }

  /** The app returned to the foreground: browse again if the phone browsed before. */
  fun resume() {
    background = false
    startIfUsedBefore()
  }

  /**
   * The network changed (PenNetworkPath's summary). The first summary only seeds. A new one drops the old network's
   * addresses and results and, unless the app is in the background, browses the new network when a window runs or
   * the phone browsed before.
   */
  fun networkChanged(summary: String) {
    if (stopped) return
    val previous = pathSummary
    pathSummary = summary
    if (previous == null || previous == summary) return
    val wasBrowsing = browsing
    endBrowse()
    addressByNode.clear()
    advertised.clear()
    lastResult.clear()
    pendingEvents.clear()
    if (!paused && !background && (wasBrowsing || platform.usedBefore())) openWindow()
  }

  fun stop() {
    stopped = true
    endBrowse()
    outstanding?.release?.invoke()
    outstanding = null
    addressByNode.clear()
    advertised.clear()
    lastResult.clear()
    pendingEvents.clear()
    onCandidate = null
  }

  /** The node's discovered direct address, or "" when none is known. */
  fun candidates(nodeId: String): String = addressByNode[nodeId] ?: ""

  /** What discovery knows of one node (Snapshot.status). */
  fun status(nodeId: String): Map<String, Any> = snapshot().status(nodeId)

  /** A copy other threads may read without waiting for the discovery thread. */
  fun snapshot() = Snapshot(HashMap(addressByNode), HashSet(advertised), HashMap(lastResult), browsing, browseStarted)

  class Snapshot(
    private val addresses: Map<String, String>,
    private val advertised: Set<String>,
    private val results: Map<String, String>,
    private val browsing: Boolean,
    private val browseStarted: Boolean,
  ) {
    companion object {
      val EMPTY = Snapshot(emptyMap(), emptySet(), emptyMap(), browsing = false, browseStarted = false)
    }

    fun candidates(nodeId: String): String = addresses[nodeId] ?: ""

    /** What discovery knows of one node, for the Direct connection view (the shape of iOS's status). */
    fun status(nodeId: String): Map<String, Any> = mapOf(
      // NsdManager needs no runtime permission: a browse that started had access.
      "permission" to if (browseStarted) "granted" else "unknown",
      "browsing" to browsing,
      "advertised" to advertised.contains(nodeId),
      "resolved" to addresses.containsKey(nodeId),
      "lastResult" to (results[nodeId] ?: ""),
    )
  }

  fun browseStarted(id: Long) {
    if (id == browseId && browsing) browseStarted = true
  }

  fun browseFailed(id: Long) {
    if (id != browseId || !browsing) return
    // The next start() tries again with a new browse.
    browsing = false
    windowEnd?.invoke()
    windowEnd = null
  }

  fun serviceFound(id: Long, service: S) {
    if (stopped || id != browseId || !browsing) return
    val name = platform.serviceName(service)
    if (name.isEmpty() || resolving?.name == name) return
    if (!addressByNode.containsKey(name) && addressByNode.size >= MAX_NODES) return
    if (resolving == null && outstanding == null) {
      resolve(name, service)
    } else if (queue.containsKey(name) || queue.size < MAX_QUEUED) {
      // The latest sighting of a service replaces the one already waiting, keeping its turn.
      queue[name] = service
    }
  }

  fun serviceLost(id: Long, name: String) {
    if (id != browseId || !browsing) return
    addressByNode.remove(name)
    advertised.remove(name)
    queue.remove(name)
    val current = resolving
    if (current != null && current.name == name) {
      abandon(current)
      resolveNext()
    }
  }

  fun resolved(token: Long, resolution: Resolution) {
    if (releaseOutstanding(token)) return
    val current = resolving
    if (current == null || current.token != token) return
    finish(current)
    val node = resolution.node
    if (node == null) {
      // Not (or no longer) a Pen node with a direct listener.
      addressByNode.remove(current.name)
      advertised.remove(current.name)
    } else {
      if (advertised.size < MAX_NODES || advertised.contains(node)) advertised.add(node)
      val address = resolution.address
      if (address == null) setResult(node, "unusable") else recordAddress(node, address)
    }
    resolveNext()
  }

  fun resolveFailed(token: Long) {
    if (releaseOutstanding(token)) return
    val current = resolving
    if (current == null || current.token != token) return
    finish(current)
    setResult(current.name, "timeout")
    resolveNext()
  }

  private fun openWindow() {
    if (stopped) return
    windowEnd?.invoke()
    windowEnd = platform.schedule(BROWSE_WINDOW_MS) {
      windowEnd = null
      endBrowse()
    }
    if (browsing) return
    platform.markUsed()
    browseId += 1
    browsing = true
    if (!platform.startBrowse(browseId)) browseFailed(browseId)
  }

  // Ends the browse window and the resolution in flight; keeps resolved addresses.
  private fun endBrowse() {
    windowEnd?.invoke()
    windowEnd = null
    queue.clear()
    resolving?.let { abandon(it) }
    if (browsing) {
      browsing = false
      // Late callbacks of the old browse carry its id and are ignored.
      browseId += 1
      platform.stopBrowse()
    }
  }

  private fun resolve(name: String, service: S) {
    val token = ++nextToken
    val cancel = platform.resolve(service, token)
    val timeout = platform.schedule(RESOLVE_TIMEOUT_MS) {
      val current = resolving
      if (current != null && current.token == token) {
        abandon(current)
        setResult(name, "timeout")
        resolveNext()
      }
    }
    // resolve() may already have answered through a callback posted to this thread: that runs after this returns.
    resolving = Resolving(name, token, cancel, timeout)
  }

  private fun finish(current: Resolving) {
    if (resolving === current) resolving = null
    current.timeout()
  }

  // Ends a resolution before its answer: cancelled where the platform can, else kept as outstanding until it answers.
  private fun abandon(current: Resolving) {
    finish(current)
    if (platform.canCancelResolve) {
      current.cancel()
      return
    }
    outstanding?.release?.invoke()
    val token = current.token
    val release = platform.schedule(STALLED_RESOLVE_MS - RESOLVE_TIMEOUT_MS) {
      if (outstanding?.token == token) {
        outstanding = null
        resolveNext()
      }
    }
    outstanding = Outstanding(token, release)
  }

  // The outstanding resolution answered: its result belongs to a resolution already given up on.
  private fun releaseOutstanding(token: Long): Boolean {
    val current = outstanding
    if (current == null || current.token != token) return false
    outstanding = null
    current.release()
    resolveNext()
    return true
  }

  private fun resolveNext() {
    if (stopped || resolving != null || outstanding != null || !browsing) return
    val iterator = queue.entries.iterator()
    if (!iterator.hasNext()) return
    val (name, service) = iterator.next()
    iterator.remove()
    resolve(name, service)
  }

  private fun setResult(node: String, result: String) {
    if (lastResult.containsKey(node) || lastResult.size < MAX_NODES) lastResult[node] = result
  }

  // Keeps a node's resolved address; a new one sends one debounced onCandidate for the node.
  private fun recordAddress(node: String, address: String) {
    setResult(node, "resolved")
    if (addressByNode[node] == address) return
    if (!addressByNode.containsKey(node) && addressByNode.size >= MAX_NODES) return
    addressByNode[node] = address
    if (!pendingEvents.add(node)) return
    platform.schedule(CANDIDATE_DEBOUNCE_MS) {
      if (pendingEvents.remove(node) && addressByNode.containsKey(node)) onCandidate?.invoke(node)
    }
  }
}
