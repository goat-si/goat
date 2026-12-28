package ai.trygoat.bridge.control

import android.content.SharedPreferences
import android.os.SystemClock
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import java.util.concurrent.CopyOnWriteArrayList

enum class Origin { HOST, PERSON }

enum class PausedBy { NOBODY, HOST, PERSON }

/**
 * [generation] grows with every change, so work that started before a pause can see that it is out of date. [pauseEpoch] grows
 * each time control is taken away and never when it is given back, so a touch that is under way ends with the pause it met, also
 * when the person resumes right after.
 */
data class ControlSnapshot(val pausedBy: PausedBy, val revoked: Boolean, val generation: Long, val pauseEpoch: Long = 0) {
    val paused: Boolean get() = pausedBy != PausedBy.NOBODY
}

/** Tells a touch that is under way when the control it was made with ends. */
interface TouchFence {
    val isLost: Boolean

    /** Runs [action] when control ends, before anything else hears of it, until the result is closed. Check [isLost] afterwards. */
    fun onLost(action: () -> Unit): AutoCloseable
}

interface ControlStore {
    fun load(): Pair<PausedBy, Boolean>
    fun save(pausedBy: PausedBy, revoked: Boolean)
}

class PreferencesControlStore(private val preferences: SharedPreferences) : ControlStore {
    override fun load(): Pair<PausedBy, Boolean> {
        val stored = preferences.getString("pausedBy", null) ?: return PausedBy.NOBODY to preferences.getBoolean("revoked", false)
        // An unreadable value counts as paused by the person: the safe side.
        val pausedBy = PausedBy.entries.firstOrNull { it.name == stored } ?: PausedBy.PERSON
        return pausedBy to preferences.getBoolean("revoked", false)
    }

    override fun save(pausedBy: PausedBy, revoked: Boolean) {
        preferences.edit().putString("pausedBy", pausedBy.name).putBoolean("revoked", revoked).commit()
    }
}

/**
 * Whether a host may use this phone. Reading is lock free and a change is visible before [pause] or [revoke] returns, so the
 * Pause button never waits for another app. Every operation reads the state again directly before it acts or answers.
 */
class BridgeControlState(private val store: ControlStore, nowMs: () -> Long = SystemClock::elapsedRealtime) {
    fun interface Listener {
        fun onChanged(before: ControlSnapshot, after: ControlSnapshot, origin: Origin)
    }

    private val listeners = CopyOnWriteArrayList<Listener>()
    private val touches = CopyOnWriteArrayList<() -> Unit>()

    val use = RemoteUse(nowMs)

    @Volatile
    private var current: ControlSnapshot = store.load().let { ControlSnapshot(it.first, it.second, 0) }

    fun snapshot(): ControlSnapshot = current

    fun addListener(listener: Listener) {
        listeners += listener
    }

    fun removeListener(listener: Listener) {
        listeners -= listener
    }

    fun pause(origin: Origin) = change(origin) {
        val by = if (origin == Origin.PERSON || it.pausedBy == PausedBy.PERSON) PausedBy.PERSON else PausedBy.HOST
        it.copy(pausedBy = by)
    }

    /** False when a host tries to lift a pause the person made on the phone. */
    fun resume(origin: Origin): Boolean {
        change(origin) {
            if (origin == Origin.HOST && it.pausedBy == PausedBy.PERSON) it else it.copy(pausedBy = PausedBy.NOBODY)
        }
        return !current.paused
    }

    fun revoke(origin: Origin) = change(origin) { it.copy(revoked = true) }

    /** The person confirmed a new pairing on the phone. A pause they made stays. */
    fun allowAfterPairing() = change(Origin.PERSON) { it.copy(revoked = false) }

    /** Throws unless control is allowed and nothing changed since [generation]. Returns the generation to hold on to. */
    fun requireActive(generation: Long? = null): Long = requireActive(current, generation)

    /** Like [requireActive], and holds the touch that follows to the control it was checked with. */
    fun touchFence(generation: Long): TouchFence {
        val now = current
        requireActive(now, generation)
        return object : TouchFence {
            override val isLost: Boolean get() = current.pauseEpoch != now.pauseEpoch

            override fun onLost(action: () -> Unit): AutoCloseable {
                touches += action
                return AutoCloseable { touches -= action }
            }
        }
    }

    private fun requireActive(now: ControlSnapshot, generation: Long?): Long {
        if (now.revoked) throw BridgeException(ErrorCode.REVOKED, "Access to this phone was revoked.")
        if (now.paused || (generation != null && generation != now.generation)) {
            throw BridgeException(ErrorCode.PAUSED, "Control of this phone is paused.")
        }
        return now.generation
    }

    private fun change(origin: Origin, edit: (ControlSnapshot) -> ControlSnapshot) {
        val before: ControlSnapshot
        val after: ControlSnapshot
        synchronized(this) {
            before = current
            val edited = edit(before)
            if (edited == before) return
            val lost = (edited.paused && !before.paused) || (edited.revoked && !before.revoked)
            after = edited.copy(
                generation = before.generation + 1,
                pauseEpoch = before.pauseEpoch + if (lost) 1 else 0,
            )
            current = after
            // A finger that is down comes first. Saving the pause takes a moment.
            if (lost) touches.forEach { runCatching(it) }
            store.save(after.pausedBy, after.revoked)
        }
        if (origin == Origin.PERSON) {
            use.personActs()
            if (after.paused) use.cancelReturn()
        }
        listeners.forEach { it.onChanged(before, after, origin) }
    }
}

