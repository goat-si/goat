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
 * a participant that registers is brought to the current state before [register] returns, so a cache never opens in
 * the background. A participant call that throws is reported and skipped: it never stops the lifecycle thread.
 * iOS twin: goat-native-controls/ios/NativeSuspension.swift (which also holds the background task that covers the close).
 */
class NativeSuspension(
  private val executor: Executor = Executors.newSingleThreadExecutor { work ->
    Thread(work, "goat-native-suspension").apply { isDaemon = true }
  },
  private val report: (String, Throwable) -> Unit = { what, error ->
    System.err.println("NativeSuspension: $what failed: $error")
  },
) {
  private val lock = Any()
  private val participants = ArrayList<SuspensionParticipant>()
  private var state = AppLifecycleState.BACKGROUND

  val currentState: AppLifecycleState get() = synchronized(lock) { state }

  val participantCount: Int get() = synchronized(lock) { participants.size }

  /**
   * Adds [participant] and brings it to the current state at once, on the caller's thread and under the registry lock,
   * so it never runs work in a state it has not been told about. Register a participant before it opens anything: that
   * catch-up call must not block, and it must not call back into NativeSuspension. False when already registered.
   */
  fun register(participant: SuspensionParticipant): Boolean = synchronized(lock) {
    if (participants.any { it === participant }) return@synchronized false
    val caughtUp = when (state) {
      AppLifecycleState.ACTIVE -> true
      AppLifecycleState.INACTIVE -> guarded("willResignActive") { participant.willResignActive() }
      AppLifecycleState.BACKGROUND -> guarded("didEnterBackground") { participant.didEnterBackground() }
    }
    // A participant that could not be told the current state is not driven at all: it might act on the wrong one.
    if (!caughtUp) return@synchronized false
    participants.add(participant)
    true
  }

  /** Stops calling [participant]. A call already queued for it still runs. */
  fun unregister(participant: SuspensionParticipant): Boolean =
    synchronized(lock) { participants.removeAll { it === participant } }

  /** Runs on the lifecycle thread after the calls queued before it (tests wait on it). */
  fun afterQueuedCalls(work: () -> Unit) = executor.execute(work)

  /** Runs [call]; false (and reported) when it throws. */
  private fun guarded(what: String, call: () -> Unit): Boolean =
    try {
      call()
      true
    } catch (error: Throwable) {
      report(what, error)
      false
    }

  private fun dispatch(
    what: String,
    next: (AppLifecycleState) -> AppLifecycleState,
    call: (SuspensionParticipant) -> Unit,
  ) {
    val current = synchronized(lock) {
      state = next(state)
      participants.toList()
    }
    if (current.isEmpty()) return
    executor.execute { current.forEach { participant -> guarded(what) { call(participant) } } }
  }

  /** ON_PAUSE. */
  fun willResignActive() =
    dispatch("willResignActive", { if (it == AppLifecycleState.ACTIVE) AppLifecycleState.INACTIVE else it }) {
      it.willResignActive()
    }

  /** ON_STOP. */
  fun didEnterBackground() = dispatch("didEnterBackground", { AppLifecycleState.BACKGROUND }) { it.didEnterBackground() }

  /** ON_START. */
  fun willEnterForeground() = dispatch("willEnterForeground", { AppLifecycleState.INACTIVE }) { it.willEnterForeground() }

  /** ON_RESUME. */
  fun didBecomeActive() = dispatch("didBecomeActive", { AppLifecycleState.ACTIVE }) { it.didBecomeActive() }

  companion object {
    @JvmStatic val shared = NativeSuspension()
  }
}
