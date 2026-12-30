package si.goat.mobile.core.transport

import java.util.concurrent.ConcurrentHashMap

internal data class SupervisorLeg(
    val id: String,
    val socketId: String? = null,
    val isSecond: Boolean,
    /** Handed out in place of a withdrawn dial. Another request would replace it again. */
    val isReserved: Boolean = false,
    val isOwnDial: Boolean = false,
    val withdrawnFor: SupervisorEvictionKind? = null,
    val isRefused: Boolean = false,
) {
    val isWithdrawn: Boolean get() = withdrawnFor != null
}

/**
 * Which Pen socket carries which dial of the supervisor. Takes no dial lock, because its callers can hold the one of another computer:
 * a withdrawn dial is marked at once, and [onWithdrawn] ends it under the lock of its own computer.
 */
internal class SupervisorLegs(
    private val socketInUse: (String) -> String?,
    private val onWithdrawn: (environmentId: String, leg: String, next: String?) -> Unit,
) {
    private val dials = ConcurrentHashMap<String, SupervisorLeg>()
    private val waiting = ConcurrentHashMap<String, String>()

    operator fun get(environmentId: String): SupervisorLeg? = dials[environmentId]

    fun await(environmentId: String, leg: String) { waiting[environmentId] = leg }
    fun claim(environmentId: String, leg: String): Boolean = waiting.remove(environmentId, leg)

    fun expect(environmentId: String, leg: String, isSecond: Boolean, isReserved: Boolean = false) {
        dials[environmentId] = SupervisorLeg(leg, isSecond = isSecond, isReserved = isReserved)
    }

    fun adopt(environmentId: String, leg: String, socketId: String, isSecond: Boolean) {
        dials[environmentId] = SupervisorLeg(leg, socketId, isSecond)
    }

    fun isReserved(environmentId: String): Boolean = dials[environmentId]?.let { it.isReserved && it.socketId == null } == true

    fun bind(environmentId: String, socketId: String) {
        dials.computeIfPresent(environmentId) { _, leg ->
            when {
                leg.socketId == null -> leg.copy(socketId = socketId)
                leg.isSecond -> leg.copy(socketId = socketId, isOwnDial = true, withdrawnFor = null)
                else -> null
            }
        }
    }

    fun isSecondOut(environmentId: String): Boolean =
        waiting.containsKey(environmentId) || dials[environmentId]?.let { it.isSecond && !it.isOwnDial } == true

    fun release(environmentId: String): SupervisorLeg? = dials.remove(environmentId)

    fun refuse(environmentId: String) { dials.computeIfPresent(environmentId) { _, leg -> leg.copy(isRefused = true) } }

    fun onOlderLost(environmentId: String) {
        dials.computeIfPresent(environmentId) { _, leg ->
            val isWanted = leg.withdrawnFor == SupervisorEvictionKind.RACE_LOST && !leg.isRefused
            leg.copy(isSecond = false, withdrawnFor = leg.withdrawnFor.takeUnless { isWanted })
        }
    }

    fun finish(environmentId: String, leg: String): SupervisorLeg? =
        dials[environmentId]?.takeIf { it.id == leg && it.isWithdrawn && dials.remove(environmentId, it) }

    fun settle(actions: List<SupervisorAction>, isExempt: (SupervisorAction.CloseSocket) -> Boolean = { false }): List<SupervisorAction> {
        val rest = actions.toMutableList()
        for (close in actions.filterIsInstance<SupervisorAction.CloseSocket>()) {
            val id = close.environmentId
            // For any other reason, such as the background, a dial goes on.
            if (close.reason != SupervisorEvictionKind.RACE_LOST && close.reason != SupervisorEvictionKind.REPLACED) continue
            if (isExempt(close) || socketInUse(id) == close.socketId || !withdraw(id, close)) continue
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

    private fun withdraw(environmentId: String, close: SupervisorAction.CloseSocket): Boolean {
        if (waiting.remove(environmentId, close.socketId)) return true
        var isMarked = false
        dials.computeIfPresent(environmentId) { _, dial ->
            isMarked = dial.id == close.socketId && !dial.isOwnDial && !dial.isWithdrawn
            if (isMarked) dial.copy(withdrawnFor = close.reason) else dial
        }
        return isMarked
    }
}
