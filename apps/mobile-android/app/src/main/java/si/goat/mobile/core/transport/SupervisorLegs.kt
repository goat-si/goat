package si.goat.mobile.core.transport

import java.util.concurrent.ConcurrentHashMap

/** One dial the supervisor asked for. [socketId] is the Pen socket that carries it, once there is one. */
internal data class SupervisorLeg(
    val id: String,
    val socketId: String? = null,
    /** Dialled beside an open socket. */
    val isSecond: Boolean,
    /** The supervisor handed it out in place of a dial it withdrew. Another request would replace it again. */
    val isReserved: Boolean = false,
    /** The app dialled again by itself in its place, which the supervisor cannot withdraw. */
    val isOwnDial: Boolean = false,
    val isWithdrawn: Boolean = false,
)

/**
 * Which Pen socket carries which dial of the supervisor. The two have different ids, and the supervisor withdraws a dial by its own.
 *
 * Nothing here takes a dial lock: whoever hands out the actions of the supervisor can hold the lock of another computer. A withdrawn
 * dial is marked at once, and [onWithdrawn] ends it under the lock of its own computer.
 */
internal class SupervisorLegs(
    private val socketInUse: (String) -> String?,
    private val onWithdrawn: (environmentId: String, leg: String, next: String?) -> Unit,
) {
    private val dials = ConcurrentHashMap<String, SupervisorLeg>()
    /** Dials that wait for the lock of their computer. */
    private val waiting = ConcurrentHashMap<String, String>()

    operator fun get(environmentId: String): SupervisorLeg? = dials[environmentId]

    fun await(environmentId: String, leg: String) { waiting[environmentId] = leg }
    /** False when the supervisor withdrew [leg] while it waited. */
    fun claim(environmentId: String, leg: String): Boolean = waiting.remove(environmentId, leg)

    /** The next Pen socket of [environmentId] carries [leg]. */
    fun expect(environmentId: String, leg: String, isSecond: Boolean, isReserved: Boolean = false) {
        dials[environmentId] = SupervisorLeg(leg, isSecond = isSecond, isReserved = isReserved)
    }

    fun isReserved(environmentId: String): Boolean = dials[environmentId]?.let { it.isReserved && it.socketId == null } == true

    fun bind(environmentId: String, socketId: String) {
        dials.computeIfPresent(environmentId) { _, leg ->
            when {
                leg.socketId == null -> leg.copy(socketId = socketId)
                leg.isSecond -> leg.copy(socketId = socketId, isOwnDial = true, isWithdrawn = false)
                else -> null
            }
        }
    }

    /** The supervisor can still withdraw a second dial of [environmentId]. */
    fun isSecondOut(environmentId: String): Boolean =
        waiting.containsKey(environmentId) || dials[environmentId]?.let { it.isSecond && !it.isOwnDial } == true

    fun release(environmentId: String): SupervisorLeg? = dials.remove(environmentId)

    /** The older socket is gone, so the second dial is the only one now. Whatever withdrew it in favour of the older one no longer holds. */
    fun onOlderLost(environmentId: String) {
        dials.computeIfPresent(environmentId) { _, leg -> if (leg.isSecond) leg.copy(isSecond = false, isWithdrawn = false) else leg }
    }

    /** Takes out the withdrawn [leg] and returns the Pen socket that carried it. */
    fun finish(environmentId: String, leg: String): String? {
        val withdrawn = dials[environmentId]?.takeIf { it.id == leg && it.isWithdrawn } ?: return null
        return withdrawn.socketId.takeIf { dials.remove(environmentId, withdrawn) }
    }

    /** Ends the dials that [actions] withdraw, each together with the dial that takes its place. Returns the other actions. */
    fun settle(actions: List<SupervisorAction>, isExempt: (SupervisorAction.CloseSocket) -> Boolean = { false }): List<SupervisorAction> {
        val rest = actions.toMutableList()
        for (close in actions.filterIsInstance<SupervisorAction.CloseSocket>()) {
            val id = close.environmentId
            if (isExempt(close) || socketInUse(id) == close.socketId || !withdraw(id, close.socketId)) continue
            rest.remove(close)
            val next = rest.firstOrNull { it is SupervisorAction.DialSocket && it.environmentId == id } as? SupervisorAction.DialSocket
            if (next != null) {
                rest.remove(next)
                await(id, next.socketId)
            }
            onWithdrawn(id, close.socketId, next?.socketId)
        }
        return rest
    }

    private fun withdraw(environmentId: String, leg: String): Boolean {
        if (waiting.remove(environmentId, leg)) return true
        var isMarked = false
        dials.computeIfPresent(environmentId) { _, dial ->
            isMarked = dial.id == leg && !dial.isOwnDial && !dial.isWithdrawn
            if (isMarked) dial.copy(isWithdrawn = true) else dial
        }
        return isMarked
    }
}
