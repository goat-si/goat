package si.goat.mobile.features.devtools.terminal

import si.goat.mobile.core.ffi.Wave2DirectDevToolsAndLiveViewUniFfi
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalMetadata
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.devtools.TerminalStatus

data class RustTerminalSessionInput(
    val sessionId: String,
    val environmentId: String,
    val threadId: String,
    val cwd: String,
    val title: String,
    val dimensions: TerminalDimensions,
    val status: TerminalStatus,
    val reconnectGeneration: Long,
    val scrollbackLimit: Int? = null,
)

sealed interface RustTerminalResizeOutcome {
    data object Unchanged : RustTerminalResizeOutcome
    data object Cancelled : RustTerminalResizeOutcome
    data class Debounced(val flushAtMs: Long) : RustTerminalResizeOutcome
}

data class RustTerminalResizeCommit(
    val sessionId: String,
    val dimensions: TerminalDimensions,
    val reconnectGeneration: Long,
)

/**
 * Zero-reflection, R8-safe adapter mirroring Rust UniFFI `TerminalStoreHandle`
 * (`crates/goat2-client-ffi/src/domains_mvp_ffi/terminal.rs`).
 */
interface RustTerminalStoreAdapter {
    fun upsertSession(input: RustTerminalSessionInput): TerminalSessionItem
    fun upsertItem(item: TerminalSessionItem): TerminalSessionItem
    fun setActiveSession(sessionId: String?): String?
    fun requestResize(sessionId: String, dimensions: TerminalDimensions, nowMs: Long): RustTerminalResizeOutcome
    fun nextResizeDeadlineMs(): Long?
    fun flushDueResizes(nowMs: Long): List<RustTerminalResizeCommit>
    fun beginReconnect(sessionId: String, newGeneration: Long): Long
    fun completeReconnect(sessionId: String, generation: Long, cursorEpoch: Long, cursorByteOffset: Long): TerminalSessionItem
    fun closeSession(sessionId: String): Boolean
    fun removeSession(sessionId: String): Boolean
    fun listSessions(): List<TerminalSessionItem>
    fun session(sessionId: String): TerminalSessionItem?
    fun snapshot(): TerminalSnapshot
    fun clear()

    companion object {
        const val DEFAULT_RESIZE_DEBOUNCE_MS: Long = 120L

        @Volatile
        var factory: (Long) -> RustTerminalStoreAdapter = { debounceMs ->
            val clamped = debounceMs.coerceAtLeast(0L)
            Wave2DirectDevToolsAndLiveViewUniFfi.createTerminalStore(clamped)
                ?: LocalTerminalStoreAdapter(clamped)
        }

        fun create(resizeDebounceMs: Long = DEFAULT_RESIZE_DEBOUNCE_MS): RustTerminalStoreAdapter = factory(resizeDebounceMs)
    }
}

private class LocalTerminalStoreAdapter(private val resizeDebounceMs: Long) : RustTerminalStoreAdapter {
    private data class PendingResize(val dimensions: TerminalDimensions, val flushAtMs: Long)

    private val lock = Any()
    private val sessions = LinkedHashMap<String, TerminalSessionItem>()
    private val pendingResizes = HashMap<String, PendingResize>()
    private var activeSessionId: String? = null
    private var revision = 1L

    private fun clampDims(d: TerminalDimensions) = TerminalDimensions(d.cols.coerceIn(20, 500), d.rows.coerceIn(5, 200))

    private fun clampScrollback(item: TerminalSessionItem): TerminalSessionItem {
        val cap = maxOf(1, item.metadata.scrollbackLimit)
        if (item.outputLines.size <= cap) return item
        val bounded = item.outputLines.takeLast(cap)
        return item.copy(metadata = item.metadata.copy(scrollbackLines = bounded.size), outputLines = bounded)
    }

    override fun upsertSession(input: RustTerminalSessionInput): TerminalSessionItem {
        val id = input.sessionId.trim()
        require(id.isNotEmpty()) { "sessionId must not be empty" }
        return synchronized(lock) {
            val prev = sessions[id]
            val limit = maxOf(1, input.scrollbackLimit ?: prev?.metadata?.scrollbackLimit ?: 5000)
            val meta = (prev?.metadata ?: TerminalMetadata(input.title, 0)).copy(
                title = input.title.ifBlank { prev?.metadata?.title ?: "Terminal" },
                scrollbackLimit = limit,
            )
            clampScrollback(
                TerminalSessionItem(
                    sessionId = id, environmentId = input.environmentId, threadId = input.threadId, cwd = input.cwd,
                    status = input.status, exitCode = prev?.exitCode, dimensions = clampDims(input.dimensions),
                    metadata = meta, reconnectGeneration = input.reconnectGeneration, outputLines = prev?.outputLines.orEmpty(),
                ),
            ).also { sessions[id] = it; revision++ }
        }
    }

