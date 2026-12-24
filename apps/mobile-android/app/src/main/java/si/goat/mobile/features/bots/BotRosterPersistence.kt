package si.goat.mobile.features.bots

import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.transport.FleetKeyValueStore
import java.util.concurrent.ConcurrentHashMap

/**
 * Offline cold-start persistence for bot roster entries and last summaries (`keptSummaryPersistence` parity).
 * Stores a compact JSON snapshot per `environmentId` with a bounded TTL so the Bots tab can render
 * cached bots and last reply summaries immediately on Frame 0 before fleet hosts finish connecting.
 */
internal class BotRosterPersistence(
    private val clockMs: () -> Long = System::currentTimeMillis,
    private val minPersistIntervalMs: Long = DEFAULT_PERSIST_DEBOUNCE_MS,
) {
    internal data class CachedRoster(
        val environmentId: String,
        val computerLabel: String,
        val entries: List<BotRosterEntry>,
        val savedAtMs: Long,
    )

    private data class PersistedEntrySignature(
        val id: String,
        val name: String,
        val isMain: Boolean,
        val purpose: String?,
        val avatar: String,
        val avatarColor: String?,
        val avatarImageUrl: String?,
        val avatarCrop: String?,
        val hasSession: Boolean,
        val sessionArchived: Boolean,
        val latestAnswer: String?,
        val hidden: Boolean = false,
        val lastActivityAtMs: Long? = null,
    )

    private data class PersistedRosterSignature(
        val computerLabel: String,
        val entries: List<PersistedEntrySignature>,
    )

    private fun toSignature(computerLabel: String, entries: List<BotRosterEntry>): PersistedRosterSignature =
        PersistedRosterSignature(
            computerLabel = computerLabel,
            entries = entries.map { entry ->
                PersistedEntrySignature(
                    id = entry.id,
                    name = entry.name,
                    isMain = entry.isMain,
                    purpose = entry.purpose,
                    avatar = entry.avatar,
                    avatarColor = entry.avatarColor,
                    avatarImageUrl = entry.avatarImageUrl,
                    avatarCrop = entry.avatarCrop,
                    hasSession = entry.hasSession,
                    sessionArchived = entry.sessionArchived,
                    latestAnswer = entry.latestAnswer,
                    hidden = entry.hidden,
                    lastActivityAtMs = entry.lastActivityAtMs,
                )
            },
        )

    private val persistLock = Any()
    private val memory = ConcurrentHashMap<String, CachedRoster>()
    private val lastPersistedSignature = ConcurrentHashMap<String, PersistedRosterSignature>()
    private val lastPersistAtMs = ConcurrentHashMap<String, Long>()
    private val pendingFlushJobs = ConcurrentHashMap<String, Job>()
    @Volatile private var backingStore: FleetKeyValueStore? = null

    fun attachStore(store: FleetKeyValueStore) {
        synchronized(persistLock) {
            if (backingStore !== store) {
                for (job in pendingFlushJobs.values) job.cancel()
                pendingFlushJobs.clear()
                backingStore = store
                lastPersistedSignature.clear()
                lastPersistAtMs.clear()
            }
        }
    }

    fun save(
        environmentId: String,
        computerLabel: String,
        entries: List<BotRosterEntry>,
        debounceScope: kotlinx.coroutines.CoroutineScope? = null,
    ) {
        if (environmentId.isBlank() || entries.isEmpty()) return
        val now = clockMs()
        val signature = toSignature(computerLabel, entries)
        val record = CachedRoster(
            environmentId = environmentId,
            computerLabel = computerLabel,
            entries = entries,
            savedAtMs = now,
        )
        var jobToStart: Job? = null
        synchronized(persistLock) {
            memory[environmentId] = record
            val store = backingStore ?: return
            if (lastPersistedSignature[environmentId] == signature) return
            val lastWrite = lastPersistAtMs[environmentId]
            val elapsed = if (lastWrite == null) Long.MAX_VALUE else now - lastWrite
            if (minPersistIntervalMs <= 0L || lastWrite == null || elapsed >= minPersistIntervalMs) {
                pendingFlushJobs.remove(environmentId)?.cancel()
                lastPersistedSignature[environmentId] = signature
                lastPersistAtMs[environmentId] = now
                store.put(storageKey(environmentId), encode(record))
            } else if (debounceScope != null) {
                val delayMs = (minPersistIntervalMs - elapsed).coerceAtLeast(1L)
                lateinit var scheduled: Job
                scheduled = debounceScope.launch(start = CoroutineStart.LAZY) {
                    delay(delayMs)
                    flushPending(environmentId, scheduled)
                }
                pendingFlushJobs.put(environmentId, scheduled)?.cancel()
                jobToStart = scheduled
            }
        }
        jobToStart?.start()
    }

    private fun flushPending(environmentId: String, ownerJob: Job) {
        synchronized(persistLock) {
            if (pendingFlushJobs[environmentId] !== ownerJob) return
            pendingFlushJobs.remove(environmentId)
            val store = backingStore ?: return
            val record = memory[environmentId] ?: return
            val signature = toSignature(record.computerLabel, record.entries)
            if (lastPersistedSignature[environmentId] == signature) return
            lastPersistedSignature[environmentId] = signature
            lastPersistAtMs[environmentId] = clockMs()
            store.put(storageKey(environmentId), encode(record))
        }
    }

    fun load(environmentId: String): CachedRoster? {
        if (environmentId.isBlank()) return null
        val now = clockMs()
        synchronized(persistLock) {
            memory[environmentId]?.let { cached ->
                if (now - cached.savedAtMs <= TTL_MS) return cached
                memory.remove(environmentId)
            }
            val raw = backingStore?.get(storageKey(environmentId))?.takeIf { it.isNotBlank() } ?: return null
            val decoded = decode(environmentId, raw) ?: return null
            if (now - decoded.savedAtMs > TTL_MS) {
                clearLocked(environmentId)
                return null
            }
            memory[environmentId] = decoded
            lastPersistedSignature[environmentId] = toSignature(decoded.computerLabel, decoded.entries)
            lastPersistAtMs[environmentId] = decoded.savedAtMs
            return decoded
        }
    }

    fun clear(environmentId: String) {
        if (environmentId.isBlank()) return
        synchronized(persistLock) {
            clearLocked(environmentId)
        }
    }

    private fun clearLocked(environmentId: String) {
        pendingFlushJobs.remove(environmentId)?.cancel()
        val hadMemory = memory.remove(environmentId) != null
        val hadPersisted = lastPersistedSignature.remove(environmentId) != null
        lastPersistAtMs.remove(environmentId)
        val store = backingStore ?: return
        val key = storageKey(environmentId)
        if (hadMemory || hadPersisted || !store.get(key).isNullOrEmpty()) {
            store.put(key, "")
        }
    }

    private fun storageKey(environmentId: String): String = "$KEY_PREFIX$environmentId"

    companion object {
        private const val KEY_PREFIX = "goat.bot.roster.summary.v1."
        private const val TTL_MS: Long = 7L * 24L * 60L * 60L * 1000L
        internal const val DEFAULT_PERSIST_DEBOUNCE_MS: Long = 2_000L

        val shared: BotRosterPersistence = BotRosterPersistence()

        internal fun encode(record: CachedRoster): String {
            val arr = JSONArray()
            for (entry in record.entries) {
                arr.put(
                    JSONObject().apply {
                        put("id", entry.id)
                        put("name", entry.name)
                        put("isMain", entry.isMain)
                        entry.purpose?.let { put("purpose", it) }
                        put("avatar", entry.avatar)
                        entry.avatarColor?.let { put("avatarColor", it) }
                        entry.avatarImageUrl?.let { put("avatarImageUrl", it) }
                        entry.avatarCrop?.let { put("avatarCrop", it) }
                        put("hasSession", entry.hasSession)
                        put("sessionArchived", entry.sessionArchived)
                        entry.latestAnswer?.let { put("latestAnswer", it) }
                        put("hidden", entry.hidden)
                        entry.lastActivityAtMs?.let { put("lastActivityAtMs", it) }
                    },
                )
            }
            return JSONObject()
                .put("label", record.computerLabel)
                .put("savedAtMs", record.savedAtMs)
                .put("entries", arr)
                .toString()
        }

        internal fun decode(environmentId: String, raw: String): CachedRoster? {
            val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
            val savedAt = root.optLong("savedAtMs", 0L)
            if (savedAt <= 0L) return null
            val label = root.optString("label", "")
            val arr = root.optJSONArray("entries") ?: return null
            val entries = buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val obj = arr.optJSONObject(i) ?: continue
                    val id = obj.string("id") ?: continue
                    val name = obj.string("name") ?: continue
                    add(
                        BotRosterEntry(
                            id = id,
                            name = name,
                            isMain = obj.optBoolean("isMain", false),
                            purpose = obj.string("purpose"),
                            avatar = obj.optString("avatar", ""),
                            avatarColor = obj.string("avatarColor"),
                            avatarImageUrl = obj.string("avatarImageUrl")?.takeIf(avatarPath::matches),
                            avatarCrop = obj.string("avatarCrop"),
                            hasSession = obj.optBoolean("hasSession", true),
                            sessionArchived = obj.optBoolean("sessionArchived", false),
                            latestAnswer = obj.string("latestAnswer"),
                            hidden = obj.optBoolean("hidden", false),
                            lastActivityAtMs = if (obj.isNull("lastActivityAtMs")) null else obj.optLong("lastActivityAtMs"),
                        ),
                    )
                }
            }
            if (entries.isEmpty()) return null
            return CachedRoster(
                environmentId = environmentId,
                computerLabel = label,
                entries = entries,
                savedAtMs = savedAt,
            )
        }
    }
}
