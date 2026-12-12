package expo.modules.goatpen

import java.util.concurrent.Executor
import java.util.concurrent.Executors

/**
 * Something native that holds files that must be closed whenever the app leaves the foreground (PRD Part 12 P12-15):
 * the Rust conversation cache's SQLite connections. Android does not kill a cached process for a held lock the way iOS
 * does (0xdead10cc), but the app follows the same lifecycle on both platforms, so one cache contract holds everywhere.
 *
 * [NativeSuspension] calls every method on its own single lifecycle thread, in the order the lifecycle happened, never on
 * the main thread. Each call may block for its bounded work (the cache's drain: 20 ms plus the close).
 */
interface SuspensionParticipant {
  /** The app stopped being the resumed one (ProcessLifecycleOwner ON_PAUSE): refuse optional work. */
  fun willResignActive()

  /** The app went to the background (ON_STOP): finish or cancel admitted work and close every file handle. */
  fun didEnterBackground()

  /** The app is coming back (ON_START). */
  fun willEnterForeground()

  /** The app is resumed again (ON_RESUME). */
  fun didBecomeActive()

  /** No open file handle and no lock. */
  val isQuiescent: Boolean
}

/** Where the app is in its lifecycle, as the hooks last reported it. */
enum class AppLifecycleState { ACTIVE, INACTIVE, BACKGROUND }

/**
 * Drives every [SuspensionParticipant] from the app lifecycle: GoatPenModule feeds it ProcessLifecycleOwner's
 * ON_START, ON_RESUME, ON_PAUSE and ON_STOP from the main thread, and the calls run on one lifecycle thread. With no
 * participant, which is every build where mobile.conversationCache is "off", the hooks only record the state.
 *
 * A process starts in [AppLifecycleState.BACKGROUND] (it may be started for a push or a job) until ON_START arrives;
 * a participant that registers is first brought to the current state, so a cache never opens in the background.
 * iOS twin: goat-native-controls/ios/NativeSuspension.swift (which also holds the background task that covers the close).
 */
class NativeSuspension(
  private val executor: Executor = Executors.newSingleThreadExecutor { work ->
    Thread(work, "goat-native-suspension").apply { isDaemon = true }
  },
) {
  private val lock = Any()
  private val participants = ArrayList<SuspensionParticipant>()
  private var state = AppLifecycleState.BACKGROUND

  val currentState: AppLifecycleState get() = synchronized(lock) { state }

  val participantCount: Int get() = synchronized(lock) { participants.size }

  /** Adds [participant] and brings it to the current state on the lifecycle thread. False when already registered. */
  fun register(participant: SuspensionParticipant): Boolean {
    val current = synchronized(lock) {
      if (participants.any { it === participant }) return false
      participants.add(participant)
      state
    }
    executor.execute {
      when (current) {
        AppLifecycleState.ACTIVE -> Unit
        AppLifecycleState.INACTIVE -> participant.willResignActive()
        AppLifecycleState.BACKGROUND -> participant.didEnterBackground()
      }
    }
    return true
  }

  /** Stops calling [participant]. A call already queued for it still runs. */
  fun unregister(participant: SuspensionParticipant): Boolean =
    synchronized(lock) { participants.removeAll { it === participant } }

  /** Runs on the lifecycle thread after the calls queued before it (tests wait on it). */
  fun afterQueuedCalls(work: () -> Unit) = executor.execute(work)

  private fun dispatch(next: (AppLifecycleState) -> AppLifecycleState, call: (SuspensionParticipant) -> Unit) {
    val current = synchronized(lock) {
      state = next(state)
      participants.toList()
    }
    if (current.isEmpty()) return
    executor.execute { current.forEach(call) }
  }

  /** ON_PAUSE. */
  fun willResignActive() =
    dispatch({ if (it == AppLifecycleState.ACTIVE) AppLifecycleState.INACTIVE else it }) { it.willResignActive() }

  /** ON_STOP. */
  fun didEnterBackground() = dispatch({ AppLifecycleState.BACKGROUND }) { it.didEnterBackground() }

  /** ON_START. */
  fun willEnterForeground() = dispatch({ AppLifecycleState.INACTIVE }) { it.willEnterForeground() }

  /** ON_RESUME. */
  fun didBecomeActive() = dispatch({ AppLifecycleState.ACTIVE }) { it.didBecomeActive() }

  companion object {
    @JvmStatic val shared = NativeSuspension()
  }
}