    override fun upsertItem(item: TerminalSessionItem): TerminalSessionItem = synchronized(lock) {
        clampScrollback(item.copy(dimensions = clampDims(item.dimensions))).also { sessions[it.sessionId] = it; revision++ }
    }

    override fun setActiveSession(sessionId: String?): String? = synchronized(lock) {
        activeSessionId = when {
            sessionId == null -> null
            sessionId in sessions -> sessionId
            else -> activeSessionId?.takeIf { it in sessions } ?: sessions.keys.firstOrNull()
        }
        revision++
        activeSessionId
    }

    override fun requestResize(sessionId: String, dimensions: TerminalDimensions, nowMs: Long): RustTerminalResizeOutcome =
        synchronized(lock) {
            val s = sessions[sessionId] ?: return RustTerminalResizeOutcome.Unchanged
            if (s.status == TerminalStatus.CLOSED || s.status == TerminalStatus.EXITED) {
                return RustTerminalResizeOutcome.Unchanged
            }
            val clamped = clampDims(dimensions)
            if (s.dimensions == clamped) {
                return if (pendingResizes.remove(sessionId) != null) RustTerminalResizeOutcome.Cancelled else RustTerminalResizeOutcome.Unchanged
            }
            val flushAt = nowMs + resizeDebounceMs
            pendingResizes[sessionId] = PendingResize(clamped, flushAt)
            RustTerminalResizeOutcome.Debounced(flushAt)
        }

    override fun nextResizeDeadlineMs(): Long? = synchronized(lock) { pendingResizes.values.minOfOrNull { it.flushAtMs } }

    override fun flushDueResizes(nowMs: Long): List<RustTerminalResizeCommit> = synchronized(lock) {
        val commits = ArrayList<RustTerminalResizeCommit>()
        val iter = pendingResizes.entries.iterator()
        while (iter.hasNext()) {
            val (id, pending) = iter.next()
            if (pending.flushAtMs <= nowMs) {
                iter.remove()
                val cur = sessions[id] ?: continue
                sessions[id] = cur.copy(dimensions = pending.dimensions)
                commits.add(RustTerminalResizeCommit(id, pending.dimensions, cur.reconnectGeneration))
            }
        }
        if (commits.isNotEmpty()) revision++
        commits
    }

    override fun beginReconnect(sessionId: String, newGeneration: Long): Long = synchronized(lock) {
        val cur = sessions[sessionId] ?: error("Unknown terminal session: $sessionId")
        val next = maxOf(newGeneration, cur.reconnectGeneration + 1L)
        sessions[sessionId] = cur.copy(status = TerminalStatus.RECONNECTING, reconnectGeneration = next)
        revision++
        next
    }

    override fun completeReconnect(sessionId: String, generation: Long, cursorEpoch: Long, cursorByteOffset: Long): TerminalSessionItem =
        synchronized(lock) {
            val cur = sessions[sessionId] ?: error("Unknown terminal session: $sessionId")
            cur.copy(status = TerminalStatus.RUNNING, reconnectGeneration = maxOf(generation, cur.reconnectGeneration))
                .also { sessions[sessionId] = it; revision++ }
        }

    override fun closeSession(sessionId: String): Boolean = synchronized(lock) {
        val cur = sessions[sessionId] ?: return false
        pendingResizes.remove(sessionId)
        sessions[sessionId] = cur.copy(status = TerminalStatus.CLOSED)
        revision++
        true
    }

    override fun removeSession(sessionId: String): Boolean = synchronized(lock) {
        pendingResizes.remove(sessionId)
        val removed = sessions.remove(sessionId) != null
        if (activeSessionId == sessionId) activeSessionId = sessions.keys.firstOrNull()
        if (removed) revision++
        removed
    }

    override fun listSessions(): List<TerminalSessionItem> = synchronized(lock) { sessions.values.toList() }
    override fun session(sessionId: String): TerminalSessionItem? = synchronized(lock) { sessions[sessionId] }
    override fun snapshot(): TerminalSnapshot = synchronized(lock) {
        TerminalSnapshot(revision, activeSessionId, resizeDebounceMs, sessions.values.toList())
    }

    override fun clear() {
        synchronized(lock) { sessions.clear(); pendingResizes.clear(); activeSessionId = null; revision++ }
    }
}
