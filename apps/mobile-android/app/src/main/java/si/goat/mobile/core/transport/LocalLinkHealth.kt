package si.goat.mobile.core.transport

/**
 * The link rules in Kotlin, for a library without them. A question that waits for its answer and a list on its way say nothing on
 * screen. "Slow" is a connection that was asked and has been silent for [DEGRADED_MS], or one that is gone for [RECONNECTING_NOTICE_MS].
 */
internal class LocalLinkHealth(
    private val isConnected: (String) -> Boolean,
    private val connectedIds: () -> List<String>,
    /** The app tries to reach it: switched on, not removed and not disconnected by the person. */
    private val isWanted: (String) -> Boolean,
    private val hostState: (String) -> SupervisorHostState,
) : SupervisorLinkBinding {
    private class Link {
        var askedAtMs: Long? = null
        var progress: LinkProgress? = null
        var progressAtMs = 0L
        var isSyncing = false
        var lostAtMs: Long? = null
        var replaceAtMs: Long? = null
        var blockedUntilMs = 0L
    }

    private val links = HashMap<String, Link>()
    private var isForeground = true
    private var isParallelReplacementEnabled = false

    override val ownsKeepaliveDeadline = false

    private inline fun <T> link(environmentId: String, block: Link.() -> T): T =
        synchronized(links) { links.getOrPut(environmentId) { Link() }.block() }

    override fun setForegroundKeepaliveEnabled(enabled: Boolean, nowMs: Long) = synchronized(links) {
        isForeground = enabled
        for (link in links.values) {
            link.askedAtMs = null
            link.replaceAtMs = null
            // Nothing dials in the background, so that time does not count.
            if (enabled && link.lostAtMs != null) link.lostAtMs = nowMs
        }
    }

    override fun setParallelReplacementEnabled(enabled: Boolean, nowMs: Long) = synchronized(links) { isParallelReplacementEnabled = enabled }

    /** The connection gets [WAKE_GRACE_MS] to answer, or every short look at another app would cost a dial. */
    override fun onForegroundWake(nowMs: Long) = planReplacements(nowMs + WAKE_GRACE_MS)
    override fun onNetworkPathChange(nowMs: Long) = planReplacements(nowMs)

    private fun planReplacements(atMs: Long) {
        val ids = connectedIds()
        synchronized(links) {
            if (isForeground && isParallelReplacementEnabled) ids.forEach { id -> link(id) { replaceAtMs = minOf(replaceAtMs ?: atMs, atMs) } }
        }
    }

    override fun takeDueReplacements(nowMs: Long): List<String> = synchronized(links) {
        links.filterValues { link -> link.replaceAtMs?.let { it <= nowMs } == true }.keys.toList().onEach { links.getValue(it).replaceAtMs = null }
    }

    override fun nextDeadlineMs(nowMs: Long): Long? = synchronized(links) { links.values.mapNotNull { it.replaceAtMs }.minOrNull() }

    override fun onInboundProgress(environmentId: String, socketId: String, idleMs: Long, uplinkBusy: Boolean, nowMs: Long) =
        link(environmentId) { progress = LinkProgress(idleMs, uplinkBusy); progressAtMs = nowMs }

    override fun onKeepalivePong(environmentId: String, socketId: String, nowMs: Long) = link(environmentId) { askedAtMs = null; replaceAtMs = null }
    override fun setHostSyncing(environmentId: String, syncing: Boolean, nowMs: Long) = link(environmentId) { isSyncing = syncing }

    override fun noteAsked(environmentId: String, nowMs: Long) = link(environmentId) { if (askedAtMs == null) askedAtMs = nowMs }
    override fun noteDialling(environmentId: String, nowMs: Long) = link(environmentId) { if (lostAtMs == null) lostAtMs = nowMs }
    override fun noteConnected(environmentId: String) = link(environmentId) { askedAtMs = null; progress = null; lostAtMs = null; replaceAtMs = null }
    override fun noteLost(environmentId: String, nowMs: Long) = link(environmentId) {
        askedAtMs = null
        progress = null
        replaceAtMs = null
        if (lostAtMs == null) lostAtMs = nowMs
    }
    override fun noteOverCap(environmentId: String, nowMs: Long) = link(environmentId) {
        blockedUntilMs = maxOf(blockedUntilMs, nowMs + LiveGoatCoreClientReconnect.OVER_CAP_FLOOR_MS)
    }

    override fun linkHealth(environmentId: String, nowMs: Long): LinkHealth {
        val isUp = isConnected(environmentId)
        val isWanted = isWanted(environmentId)
        val retryAt = (hostState(environmentId) as? SupervisorHostState.Backoff)?.retryAtMs?.takeIf { it > nowMs }
        return link(environmentId) {
            val idleMs = progress?.let { it.idleMs + (nowMs - progressAtMs).coerceAtLeast(0L) }
            val unansweredMs = askedAtMs?.let { (nowMs - it).coerceAtLeast(0L) } ?: 0L
            val silentMs = minOf(unansweredMs, idleMs ?: unansweredMs)
            val downMs = (nowMs - (lostAtMs ?: nowMs)).coerceAtLeast(0L)
            val (phase, elapsedMs) = when {
                !isForeground -> LinkPhase.SUSPENDED to 0L
                isUp && askedAtMs != null && silentMs >= DEGRADED_MS && progress?.uplinkBusy != true -> LinkPhase.DEGRADED to silentMs - DEGRADED_MS
                isUp && askedAtMs != null -> LinkPhase.PROBING to unansweredMs
                isUp -> (if (isSyncing) LinkPhase.SYNCING else LinkPhase.CONNECTED) to 0L
                isWanted -> LinkPhase.RECONNECTING to downMs
                else -> LinkPhase.OFFLINE to downMs
            }
            LinkHealth(
                environmentId, phase, elapsedMs,
                showSlowNotice = phase == LinkPhase.DEGRADED || (phase == LinkPhase.RECONNECTING && elapsedMs >= RECONNECTING_NOTICE_MS),
                dialBlockedUntilMs = blockedUntilMs.takeIf { it > nowMs }, nextRetryAtMs = retryAt, lastInboundAgeMs = idleMs,
            )
        }
    }

    companion object {
        const val WAKE_GRACE_MS: Long = 1_000L
        const val DEGRADED_MS: Long = 4_000L
        const val RECONNECTING_NOTICE_MS: Long = 3_000L
    }
}
