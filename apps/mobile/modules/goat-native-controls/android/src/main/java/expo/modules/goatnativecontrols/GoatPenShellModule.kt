package expo.modules.goatnativecontrols

import expo.modules.kotlin.modules.Module
import expo.modules.kotlin.modules.ModuleDefinition
import java.util.concurrent.Executors
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel

/**
 * GoatPenShell: the Go-free network signals the machine socket path uses (mobile Pen L1-E), from PenShell. Its event
 * names are its own (GoatPen keeps its legacy ones for older JS). Calls that can wait run on this module's own
 * executor, never on Expo's shared module queue. The iOS twin is ios/GoatPenShellModule.swift.
 */
class GoatPenShellModule : Module() {
  private val dispatcher =
    Executors.newSingleThreadExecutor { work -> Thread(work, "GoatPenShell").apply { isDaemon = true } }.asCoroutineDispatcher()
  private val shellScope = CoroutineScope(SupervisorJob() + dispatcher)
  private val lock = Any()
  private var tokens: Triple<Int, Int, Int>? = null
  // A shell event already handed to this module's listener (PenShellListeners copies the listeners before it calls
  // them) may arrive after OnDestroy removed it: a destroyed module emits nothing.
  @Volatile private var destroyed = false

  private fun emit(name: String, payload: Map<String, Any>) {
    if (!destroyed) sendEvent(name, payload)
  }

  override fun definition() = ModuleDefinition {
    Name("GoatPenShell")
    Events("onPenShellNetworkPath", "onPenShellLanCandidate", "onPenShellBackgroundQuiesce")

    OnCreate {
      appContext.reactContext?.let { PenShell.start(it) }
      val path = PenShell.pathEvents.add { event ->
        emit("onPenShellNetworkPath", mapOf("summary" to event.summary, "satisfied" to event.satisfied))
      }
      val lan = PenShell.lanEvents.add { nodeId -> emit("onPenShellLanCandidate", mapOf("nodeId" to nodeId)) }
      val quiesce = PenShell.quiesceEvents.add { elapsed -> emit("onPenShellBackgroundQuiesce", mapOf("elapsedMs" to elapsed)) }
      synchronized(lock) { tokens = Triple(path, lan, quiesce) }
    }
    // Host pause and resume: the same moments React Native's AppState turns "background" and "active" on Android.
    OnActivityEntersBackground { PenShell.background() }
    OnActivityEntersForeground { PenShell.foreground() }
    OnDestroy {
      destroyed = true
      synchronized(lock) { tokens.also { tokens = null } }?.let { (path, lan, quiesce) ->
        PenShell.pathEvents.remove(path)
        PenShell.lanEvents.remove(lan)
        PenShell.quiesceEvents.remove(quiesce)
      }
      shellScope.cancel()
      // Ends the executor's thread; a queued call is dropped with the cancelled scope.
      dispatcher.close()
    }

    Function("lanCandidates") { nodeId: String -> PenShell.lanCandidates(nodeId) }
    AsyncFunction("lanDiscoveryStatus") { nodeId: String -> PenShell.lanStatus(nodeId) }.runOnQueue(shellScope)
    AsyncFunction("networkPathSummary") { PenShell.pathSummary() }.runOnQueue(shellScope)
    AsyncFunction("localTailnet") { PenShell.localTailnet() }.runOnQueue(shellScope)
    Function("goTransportUsed") { PenGoUse.shared.transportUsed }
    Function("goNativeEntries") { PenGoUse.shared.entries }
    // A pairing dial's identity-bound direct addresses and relays from the Rust store (mobile Pen L3-A); read only.
    AsyncFunction("cachedNodeHints") { nodeId: String, noisePub: String ->
      PenDirectHintOwnership.shared.cachedHints(nodeId, noisePub)
    }.runOnQueue(shellScope)
  }
}
