package si.goat.mobile.core.transport

import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime

/**
 * Keeps an open thread of a relayed machine alive across that machine's reboot. The hub gives up on the thread's
 * subscription after a few seconds and answers remote_unreachable; the phone then subscribes again from its cursor
 * after 1 s, 2 s, 4 s and then every 8 s, and at once when the machine is linked again. Twin of React Native's
 * packages/goat2-client/src/remoteThreadRecovery.ts, which goes up to 30 s. Any other error that ends the subscription of a thread is met the same way.
 */
internal class LiveRemoteThreadRecovery(private val rt: LiveGoatCoreClientRuntime) {
    private class Waiting(var attempts: Int = 0, var timer: Job? = null)

    private val lock = Any()
    private val waiting = HashMap<String, Waiting>()
    private val offlineMachines = HashSet<String>()

    /** Called after a frame was applied. */
    fun onFrame(environmentId: String, type: String, rawJson: String) {
        when (type) {
            "error" -> {
                val frame = parse(rawJson) ?: return
                val scopedId = threadOf(environmentId, frame.optString("subId")) ?: return
                when (frame.optString("code")) {
                    // The computer skipped one line and goes on. Only an inherited history that is too large ends it (ws/replay.rs).
                    PAYLOAD_TOO_LARGE -> if (INHERITED in frame.optString("message") && rt.withoutInherited.add(scopedId)) resume(scopedId)
                    OWNER_STREAM_LAGGED -> Unit
                    REMOTE_OUTDATED -> forget(scopedId) // Only an update of that computer helps.
                    else -> {
                        rt.frames.coverage.replayFailed(scopedId)
                        retryLater(scopedId)
                    }
                }
            }
            "thread_caught_up" -> if (hasWaiting()) {
                threadOf(environmentId, parse(rawJson)?.optString("subId").orEmpty())?.let(::forget)
            }
            "cards_reset" -> if (hasWaiting()) {
                val nodeId = parse(rawJson)?.optJSONObject("machine")?.optString("nodeId")?.trim().orEmpty()
                if (nodeId.isNotEmpty()) machinesBack(setOf(nodeId), onlyWaiting = true)
            }
        }
    }

    /** A machine the fleet list reports online after it was offline gets its open threads back at once. */
    fun onFleetUpdated() {
        val (online, offline) = rt.frames.fleetState.allMachines().filterNot { it.isLocalHub }.partition { it.isOnline }
        val onlineIds = online.mapTo(HashSet()) { it.nodeId }
        val back = synchronized(lock) {
            val returned = offlineMachines.filterTo(HashSet()) { it in onlineIds }
            offlineMachines -= returned
            offline.forEach { if (it.nodeId !in onlineIds) offlineMachines += it.nodeId }
            returned
        }
        if (back.isNotEmpty()) machinesBack(back, onlyWaiting = false)
    }

    private fun parse(rawJson: String): JSONObject? = runCatching { JSONObject(rawJson) }.getOrNull()

    private fun hasWaiting(): Boolean = synchronized(lock) { waiting.isNotEmpty() }

    private fun threadOf(environmentId: String, subId: String): String? =
        if (subId.isBlank()) null
        else rt.threadSubIdsByScopedId.entries.firstOrNull { it.value.first == environmentId && it.value.second == subId }?.key

    private fun machineOf(scopedId: String): String = HostScopedThreadId.parse(scopedId, "").environmentId

    private fun isOnScreen(scopedId: String): Boolean {
        val parsed = HostScopedThreadId.parse(scopedId, "")
        return (rt.threadFlows[scopedId]?.subscriptionCount?.value ?: 0) > 0 ||
            rt.activeThreadIdsByEnv[parsed.environmentId] == parsed.threadId
    }

    private fun machinesBack(nodeIds: Set<String>, onlyWaiting: Boolean) {
        val localNodes = rt.frames.localNodeIdToEnvironmentIdSnapshot()
        val ids = nodeIds + nodeIds.mapNotNull { LiveGoatCoreClientProjections.canonicalizeMachineNodeId(it, localNodes) }
        val candidates = synchronized(lock) { waiting.keys.toSet() } + if (onlyWaiting) emptySet() else rt.threadSubIdsByScopedId.keys
        candidates.filter { machineOf(it) in ids && !rt.isDirectlyConnected(machineOf(it)) }.forEach(::resume)
    }

    private fun retryLater(scopedId: String) {
        synchronized(lock) {
            val entry = waiting.getOrPut(scopedId) { Waiting() }
            entry.timer?.cancel()
            val pauseMs = (BASE_PAUSE_MS shl entry.attempts.coerceAtMost(MAX_SHIFT)).coerceAtMost(MAX_PAUSE_MS)
            entry.attempts += 1
            entry.timer = rt.scope.launch {
                delay(pauseMs)
                resume(scopedId)
            }
        }
    }

    private fun forget(scopedId: String) = synchronized(lock) { waiting.remove(scopedId)?.timer?.cancel() }

    private fun resume(scopedId: String) {
        val parsed = HostScopedThreadId.parse(scopedId, "")
        if (!isOnScreen(scopedId)) {
            // Dropping the dead subscription lets the thread subscribe afresh when it is opened again.
            forget(scopedId)
            rt.unsubscribeThread(parsed.environmentId, parsed.threadId)
            return
        }
        val hub = rt.resolveTransportAndMachine(parsed.environmentId).first
        if (hub == null || !rt.isDirectlyConnected(hub)) {
            forget(scopedId) // The hub's next connection replays the subscription.
            return
        }
        if (!rt.isConnected(parsed.environmentId)) {
            retryLater(scopedId)
            return
        }
        synchronized(lock) { waiting[scopedId]?.timer?.cancel() }
        GoatCoreLog.i("Subscribing again to a relayed thread env=${parsed.environmentId}")
        val snapshot = rt.threadFlows[scopedId]?.value
        rt.unsubscribeThread(parsed.environmentId, parsed.threadId)
        rt.ensureThreadSubscribed(
            parsed,
            loadInitialPage = snapshot == null || !snapshot.hasLoadedHistory || snapshot.loadError != null,
        )
    }

    private companion object {
        const val REMOTE_OUTDATED = "remote_outdated"
        const val PAYLOAD_TOO_LARGE = "payload_too_large"
        const val OWNER_STREAM_LAGGED = "owner_stream_lagged"
        const val INHERITED = "inherited history"
        const val BASE_PAUSE_MS = 1_000L
        const val MAX_PAUSE_MS = 8_000L
        const val MAX_SHIFT = 3
    }
}