/**
 * Knows whether a host left this phone alone after it used the screen. The countdown starts when an operation of the host ends, runs
 * only after the host touched something, and ends with any sign of the person: from then on the screen is theirs. While a return to the
 * home screen runs, no operation starts. Pausing never waits for any of this. Times are those of a clock that also counts sleep.
 */
class RemoteUse(private val nowMs: () -> Long) {
    class HomeReturn {
        @Volatile
        var isCancelled = false
            internal set

        /** The home key is on its way. From here on a touch no longer ends the return, because the screen changes anyway. */
        internal var hasLeft = false
    }

    private val turn = MutableStateFlow(0L)

    /** Moves whenever [msUntilIdle] may have another answer. */
    val changes: StateFlow<Long> = turn

    private var running = 0
    private var isUsed = false
    private var finger: Finger? = null
    private var endedAtMs = 0L
    private var homeReturn: HomeReturn? = null

    /** Grows whenever the person or a lost connection ends the countdown. Read it before the checks that lead to [touches]. */
    @get:Synchronized
    var handovers = 0L
        private set

    /**
     * One gesture of the host. Android reports its finger like one of the person, once. A second finger in that time is one of the
     * person, and so is the only one when Android ended the gesture, which it does when a real finger comes down.
     */
    private class Finger(val fromMs: Long) {
        var untilMs = Long.MAX_VALUE
        var downs = 0
        var wasEnded = false
        val isJoined: Boolean get() = downs > 1 || (wasEnded && downs > 0)
    }

    /** Runs one operation of a host. Refuses it while the phone goes back to its home screen, so no touch lands on the way. */
    suspend fun <T> work(block: suspend () -> T): T {
        synchronized(this) {
            if (homeReturn != null) throw BridgeException(ErrorCode.BUSY, "The phone is going back to its home screen. Try again.")
            running++
        }
        try {
            return block()
        } finally {
            synchronized(this) {
                running--
                endedAtMs = nowMs()
            }
            turn.update { it + 1 }
        }
    }

    /**
     * The host is about to change what the screen shows. Counts only inside [work], because a pass that was left behind changes nothing,
     * and only when nobody ended the countdown after [since] was read from [handovers].
     */
    @Synchronized
    fun touches(since: Long) {
        if (running > 0 && handovers == since) isUsed = true
    }

    /**
     * Like [touches], for a finger of the host. [block] says whether the gesture ran to its end. A pause that ends it is no finger. The
     * use counts from the start only: whoever ends the countdown while the finger is down has the last word.
     */
    suspend fun gesture(fence: TouchFence, block: suspend () -> Boolean): Boolean {
        val mine = synchronized(this) {
            // A pause that came first lets no finger through, so there is nothing the host did.
            if (!fence.isLost) isUsed = true
            Finger(nowMs()).also { finger = it }
        }
        var isDone = false
        try {
            isDone = block()
            return isDone
        } finally {
            synchronized(this) {
                mine.untilMs = nowMs()
                mine.wasEnded = !isDone && !fence.isLost
                if (mine.isJoined) giveToPerson()
            }
        }
    }

    /** The person did something that only a person can do. */
    fun personActs() {
        synchronized(this, ::giveToPerson)
        turn.update { it + 1 }
    }

    /** Android reported a finger that came down at [atMs]. See [Finger] for the one of the host. */
    fun personTouched(atMs: Long) {
        synchronized(this) {
            val host = finger?.takeIf { atMs >= it.fromMs - CLOCK_SLACK_MS && atMs <= it.untilMs }
            if (host != null) {
                host.downs++
                if (!host.isJoined) return
            }
            giveToPerson()
        }
        turn.update { it + 1 }
    }

    private fun giveToPerson() {
        isUsed = false
        handovers++
        homeReturn?.takeUnless { it.hasLeft }?.isCancelled = true
    }

    /** There is no host any more, or no way to tell what the person does. */
    fun forget() {
        synchronized(this) {
            isUsed = false
            handovers++
        }
        turn.update { it + 1 }
    }

    /** How long until the phone counts as left alone, or null while it does not. */
    @Synchronized
    fun msUntilIdle(): Long? = if (!isUsed || running > 0 || homeReturn != null) null else maxOf(0, endedAtMs + IDLE_MS - nowMs())

    /** Null when the host or the person did something in the last moment. */
    @Synchronized
    fun beginReturn(): HomeReturn? {
        if (msUntilIdle() != 0L) return null
        isUsed = false
        return HomeReturn().also { homeReturn = it }
    }

    /** False when the person came first. Asked directly before the home key. */
    @Synchronized
    fun leave(begun: HomeReturn): Boolean {
        if (begun.isCancelled) return false
        begun.hasLeft = true
        return true
    }

    /** The person wants the screen now, also when the phone is on its way home. */
    @Synchronized
    fun cancelReturn() {
        homeReturn?.isCancelled = true
    }

    @Synchronized
    fun endReturn(ended: HomeReturn) {
        if (homeReturn === ended) homeReturn = null
    }

    companion object {
        const val IDLE_MS = 5 * 60_000L

        /** The time of a touch comes from another clock and is rounded. */
        private const val CLOCK_SLACK_MS = 5L
    }
}

