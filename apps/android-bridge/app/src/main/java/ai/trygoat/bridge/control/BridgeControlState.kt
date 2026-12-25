package ai.trygoat.bridge.control

import android.content.SharedPreferences
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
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
class BridgeControlState(private val store: ControlStore) {
    fun interface Listener {
        fun onChanged(before: ControlSnapshot, after: ControlSnapshot, origin: Origin)
    }

    private val listeners = CopyOnWriteArrayList<Listener>()
    private val touches = CopyOnWriteArrayList<() -> Unit>()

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
        listeners.forEach { it.onChanged(before, after, origin) }
    }
}

