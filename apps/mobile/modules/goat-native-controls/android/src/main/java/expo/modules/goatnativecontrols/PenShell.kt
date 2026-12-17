package expo.modules.goatnativecontrols

import android.content.Context
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit

/**
 * The phone's network signals for Pen direct paths, once per process and without Go (mobile Pen L1-E): LAN discovery
 * (PenLanDiscovery), the network path (PenNetworkPath), whether an interface holds a Tailscale address (PenTailnet), the
 * background marks (BackgroundQuiesce) and the record of Go use (PenGoUse). GoatPenShellModule exposes them to JS;
 * GoatPen (the Go-linked module) reads the same discovery for its own dials and forwards the events under its legacy
 * names, so there is one browser, one path monitor and one mark scheduler per process. Module teardown removes that
 * module's listeners and never stops these. The iOS twin is ios/PenShell.swift.
 */
object PenShell {
  data class Path(val summary: String, val satisfied: Boolean)

  val pathEvents = PenShellListeners<Path>()
  val lanEvents = PenShellListeners<String>()
  val quiesceEvents = PenShellListeners<Long>()

  private val lock = Any()
  @Volatile private var lan: PenLanDiscovery? = null
  @Volatile private var path: PenNetworkPath? = null
  // Startup (SharedPreferences, NsdManager, ConnectivityManager registration) runs here, off the thread that creates
  // the modules during app start.
  private val lifecycle = Executors.newSingleThreadExecutor { runnable -> Thread(runnable, "goat-pen-shell").apply { isDaemon = true } }
  private val marks = Executors.newSingleThreadScheduledExecutor { runnable -> Thread(runnable, "goat-pen-marks").apply { isDaemon = true } }
  // React Native pauses JS timers when the host pauses, so the JS background releases (10 s peer release, 30 s direct
  // socket close) cannot fire while the app is in the background: these native marks run them.
  private val quiesce = BackgroundQuiesce(
    schedule = { delay, work ->
      val future = marks.schedule({ work() }, delay, TimeUnit.MILLISECONDS)
      val cancel: () -> Unit = { future.cancel(false) }
      cancel
    },
    emit = { elapsed -> quiesceEvents.emit(elapsed) },
  )

  /** Starts LAN discovery (when an earlier launch browsed) and the path monitor, the first time any module asks. */
  fun start(context: Context) {
    val app = context.applicationContext
    val (discovery, monitor) = synchronized(lock) {
      if (lan != null) return
      // A new direct address for a node: JS runs that machine's upgrade probe (debounced in LanDiscoveryCore).
      val created = PenLanDiscovery(app) { nodeId -> lanEvents.emit(nodeId) } to PenNetworkPath(app)
      lan = created.first
      path = created.second
      created
    }
    lifecycle.execute {
      discovery.startIfUsedBefore()
      // Part 8 TS-4: VPN and Tailscale changes for the direct-versus-relay re-race (JS debounces and bounds it). LAN
      // discovery drops the old network's addresses and browses the new one.
      monitor.start { summary, satisfied ->
        discovery.networkChanged(summary)
        pathEvents.emit(Path(summary, satisfied))
      }
    }
  }

  /** Host pause: the marks start; mDNS browsing keeps the Wi-Fi radio busy with multicast, so never in the background. */
  fun background() {
    quiesce.background()
    lan?.pause()
  }

  /** Host resume: the marks are cancelled and a bounded browse window opens again. */
  fun foreground() {
    quiesce.foreground()
    lan?.resume()
  }

  /** LAN discovery's live candidates for a node, newline separated; the first call starts discovery. */
  fun lanCandidates(nodeId: String): String {
    val discovery = lan ?: return ""
    discovery.start()
    return discovery.candidates(nodeId)
  }

  /** What LAN discovery knows of one node (browse, resolution) for the Direct connection view. */
  fun lanStatus(nodeId: String): Map<String, Any> = lan?.status(nodeId) ?: emptyMap()

  /** The latest path summary, or null before the first path. */
  fun pathSummary(): String? = path?.current()

  fun localTailnet(): Boolean = PenTailnet.localTailnet()
}
