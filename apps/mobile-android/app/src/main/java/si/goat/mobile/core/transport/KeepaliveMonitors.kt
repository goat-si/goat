package si.goat.mobile.core.transport

import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect.Companion.DIRECT_LAN_IDLE_CLOSE_MS
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect.Companion.DIRECT_RELAY_IDLE_CLOSE_MS

internal class TrackedMonitor(
    val monitor: LiveGoatCoreClientReconnect.SocketMonitor,
    @Volatile var lastSyncedInboundMs: Long,
    @Volatile var directIdleDeadlineMs: Long? = null,
) {
    @Volatile var activeProbeSubId: String? = null
    @Volatile var awaitingPongDeadlineMs: Long? = null
    @Volatile var askedAtMs: Long = 0L
    /** From the first question without an answer. Asking again does not start it anew. */
    @Volatile var deadline: AnswerDeadline? = null
}

/** The connected sockets of [LiveGoatCoreClientReconnect] and the question each quiet one still has to answer. */
internal class KeepaliveMonitors(
    private val supervisor: SupervisorFleetBinding,
    private val link: SupervisorLinkBinding,
    private val pongTimeoutFor: (String) -> Long,
    private val progressOf: (String) -> LinkProgress?,
    private val homeHostId: () -> String?,
    private val unregister: (String) -> Unit,
) {
    val sockets = ConcurrentHashMap<String, TrackedMonitor>()

    fun forgetQuestions() = sockets.values.forEach(::endQuestion)
    fun forget(environmentId: String): TrackedMonitor? = sockets.remove(environmentId)?.also(::endQuestion)
    fun watch(tracked: TrackedMonitor) { sockets.put(tracked.monitor.environmentId, tracked)?.let(::endQuestion) }

    /** Also ends the subscription a question may be. Nobody else knows its id. */
    private fun endQuestion(tracked: TrackedMonitor) {
        tracked.awaitingPongDeadlineMs = null
        tracked.deadline = null
        val question = tracked.activeProbeSubId ?: return
        tracked.activeProbeSubId = null
        tracked.monitor.onPongReceived(question)
    }

    /** The id the supervisor knows the connection of [environmentId] by. It is not the id of the Pen socket. */
    fun linkSocketId(environmentId: String): String = (supervisor.hostState(environmentId) as? SupervisorHostState.Connected)?.socketId ?: environmentId

    /**
     * The app has no socket any more that the supervisor still counts on. A dial beside that one would rest the only route of the phone
     * for five minutes when it fails, and the check of that one would end the next socket.
     */
    fun forgetDroppedSocket(environmentId: String) {
        if (link.ownsKeepaliveDeadline && supervisor.hostState(environmentId) is SupervisorHostState.Connected) supervisor.requestDisconnect(environmentId)
    }

    fun ask(envId: String, nowMs: Long) {
        val tracked = sockets[envId] ?: return
        if (!tracked.monitor.isSameSocketConnected()) return unregister(envId)
        // Without the link rules this class ends the wait, not the supervisor with its fixed ten seconds.
        if (!link.ownsKeepaliveDeadline) supervisor.onSocketActivity(envId, nowMs)
        if (tracked.awaitingPongDeadlineMs != null) {
            if (!link.ownsKeepaliveDeadline) return
            // Rust asks again when the network changed during a check: the answer to the first question says nothing about the new way.
            tracked.activeProbeSubId?.let(tracked.monitor.onPongReceived)
        }
        val probeSubId = tracked.monitor.onSendKeepalivePing()
        if (probeSubId == null) {
            unregister(envId)
            tracked.monitor.onKeepaliveSendFailed()
            return
        }
        tracked.activeProbeSubId = probeSubId
        tracked.askedAtMs = nowMs
        tracked.deadline?.askedAgain(nowMs) ?: run { tracked.deadline = AnswerDeadline(nowMs) }
        tracked.awaitingPongDeadlineMs = if (link.ownsKeepaliveDeadline) Long.MAX_VALUE else nowMs + pongTimeoutFor(envId)
    }

    /** Only the answer ends a question. A frame that was already on its way says nothing about the way to the computer. */
    fun sync() {
        for ((envId, tracked) in sockets.entries.copyWhileShared()) {
            val monitor = tracked.monitor
            if (!monitor.isSameSocketConnected()) { unregister(envId); continue }
            val latestInbound = monitor.lastInboundMsProvider()
            val hasNews = latestInbound > tracked.lastSyncedInboundMs
            val question = tracked.activeProbeSubId
            if (question != null && (monitor.isAnswered?.invoke(question) ?: hasNews)) {
                endQuestion(tracked)
            }
            if (!hasNews) continue
            tracked.lastSyncedInboundMs = latestInbound
            if (tracked.activeProbeSubId == null) supervisor.onSocketActivity(envId, latestInbound)
            if (question == null && envId != homeHostId()) {
                tracked.directIdleDeadlineMs = latestInbound + if (monitor.isDirectLan) DIRECT_LAN_IDLE_CLOSE_MS else DIRECT_RELAY_IDLE_CLOSE_MS
            }
        }
    }

    fun reportProgress(nowMs: Long) {
        for (envId in sockets.keys.copyWhileShared()) {
            val progress = progressOf(envId) ?: continue
            link.onInboundProgress(envId, linkSocketId(envId), progress.idleMs, progress.uplinkBusy, nowMs)
        }
    }

    /** When to look at an open question again: at the end of its silence, or once it took too long whatever else arrives. */
    fun nextCheckMs(tracked: TrackedMonitor, nowMs: Long): Long? {
        val silentAt = tracked.awaitingPongDeadlineMs ?: return null
        val limitAt = tracked.deadline?.limitAtMs(pongTimeoutFor(tracked.monitor.environmentId)) ?: return silentAt
        return minOf(silentAt, if (limitAt > nowMs) limitAt else nowMs + HELD_CHECK_MS)
    }

    fun replaceSilent(nowMs: Long) {
        for ((envId, tracked) in sockets.entries.copyWhileShared()) {
            val silentAt = tracked.awaitingPongDeadlineMs ?: continue
            val patience = pongTimeoutFor(envId)
            val progress = progressOf(envId)
            if (tracked.deadline?.isOver(nowMs, patience, progress?.transfer) != true) {
                if (nowMs < silentAt) continue
                // An upload that began after the question makes its answer late, and what still arrives is ahead of the answer.
                val heardAt = progress?.let { nowMs - it.idleMs } ?: tracked.askedAtMs
                val later = maxOf(tracked.askedAtMs, heardAt) + patience
                if (nowMs < later) { tracked.awaitingPongDeadlineMs = later; continue }
            }
            unregister(envId)
            tracked.monitor.onKeepaliveTimeout()
        }
    }

    fun evictExpiredDirectIdle(nowMs: Long) {
        for ((envId, tracked) in sockets.entries.copyWhileShared()) {
            val deadline = tracked.directIdleDeadlineMs ?: continue
            if (envId == homeHostId() || nowMs < deadline) continue
            unregister(envId)
            if (!tracked.monitor.isSameSocketConnected()) continue
            supervisor.requestDisconnect(envId)
            tracked.monitor.onDirectEvicted(SupervisorEvictionKind.IDLE)
        }
    }

    private companion object {
        /** How often to look while a transfer holds the end of a question back. */
        const val HELD_CHECK_MS = 1_000L
    }
}
