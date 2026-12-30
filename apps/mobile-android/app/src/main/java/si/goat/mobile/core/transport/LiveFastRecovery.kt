package si.goat.mobile.core.transport

import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Job
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.core.ffi.UniFFIPenSocketProxy
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle

/**
 * Finds out quickly that a connection which still looks open is dead, and replaces it. A phone on 5G keeps such a socket for
 * minutes: nothing closes it, and whatever was asked over it waits for its own long timeout.
 *
 * Only an answer to the question that was asked proves a connection. A ping comes without being asked, so it proves nothing
 * about the way to the computer. Nothing here runs while the app is in the background.
 */
internal class LiveFastRecovery(
    private val rt: LiveGoatCoreClientRuntime,
    private val forgetPaths: () -> Unit = {
        DirectCoreUtilityUniFfi.penForgetPaths()
        retireOldPenTunnels()
    },
) {
    /** A question that waits for its answer. [isWantedAgain]: the network changed meanwhile, so the answer says nothing about the new one. */
    internal class Probe {
        var isWantedAgain = false
        @Volatile var isAbandoned = false
        @Volatile var question: String? = null
        @Volatile var job: Job? = null
    }

    /** [ping] is the socket and the number of a client_ping. Without one the question is a subscription and its name the id. */
    private class Question(val environmentId: String, val askedAtMs: Long, val isQuiet: Boolean) {
        val answer = CompletableDeferred<Unit>()
        @Volatile var ping: Pair<String, Long>? = null
    }

    private val questions = ConcurrentHashMap<String, Question>()
    /** Subscriptions that only ask, each with the socket it was opened on. They end there and nowhere else. */
    private val openSubscriptions = ConcurrentHashMap<String, LiveGoatCoreClientRuntime.AttachedSocket>()
    /** The last whole frame of each computer, whatever it was. */
    private val lastFrames = ConcurrentHashMap<String, Long>()
    private val lastPongs = ConcurrentHashMap<String, Long>()
    /** The last question over each computer's connection, until it has its answer. Only that answer is news for the supervisor. */
    private val newest = ConcurrentHashMap<String, Question>()
    private val questionSeq = AtomicLong()
    private val probes = HashMap<String, Probe>()
    private val lastSlowProbeMs = ConcurrentHashMap<String, Long>()

    /** Connections in a row that were replaced because they stayed silent. More than one means a slow link, not a dead socket. */
    private val silentSockets = ConcurrentHashMap<String, Int>()
    private val stalledDials = ConcurrentHashMap<String, Int>()
    /** Reads that wait now, by the computer that carries them. */
    private val waitingReads = ConcurrentHashMap<String, Int>()

    private val downloads = ConcurrentHashMap<String, Int>()
    /** Uploads by the socket they were started over. One that outlives its socket says nothing about the next. */
    private val uploads = ConcurrentHashMap<String, Int>()

    private val connectionSeq = AtomicLong()
    private val _connections = MutableStateFlow<Map<String, Long>>(emptyMap())
    /** A number for the newest connection of each computer. It stays when the connection ends and changes with the next one. */
    val connections: StateFlow<Map<String, Long>> = _connections.asStateFlow()
    private val _isForeground = MutableStateFlow(true)
    val isForeground: StateFlow<Boolean> = _isForeground.asStateFlow()

    fun setForeground(active: Boolean) {
        _isForeground.value = active
        if (active) return
        // Coming back asks again, over the connection of then.
        val abandoned = synchronized(probes) { probes.values.toList().also { probes.clear() } }
        for (probe in abandoned) {
            probe.isAbandoned = true
            probe.question?.let(::endQuestion) // Now, while the socket still takes frames.
            probe.job?.cancel()
        }
    }

    fun noteFrame(environmentId: String) { lastFrames[environmentId] = rt.clockMs() }
    fun lastFrameMs(environmentId: String): Long = lastFrames[environmentId] ?: 0L

    /** What was learned about the ways to the computers says nothing for the next dial. */
    fun forgetOldPaths() { runCatching(forgetPaths) }

    /**
     * 3, 6, 12, 24, then 30 seconds. A slow link that brings a large page needs them, or it would be cut off again and again.
     * All 30 while something is sent: that fills the way up, the answer is late, and an upload without its socket is lost.
     */
    fun probeTimeoutMs(environmentId: String): Long =
        if (isSending(environmentId)) MAX_PROBE_MS
        else (PROBE_TIMEOUT_MS shl (silentSockets[environmentId] ?: 0).coerceAtMost(MAX_SHIFT)).coerceAtMost(MAX_PROBE_MS)

    fun isSending(environmentId: String): Boolean = rt.attachedSockets[environmentId]?.let {
        uploads.containsKey(it.socketId) || rt.bridge.socketLinkHealth(it.socketId)?.uplinkBusy == true
    } == true

    /** 8, 16, then 30 seconds. */
    fun dialTimeoutMs(environmentId: String): Long =
        (DIAL_TIMEOUT_MS shl (stalledDials[environmentId] ?: 0).coerceAtMost(MAX_SHIFT)).coerceAtMost(MAX_DIAL_TIMEOUT_MS)

    /** A dial got no answer in [dialTimeoutMs]. Reset global paths only when no other host is live. */
    fun onDialStalled(environmentId: String) {
        stalledDials.merge(environmentId, 1, Int::plus)
        if (rt.attachedSockets.isEmpty()) runCatching(forgetPaths)
    }

    fun onConnected(environmentId: String) {
        stalledDials.remove(environmentId)
        _connections.update { it + (environmentId to connectionSeq.incrementAndGet()) }
    }

    /** What was learned about the old network does not hold for the new one. */
    fun onNetworkChanged() {
        silentSockets.clear()
        stalledDials.clear()
        lastSlowProbeMs.clear()
    }

    /**
     * Asks over [attached]: a client_ping where the computer agreed to answer those, else a subscription that it answers at once.
     * Returns the name of the question, or null when it could not be sent.
     */
    private fun ask(attached: LiveGoatCoreClientRuntime.AttachedSocket, name: String, isQuiet: Boolean): String? {
        val (id, socketId) = attached
        val isPing = rt.bridge.isClientPingGranted(socketId)
        val asked = if (isPing) CLIENT_PING_PREFIX + name else name
        val question = Question(id, rt.clockMs(), isQuiet)
        if (isQuiet) questions.entries.removeIf { it.value.isQuiet && it.value.environmentId == id }
        questions[asked] = question
        if (!isPing) openSubscriptions[asked] = attached
        newest[id] = question
        rt.linkHealth.onAsked(id) // The answer can be here before the call that sends the question returns.
        val isSent = if (isPing) {
            rt.bridge.sendClientPing(socketId)?.also { number ->
                question.ping = socketId to number
                if ((lastPongs[socketId] ?: -1L) >= number) settle(asked, question)
            } != null
        } else {
            rt.sendFireAndForgetFrame(id, JSONObject().put("type", LiveGoatCoreClient.TOPIC_SUBSCRIBE_HOST_STATUS).put("subId", asked))
        }
        if (isSent) return asked
        questions.remove(asked, question)
        openSubscriptions.remove(asked)
        newest.remove(id, question)
        return null
    }

    private fun settle(name: String, question: Question) {
        if (!questions.remove(name, question)) return
        if (question.isQuiet) onAnswer(question.environmentId, rt.clockMs() - question.askedAtMs)
        tellSupervisor(question)
        question.answer.complete(Unit)
    }

    /** The answer to an earlier question can be from before a pause, or from before the connection died. */
    private fun tellSupervisor(question: Question) {
        if (newest.remove(question.environmentId, question)) rt.linkHealth.onAnswer(question.environmentId, question.askedAtMs)
    }

    /** The question of the quiet check. Whoever sends it asks [isAnswered] and calls [endQuestion] after that. */
    fun askQuietly(attached: LiveGoatCoreClientRuntime.AttachedSocket): String? =
        ask(attached, "$KEEPALIVE_PREFIX${attached.environmentId}-${rt.zombieProbeCounter.getAndIncrement()}", isQuiet = true)

    fun isClientPong(rawJson: String): Boolean = CLIENT_PONG in rawJson && UniFFIPenSocketProxy.extractTopLevelFrameType(rawJson) == CLIENT_PONG

    fun isAnswered(name: String): Boolean = !questions.containsKey(name)

    /** A subscription of a socket that is gone went with it. */
    fun endQuestion(name: String) {
        val (id, socketId) = openSubscriptions.remove(name) ?: return
        if (rt.attachedSockets[id]?.socketId == socketId) rt.unsubscribeOnHost(id, name)
    }

    /**
     * Every text frame of a current socket: the host's answer carries the question's subscription id, or the number of the ping. True
     * for an answer to a question of this class. An answer to an older question, still buffered from before a pause, ends no other.
     */
    fun onInboundText(socketId: String, rawJson: String): Boolean {
        if (isClientPong(rawJson)) {
            val number = runCatching { JSONObject(rawJson).getLong("id") }.getOrNull() ?: return true
            lastPongs.merge(socketId, number, ::maxOf)
            fun Question.isPongedBy() = ping?.let { it.first == socketId && it.second <= number } == true
            for ((name, question) in questions) if (question.isPongedBy()) settle(name, question)
            // Whoever asked may have stopped waiting.
            newest.values.filter { it.isPongedBy() }.forEach(::tellSupervisor)
            return true
        }
        for ((name, question) in questions) if (rawJson.contains("\"$name\"")) settle(name, question)
        // A quote inside a message is escaped, so no text can look like this.
        return rawJson.contains(LINK_QUESTION_ID) || rawJson.contains(KEEPALIVE_ID)
    }

    /**
     * Runs [read] and asks the computer whether it is still there once that takes long. Without an answer [read] fails at once.
     * What came in, as [isArrived] says, shows that the link is quick enough for the patience it got.
     */
    suspend fun <T> watching(transportEnvironmentId: String?, isArrived: (T) -> Boolean, read: suspend () -> T): T = coroutineScope {
        val id = transportEnvironmentId.orEmpty()
        val watch = launch {
            delay(SLOW_MS)
            while (true) {
                probeIfSlow(transportEnvironmentId)
                delay(SLOW_PROBE_EVERY_MS)
            }
        }
        if (waitingReads.merge(id, 1, Int::plus) == 1) rt.linkHealth.setSyncing(id, true)
        try {
            read().also { if (isArrived(it) && !downloads.containsKey(id)) silentSockets.remove(id) }
        } finally {
            if (waitingReads.countDown(id) == null) rt.linkHealth.setSyncing(id, false)
            watch.cancel()
        }
    }

    /** Runs a transfer beside the socket. A download that ends shows, as a page does, that the link got enough patience. */
    suspend fun transferring(environmentId: String, socketId: String, isSending: Boolean, transfer: suspend () -> JSONObject): JSONObject {
        val (running, key) = if (isSending) uploads to socketId else downloads to environmentId
        running.merge(key, 1, Int::plus)
        if (isSending) rt.linkHealth.onUploadStarts(environmentId)
        var isDone = false
        try {
            return transfer().also { isDone = true }
        } finally {
            val left = running.countDown(key)
            if (isDone && !isSending && left == null && !waitingReads.containsKey(environmentId)) silentSockets.remove(environmentId)
        }
    }

    private fun ConcurrentHashMap<String, Int>.countDown(key: String): Int? =
        computeIfPresent(key) { _, count -> (count - 1).takeIf { it > 0 } }

    /** While a page or a file is on its way, one quick answer says nothing about how long that needs. */
    private fun onAnswer(environmentId: String, tookMs: Long) {
        if (tookMs <= PROBE_TIMEOUT_MS && !waitingReads.containsKey(environmentId) && !downloads.containsKey(environmentId)) silentSockets.remove(environmentId)
    }

    /** The socket of [environmentId] was given up because it stayed silent. */
    fun onSilent(environmentId: String) { silentSockets.merge(environmentId, 1, Int::plus) }

    /** Something on screen waits for this computer longer than it should. Asks at most once in [SLOW_PROBE_EVERY_MS]. */
    fun probeIfSlow(environmentId: String?) {
        val attached = attachedFor(environmentId) ?: return
        val now = rt.clockMs()
        var isDue = false
        lastSlowProbeMs.compute(attached.environmentId) { _, last ->
            isDue = last == null || now - last !in 0 until SLOW_PROBE_EVERY_MS
            if (isDue) now else last
        }
        if (isDue) probe(attached, "slow_probe_timeout", isNetworkNew = false)
    }

    /** The person asked for it, so it does not wait for its turn. */
    fun probeNow(environmentId: String?) {
        attachedFor(environmentId)?.let { probe(it, "retry_probe_timeout", isNetworkNew = false) }
    }

    /** The app came back or the network changed: every connection has to prove itself. */
    fun probeAll() {
        if (!rt.reconnect.isForeground()) return
        for (attached in rt.attachedSockets.values.copyWhileShared()) probe(attached, "zombie_probe_timeout", isNetworkNew = true)
    }

    private fun attachedFor(environmentId: String?): LiveGoatCoreClientRuntime.AttachedSocket? {
        if (environmentId.isNullOrBlank() || !rt.reconnect.isForeground()) return null
        return rt.attachedSockets[environmentId] ?: rt.resolveTransportAndMachine(environmentId).first?.let { rt.attachedSockets[it] }
    }

    private fun probe(attached: LiveGoatCoreClientRuntime.AttachedSocket, reason: String, isNetworkNew: Boolean) {
        val probe = Probe()
        synchronized(probes) {
            val running = probes[attached.socketId]
            if (running != null) {
                if (isNetworkNew) running.isWantedAgain = true
                return
            }
            probes[attached.socketId] = probe
        }
        val job = rt.scope.launch {
            var isWantedAgain = false
            val isAnswered = try {
                answers(attached, probe)
            } finally {
                synchronized(probes) {
                    if (probes[attached.socketId] === probe) probes.remove(attached.socketId)
                    isWantedAgain = probe.isWantedAgain
                }
            }
            when {
                !rt.reconnect.isForeground() -> Unit // Coming back asks again.
                !isAnswered -> replace(attached, reason)
                isWantedAgain -> probe(attached, reason, isNetworkNew = false)
            }
        }
        probe.job = job
        if (probe.isAbandoned) job.cancel()
    }

    /**
     * Asks the computer at the other end of [attached] and waits until it was silent for [probeTimeoutMs]. What still arrives from
     * it means that the answer is behind that, as on a slow link, but no longer than [maxMs] and [AnswerDeadline] allow.
     */
    suspend fun answers(
        attached: LiveGoatCoreClientRuntime.AttachedSocket,
        probe: Probe? = null,
        maxMs: () -> Long = { Long.MAX_VALUE },
    ): Boolean {
        val id = attached.environmentId
        val subId = ask(attached, "$LINK_QUESTION_PREFIX$id-${questionSeq.incrementAndGet()}", isQuiet = false) ?: return false
        probe?.question = subId
        val deadline = AnswerDeadline(askedAtMs = 0L)
        try {
            var lastFrameMs = rt.lastInboundFrameMsByEnv[id]
            val question = questions[subId]
            var patience = probeTimeoutMs(id)
            var waited = 0L
            var heardAt = 0L
            while (!isAnswered(subId) && rt.attachedSockets[id] == attached && waited - heardAt < patience && waited < maxMs() &&
                !deadline.isOver(waited, patience, rt.linkHealth.progress(id)?.transfer)
            ) {
                patience = maxOf(patience, probeTimeoutMs(id)) // An upload that began meanwhile.
                withTimeoutOrNull(POLL_MS) { question?.answer?.await() }
                waited += POLL_MS
                val frameMs = rt.lastInboundFrameMsByEnv[id]
                if (frameMs != lastFrameMs) {
                    lastFrameMs = frameMs
                    heardAt = waited
                }
                // A large frame takes its time, and only its bytes show that it is coming.
                rt.bridge.socketLinkHealth(attached.socketId)?.let { heardAt = maxOf(heardAt, waited - it.idleMs) }
            }
            if (!isAnswered(subId) || rt.attachedSockets[id] != attached) return false
            onAnswer(id, waited)
            return true
        } finally {
            questions.remove(subId)
            endQuestion(subId)
        }
    }

    /**
     * Closes [dead] and dials a new connection now, past every retry pause. Whatever still waits for an answer over [dead] fails
     * at once, and the screens keep their subscriptions for the new one.
     */
    fun replace(dead: LiveGoatCoreClientRuntime.AttachedSocket, reason: String) {
        val id = dead.environmentId
        val isKept = synchronized(rt.dialLock(id)) { rt.attachedSockets[id] != dead || rt.linkHealth.waitsForSecond(dead) }
        if (isKept) return
        runCatching(forgetPaths)
        synchronized(rt.dialLock(id)) {
            if (rt.attachedSockets[id] != dead || rt.linkHealth.waitsForSecond(dead)) return
            onSilent(id)
            GoatCoreLog.w("Replacing a silent connection env=$id socket=${dead.socketId} reason=$reason")
            LiveGoatCoreClientRuntimeSocketLifecycle.teardownForRedial(rt, id, reason)
            // A thread of this computer is open, so its dial may take the second connection of the phone.
            if (rt.activeThreadIdsByEnv.containsKey(id)) LiveGoatCoreClientRuntimeSocketLifecycle.markExplicitDemand(rt, id)
            rt.reconnect.redialNow(id)
            if (rt.activeEnvironmentId == id && !rt.attachedSockets.containsKey(id) && !rt.hasPendingSocket(id)) {
                rt.workspaceFlow.update { it.copy(connectionState = CoreConnectionState.Disconnected, isOffline = true) }
            }
        }
    }

    companion object {
        private const val LINK_QUESTION_PREFIX = "link-check-"
        private const val KEEPALIVE_PREFIX = "keepalive-"
        private const val CLIENT_PING_PREFIX = "client-ping-"
        private const val CLIENT_PONG = "client_pong"
        private const val LINK_QUESTION_ID = "\"subId\":\"$LINK_QUESTION_PREFIX"
        private const val KEEPALIVE_ID = "\"subId\":\"$KEEPALIVE_PREFIX"
        /** When a screen says that the connection is slow (ThreadOpenTiming.SLOW_MS). */
        const val SLOW_MS: Long = 4_000L
        const val SLOW_PROBE_EVERY_MS: Long = 5_000L
        const val PROBE_TIMEOUT_MS: Long = 3_000L
        private const val MAX_SHIFT: Int = 4
        const val MAX_PROBE_MS: Long = 30_000L
        const val DIAL_TIMEOUT_MS: Long = 8_000L
        const val MAX_DIAL_TIMEOUT_MS: Long = 30_000L
        private const val POLL_MS: Long = 100L
    }
}
