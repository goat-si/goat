package si.goat.mobile.core.persistence

import android.content.Context
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.app.GoatLifecycleParticipant
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.PullRequestBadgeState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientCardsPolicy
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.features.threads.launched.ExternalJobRef
import java.io.File
import java.nio.charset.StandardCharsets
import java.util.concurrent.atomic.AtomicBoolean

internal data class HotShellHostRecord(
    val id: String,
    val name: String,
    val routeKind: String,
    val endpointSummary: String,
    val isActive: Boolean,
    val activeThreadCount: Int,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("id", id)
        .put("name", name)
        .put("routeKind", routeKind)
        .put("endpointSummary", endpointSummary)
        .put("isActive", isActive)
        .put("activeThreadCount", activeThreadCount)

    fun toHostConnectionSummary(): HostConnectionSummary {
        val parsedRoute = ConnectionRouteKind.entries.firstOrNull { it.name == routeKind }
            ?: ConnectionRouteKind.PEN_RELAY
        return HostConnectionSummary(
            id = id,
            name = name,
            routeKind = parsedRoute,
            endpointSummary = endpointSummary,
            isActive = isActive,
            isOnline = false,
            activeThreadCount = activeThreadCount.coerceAtLeast(0),
        )
    }

    companion object {
        fun fromJson(obj: JSONObject): HotShellHostRecord? {
            val id = obj.optString("id", "").trim()
            if (id.isEmpty()) return null
            val name = obj.optString("name", "").trim().ifEmpty { id }
            return HotShellHostRecord(
                id = id,
                name = name.take(MAX_NAME_CHARS),
                routeKind = obj.optString("routeKind", ConnectionRouteKind.PEN_RELAY.name),
                endpointSummary = obj.optString("endpointSummary", "").take(MAX_ENDPOINT_CHARS),
                isActive = obj.optBoolean("isActive", false),
                activeThreadCount = obj.optInt("activeThreadCount", 0).coerceAtLeast(0),
            )
        }
    }
}

internal data class HotShellCardRecord(
    val id: String,
    val title: String,
    val projectName: String,
    val environmentName: String,
    val environmentId: String,
    val updatedRelativeLabel: String,
    val unreadCount: Int,
    val needsAttention: Boolean,
    val isRunning: Boolean,
    val isPinned: Boolean,
    val isOwnedByMe: Boolean,
    val botId: String?,
    val canOpenTerminal: Boolean,
    val lastMessagePreview: String,
    val updatedEpochMs: Long,
    val childrenTotal: Int,
    val childrenRunning: Int,
    val childrenNeedsYou: Int,
    val childrenFailed: Int,
    val threadStatus: String?,
    val isSettled: Boolean,
    val restsWhenIdle: Boolean,
    val snoozedUntilEpochMs: Long?,
    val providerId: String?,
    val pullRequestState: String?,
    val pullRequestNumber: Int?,
    val externalJob: ExternalJobRef?,
) {
    fun toJson(): JSONObject = JSONObject().apply {
        put("id", id)
        put("title", title)
        if (projectName.isNotEmpty()) put("projectName", projectName)
        if (environmentName.isNotEmpty()) put("environmentName", environmentName)
        if (environmentId.isNotEmpty()) put("environmentId", environmentId)
        if (updatedRelativeLabel.isNotEmpty()) put("updatedRelativeLabel", updatedRelativeLabel)
        if (unreadCount > 0) put("unreadCount", unreadCount)
        if (needsAttention) put("needsAttention", true)
        if (isRunning) put("isRunning", true)
        if (isPinned) put("isPinned", true)
        if (!isOwnedByMe) put("isOwnedByMe", false)
        botId?.let { put("botId", it) }
        if (canOpenTerminal) put("canOpenTerminal", true)
        if (lastMessagePreview.isNotEmpty()) put("lastMessagePreview", lastMessagePreview)
        if (updatedEpochMs > 0L) put("updatedEpochMs", updatedEpochMs)
        if (childrenTotal > 0) put("childrenTotal", childrenTotal)
        if (childrenRunning > 0) put("childrenRunning", childrenRunning)
        if (childrenNeedsYou > 0) put("childrenNeedsYou", childrenNeedsYou)
        if (childrenFailed > 0) put("childrenFailed", childrenFailed)
        threadStatus?.let { put("threadStatus", it) }
        if (isSettled) put("isSettled", true)
        put("restsWhenIdle", restsWhenIdle)
        snoozedUntilEpochMs?.let { put("snoozedUntilEpochMs", it) }
        providerId?.let { put("providerId", it) }
        pullRequestState?.let { put("pullRequestState", it) }
        pullRequestNumber?.let { put("pullRequestNumber", it) }
        externalJob?.let { put("externalJobId", it.jobId).put("externalJobEnvironmentId", it.environmentId) }
    }

    fun toThreadSummary(nowMs: Long, fallbackEnvName: String): ThreadSummary {
        val status = threadStatus?.let { name -> ThreadListStatus.entries.firstOrNull { it.name == name } }
        val prState = pullRequestState?.let { name -> PullRequestBadgeState.entries.firstOrNull { it.name == name } }
        val relative = if (updatedEpochMs > 0L) {
            LiveGoatCoreClientProjections.formatRelativeTime(updatedEpochMs, nowMs)
        } else {
            updatedRelativeLabel
        }
        return ThreadSummary(
            id = id,
            title = title,
            projectName = projectName,
            environmentName = environmentName.ifEmpty { fallbackEnvName },
            updatedRelativeLabel = relative,
            unreadCount = unreadCount.coerceAtLeast(0),
            needsAttention = needsAttention,
            isRunning = isRunning,
            pullRequestState = prState,
            pullRequestNumber = pullRequestNumber,
            environmentId = environmentId,
            isPinned = isPinned,
            isArchived = false,
            isOwnedByMe = isOwnedByMe,
            botId = botId,
            canOpenTerminal = canOpenTerminal,
            lastMessagePreview = lastMessagePreview,
            updatedEpochMs = updatedEpochMs,
            childrenTotal = childrenTotal.coerceAtLeast(0),
            childrenRunning = childrenRunning.coerceAtLeast(0),
            childrenNeedsYou = childrenNeedsYou.coerceAtLeast(0),
            childrenFailed = childrenFailed.coerceAtLeast(0),
            threadStatus = status,
            isSettled = isSettled,
            restsWhenIdle = restsWhenIdle,
            snoozedUntilEpochMs = snoozedUntilEpochMs,
            providerId = providerId,
            externalJob = externalJob,
        )
    }

    companion object {
        fun fromJson(obj: JSONObject): HotShellCardRecord? {
            val id = obj.optString("id", "").trim()
            if (id.isEmpty()) return null
            val title = obj.optString("title", "").trim().ifEmpty { "Untitled thread" }
            return HotShellCardRecord(
                id = id,
                title = title.take(MAX_TITLE_CHARS),
                projectName = obj.optString("projectName", "").take(MAX_PROJECT_CHARS),
                environmentName = obj.optString("environmentName", "").take(MAX_NAME_CHARS),
                environmentId = obj.optString("environmentId", "").trim(),
                updatedRelativeLabel = obj.optString("updatedRelativeLabel", ""),
                unreadCount = obj.optInt("unreadCount", 0).coerceAtLeast(0),
                needsAttention = obj.optBoolean("needsAttention", false),
                isRunning = obj.optBoolean("isRunning", false),
                isPinned = obj.optBoolean("isPinned", false),
                isOwnedByMe = obj.optBoolean("isOwnedByMe", true),
                botId = obj.optString("botId", "").takeIf { it.isNotBlank() && !obj.isNull("botId") },
                canOpenTerminal = obj.optBoolean("canOpenTerminal", false),
                lastMessagePreview = obj.optString("lastMessagePreview", "").take(MAX_PREVIEW_CHARS),
                updatedEpochMs = obj.optLong("updatedEpochMs", 0L).coerceAtLeast(0L),
                childrenTotal = obj.optInt("childrenTotal", 0).coerceAtLeast(0),
                childrenRunning = obj.optInt("childrenRunning", 0).coerceAtLeast(0),
                childrenNeedsYou = obj.optInt("childrenNeedsYou", 0).coerceAtLeast(0),
                childrenFailed = obj.optInt("childrenFailed", 0).coerceAtLeast(0),
                threadStatus = obj.optString("threadStatus", "").takeIf { it.isNotBlank() && !obj.isNull("threadStatus") },
                isSettled = obj.optBoolean("isSettled", false),
                restsWhenIdle = obj.optBoolean("restsWhenIdle", true),
                snoozedUntilEpochMs = obj.optLong("snoozedUntilEpochMs", 0L).takeIf { it > 0L },
                providerId = obj.optString("providerId", "").takeIf { it.isNotBlank() && !obj.isNull("providerId") },
                pullRequestState = obj.optString("pullRequestState", "").takeIf { it.isNotBlank() && !obj.isNull("pullRequestState") },
                pullRequestNumber = obj.optInt("pullRequestNumber", 0).takeIf { it > 0 },
                externalJob = obj.optString("externalJobId").ifBlank { null }?.let { ExternalJobRef(obj.optString("externalJobEnvironmentId"), it) },
            )
        }
    }
}

private const val MAX_TITLE_CHARS: Int = 120
private const val MAX_PROJECT_CHARS: Int = 64
private const val MAX_NAME_CHARS: Int = 48
private const val MAX_PREVIEW_CHARS: Int = 200
private const val MAX_ENDPOINT_CHARS: Int = 128

/**
 * Lightweight L1 cold-start shell snapshot (`B18-PERF-02`): top 200 prioritized root thread cards
 * plus up to 30 machines, compacted to <= 512 KiB UTF-8 JSON so cold launch paints real cached
 * Threads List before `.so` / Keystore / SQLite live client hydration completes.
 */
internal data class HotShellDiskSnapshot(
    val schemaVersion: Int = SCHEMA_VERSION,
    val savedAtMs: Long,
    val activeEnvironmentName: String?,
    val needsYouCount: Int,
    val hosts: List<HotShellHostRecord>,
    val cards: List<HotShellCardRecord>,
) {
    fun toJsonString(): String = JSONObject().apply {
        put("schemaVersion", schemaVersion)
        put("savedAtMs", savedAtMs)
        activeEnvironmentName?.takeIf { it.isNotBlank() }?.let { put("activeEnvironmentName", it) }
        put("needsYouCount", needsYouCount.coerceAtLeast(0))
        put("hosts", JSONArray().apply { hosts.forEach { put(it.toJson()) } })
        put("cards", JSONArray().apply { cards.forEach { put(it.toJson()) } })
    }.toString()

    /** Multi-pass compaction guaranteeing encoded UTF-8 payload stays <= [maxBytes]. */
    fun compactedJson(maxBytes: Int = MAX_BYTES): Pair<HotShellDiskSnapshot, String> {
        val budget = maxBytes.coerceAtLeast(512)
        var candidate = copy(
            hosts = hosts.take(MAX_HOSTS),
            cards = cards.take(MAX_CARDS),
        )
        var json = candidate.toJsonString()
        if (LiveGoatCoreClientCardsPolicy.utf8ByteLength(json) <= budget) return candidate to json

        // Pass 1: strip optional message previews.
        candidate = candidate.copy(cards = candidate.cards.map { it.copy(lastMessagePreview = "") })
        json = candidate.toJsonString()
        if (LiveGoatCoreClientCardsPolicy.utf8ByteLength(json) <= budget) return candidate to json

        // Pass 2: halve lower-priority cards until within budget.
        while (candidate.cards.isNotEmpty() && LiveGoatCoreClientCardsPolicy.utf8ByteLength(json) > budget) {
            candidate = candidate.copy(cards = candidate.cards.take(candidate.cards.size / 2))
            json = candidate.toJsonString()
        }
        if (LiveGoatCoreClientCardsPolicy.utf8ByteLength(json) <= budget) return candidate to json

        // Pass 3: trim hosts.
        while (candidate.hosts.isNotEmpty() && LiveGoatCoreClientCardsPolicy.utf8ByteLength(json) > budget) {
            candidate = candidate.copy(hosts = candidate.hosts.take(candidate.hosts.size / 2))
            json = candidate.toJsonString()
        }
        return candidate to json
    }

    fun toColdWorkspaceSnapshot(nowMs: Long = System.currentTimeMillis()): WorkspaceSnapshot? {
        if (hosts.isEmpty() && cards.isEmpty()) return null
        val projectedHosts = hosts.map { it.toHostConnectionSummary() }
        val hostNamesById = projectedHosts.associate { it.id to it.name }
        val projectedThreads = cards.map { card ->
            card.toThreadSummary(
                nowMs = nowMs,
                fallbackEnvName = hostNamesById[card.environmentId] ?: card.environmentId,
            )
        }
        val activeName = activeEnvironmentName?.takeIf { it.isNotBlank() }
            ?: projectedHosts.firstOrNull { it.isActive }?.name
            ?: projectedHosts.firstOrNull()?.name
        return WorkspaceSnapshot(
            connectionState = CoreConnectionState.Connecting(activeName ?: "GOAT"),
            activeEnvironmentName = activeName,
            accountInitial = "G",
            needsYouCount = needsYouCount.coerceAtLeast(0),
            bots = emptyList(),
            threads = projectedThreads,
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = projectedHosts,
            cacheSummary = ClientCacheSummary(
                cachedThreadsCount = projectedThreads.size,
                durableMetadataPreserved = true,
            ),
            isOffline = false,
            isLoading = false,
        )
    }

    companion object {
        const val SCHEMA_VERSION: Int = 1
        const val MAX_CARDS: Int = 200
        const val MAX_HOSTS: Int = 30

        /** Room for [MAX_CARDS] cards and [MAX_HOSTS] machines whose texts are all Korean, at three bytes a character. */
        const val MAX_BYTES: Int = 512 * 1024
        const val FILE_NAME: String = "goat-hot-shell-v1.json"

        fun fromWorkspace(snapshot: WorkspaceSnapshot, nowMs: Long): HotShellDiskSnapshot? {
            val orderedHosts = snapshot.hosts
                .sortedByDescending { it.isActive }
                .take(MAX_HOSTS)
                .map { h ->
                    HotShellHostRecord(
                        id = h.id,
                        name = h.name.take(MAX_NAME_CHARS),
                        routeKind = h.routeKind.name,
                        endpointSummary = h.endpointSummary.take(MAX_ENDPOINT_CHARS),
                        isActive = h.isActive,
                        activeThreadCount = h.activeThreadCount.coerceAtLeast(0),
                    )
                }
            val prioritizedRootCards = snapshot.threads
                .asSequence()
                .filter { !it.isArchived && it.parentThreadId.isNullOrBlank() }
                .sortedWith(compareBy<ThreadSummary>(::cardPriority).thenByDescending { it.updatedEpochMs })
                .take(MAX_CARDS)
                .map { t ->
                    HotShellCardRecord(
                        id = t.id,
                        title = t.title.take(MAX_TITLE_CHARS),
                        projectName = t.projectName.take(MAX_PROJECT_CHARS),
                        environmentName = t.environmentName.take(MAX_NAME_CHARS),
                        environmentId = t.environmentId,
                        updatedRelativeLabel = t.updatedRelativeLabel,
                        unreadCount = t.unreadCount.coerceAtLeast(0),
                        needsAttention = t.needsAttention,
                        isRunning = t.isRunning,
                        isPinned = t.isPinned,
                        isOwnedByMe = t.isOwnedByMe,
                        botId = t.botId,
                        canOpenTerminal = t.canOpenTerminal,
                        lastMessagePreview = t.lastMessagePreview.take(MAX_PREVIEW_CHARS),
                        updatedEpochMs = t.updatedEpochMs,
                        childrenTotal = t.childrenTotal.coerceAtLeast(0),
                        childrenRunning = t.childrenRunning.coerceAtLeast(0),
                        childrenNeedsYou = t.childrenNeedsYou.coerceAtLeast(0),
                        childrenFailed = t.childrenFailed.coerceAtLeast(0),
                        threadStatus = t.threadStatus?.name,
                        isSettled = t.isSettled,
                        restsWhenIdle = t.restsWhenIdle,
                        snoozedUntilEpochMs = t.snoozedUntilEpochMs,
                        providerId = t.providerId,
                        pullRequestState = t.pullRequestState?.name,
                        pullRequestNumber = t.pullRequestNumber,
                        externalJob = t.externalJob,
                    )
                }
                .toList()
            if (orderedHosts.isEmpty() && prioritizedRootCards.isEmpty()) return null
            return HotShellDiskSnapshot(
                schemaVersion = SCHEMA_VERSION,
                savedAtMs = nowMs,
                activeEnvironmentName = snapshot.activeEnvironmentName?.take(MAX_NAME_CHARS),
                needsYouCount = snapshot.needsYouCount.coerceAtLeast(0),
                hosts = orderedHosts,
                cards = prioritizedRootCards,
            )
        }

        private fun cardPriority(t: ThreadSummary): Int = when {
            t.isPinned -> 0
            t.needsAttention || t.threadStatus in ATTENTION_STATUSES -> 1
            t.isRunning || t.threadStatus == ThreadListStatus.WORKING -> 2
            else -> 3
        }

        private val ATTENTION_STATUSES = setOf(
            ThreadListStatus.APPROVAL,
            ThreadListStatus.INPUT,
            ThreadListStatus.REQUEST,
            ThreadListStatus.WAITING,
        )

        fun fromJsonString(raw: String): HotShellDiskSnapshot? {
            if (raw.isBlank()) return null
            val root = runCatching { JSONObject(raw) }.getOrNull() ?: return null
            if (root.optInt("schemaVersion", -1) != SCHEMA_VERSION) return null
            val hostsArr = root.optJSONArray("hosts")
            val hosts = buildList {
                if (hostsArr != null) {
                    val limit = minOf(hostsArr.length(), MAX_HOSTS)
                    for (i in 0 until limit) {
                        hostsArr.optJSONObject(i)?.let(HotShellHostRecord::fromJson)?.let(::add)
                    }
                }
            }
            val cardsArr = root.optJSONArray("cards")
            val cards = buildList {
                if (cardsArr != null) {
                    val limit = minOf(cardsArr.length(), MAX_CARDS)
                    for (i in 0 until limit) {
                        cardsArr.optJSONObject(i)?.let(HotShellCardRecord::fromJson)?.let(::add)
                    }
                }
            }
            if (hosts.isEmpty() && cards.isEmpty()) return null
            return HotShellDiskSnapshot(
                schemaVersion = SCHEMA_VERSION,
                savedAtMs = root.optLong("savedAtMs", 0L).coerceAtLeast(0L),
                activeEnvironmentName = root.optString("activeEnvironmentName", "")
                    .takeIf { it.isNotBlank() && !root.isNull("activeEnvironmentName") },
                needsYouCount = root.optInt("needsYouCount", 0).coerceAtLeast(0),
                hosts = hosts,
                cards = cards,
            )
        }
    }
}

/**
 * Atomic, zero-reflection, zero-SQLite disk store for [HotShellDiskSnapshot] living in
 * `context.noBackupFilesDir/goat-hot-shell-v1.json`.
 */
internal class HotShellDiskSnapshotStore(
    private val fileProvider: () -> File?,
    private val clockMs: () -> Long = System::currentTimeMillis,
) {
    constructor(
        file: File?,
        clockMs: () -> Long = System::currentTimeMillis,
    ) : this(fileProvider = { file }, clockMs = clockMs)

    private val ioLock = Any()

    fun loadSync(): HotShellDiskSnapshot? = synchronized(ioLock) {
        val target = fileProvider() ?: return null
        if (!target.isFile) return null
        if (target.length() > HotShellDiskSnapshot.MAX_BYTES * 2L) return null
        val text = runCatching { target.readText(StandardCharsets.UTF_8) }.getOrNull() ?: return null
        HotShellDiskSnapshot.fromJsonString(text)
    }

    fun saveSync(snapshot: HotShellDiskSnapshot): Boolean = synchronized(ioLock) {
        val target = fileProvider() ?: return false
        val (_, json) = snapshot.compactedJson()
        runCatching {
            target.parentFile?.mkdirs()
            val tmp = File(target.parentFile, "${target.name}.tmp")
            tmp.writeText(json, StandardCharsets.UTF_8)
            if (!tmp.renameTo(target)) {
                target.writeText(json, StandardCharsets.UTF_8)
                tmp.delete()
            }
            true
        }.getOrDefault(false)
    }

    fun saveFromWorkspaceSync(workspace: WorkspaceSnapshot): Boolean {
        val snap = HotShellDiskSnapshot.fromWorkspace(workspace, clockMs())
        return if (snap == null) {
            clearSync()
            false
        } else {
            saveSync(snap)
        }
    }

    fun clearSync() {
        synchronized(ioLock) {
            val target = fileProvider() ?: return
            runCatching {
                target.delete()
                File(target.parentFile, "${target.name}.tmp").delete()
            }
        }
    }

    companion object {
        /** Defers `context.noBackupFilesDir` evaluation until background IO to avoid main-thread disk syscalls. */
        fun forContext(context: Context, clockMs: () -> Long = System::currentTimeMillis): HotShellDiskSnapshotStore {
            val appCtx = context.applicationContext ?: context
            return HotShellDiskSnapshotStore(
                fileProvider = { File(appCtx.noBackupFilesDir, HotShellDiskSnapshot.FILE_NAME) },
                clockMs = clockMs,
            )
        }
    }
}

/**
 * Coordinates cold-start L1 hot-shell snapshot preload (off main thread, BEFORE `.so`/Keystore/SQLite
 * live client hydration) and debounced/background disk persistence from the live [GoatCoreClient].
 */
internal class HotShellColdStartCoordinator(
    private val store: HotShellDiskSnapshotStore,
    private val clockMs: () -> Long = System::currentTimeMillis,
    private val saveDebounceMs: Long = DEFAULT_SAVE_DEBOUNCE_MS,
) {
    private val _hotShellWorkspace = MutableStateFlow<WorkspaceSnapshot?>(null)
    val hotShellWorkspace: StateFlow<WorkspaceSnapshot?> = _hotShellWorkspace.asStateFlow()

    private val preloadStarted = AtomicBoolean(false)
    private val preloaded = Job()
    private val liveSuperseded = AtomicBoolean(false)
    private val stateLock = Any()
    private var collectorJob: Job? = null
    private var saveJob: Job? = null
    @Volatile private var latestLiveWorkspace: WorkspaceSnapshot? = null
    @Volatile private var lastPersistedWorkspace: WorkspaceSnapshot? = null
    @Volatile private var attachedScope: CoroutineScope? = null
    @Volatile private var attachedDispatcher: CoroutineDispatcher = Dispatchers.IO

    val lifecycleParticipant: GoatLifecycleParticipant = object : GoatLifecycleParticipant {
        override fun willResignActive() = Unit
        override fun didEnterBackground() {
            flushPendingToDiskAsync()
        }
        override fun willEnterForeground() = Unit
        override fun didBecomeActive() = Unit
    }

    fun preloadAsync(scope: CoroutineScope, dispatcher: CoroutineDispatcher = Dispatchers.IO) {
        if (!preloadStarted.compareAndSet(false, true)) return
        scope.launch(dispatcher) {
            try {
                val loaded = store.loadSync()?.toColdWorkspaceSnapshot(clockMs()) ?: return@launch
                if (!liveSuperseded.get()) {
                    _hotShellWorkspace.value = loaded
                }
            } finally {
                preloaded.complete()
            }
        }
    }

    fun attachLiveClient(
        client: GoatCoreClient,
        scope: CoroutineScope,
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
        /** What the person sees, with the saved threads in it. Asked for once those were read. While the computers are read it also has the saved threads that have not come yet. */
        shown: () -> StateFlow<WorkspaceSnapshot> = { client.workspace },
    ) {
        attachedScope = scope
        attachedDispatcher = dispatcher
        synchronized(stateLock) {
            collectorJob?.cancel()
            collectorJob = scope.launch(dispatcher) {
                // Before the saved list is read, the live one can be a part of it, and must not take its place.
                if (preloadStarted.get()) preloaded.join()
                shown().collect { ws ->
                    onLiveWorkspaceSnapshot(ws, scope, dispatcher)
                }
            }
        }
    }

    private fun onLiveWorkspaceSnapshot(
        ws: WorkspaceSnapshot,
        scope: CoroutineScope,
        dispatcher: CoroutineDispatcher,
    ) {
        // Only persist authoritative live data (non-empty threads or a Connected host).
        // Never let initial Disconnected/Connecting/Error empty snapshots erase cached L1 cards on disk.
        val isAuthoritativeLive = ws.threads.isNotEmpty() ||
            ws.connectionState is CoreConnectionState.Connected
        if (!isAuthoritativeLive) return
        liveSuperseded.set(true)
        synchronized(stateLock) {
            if (ws == latestLiveWorkspace) return
            latestLiveWorkspace = ws
            saveJob?.cancel()
            saveJob = scope.launch(dispatcher) {
                if (saveDebounceMs > 0L) delay(saveDebounceMs)
                persistWorkspaceIfDirty(ws)
            }
        }
    }

    fun flushPendingToDiskAsync() {
        val ws = synchronized(stateLock) {
            val pending = latestLiveWorkspace
            if (pending == null || pending == lastPersistedWorkspace) return
            saveJob?.cancel()
            saveJob = null
            pending
        }
        val scope = attachedScope ?: return
        scope.launch(attachedDispatcher) {
            persistWorkspaceIfDirty(ws)
        }
    }

    fun clearAsync(scope: CoroutineScope, dispatcher: CoroutineDispatcher = Dispatchers.IO) {
        liveSuperseded.set(true)
        _hotShellWorkspace.value = null
        synchronized(stateLock) {
            latestLiveWorkspace = null
            lastPersistedWorkspace = null
            saveJob?.cancel()
            saveJob = null
        }
        scope.launch(dispatcher) {
            store.clearSync()
        }
    }

    private fun persistWorkspaceIfDirty(ws: WorkspaceSnapshot) {
        if (ws == lastPersistedWorkspace) return
        if (ws.connectionState is CoreConnectionState.Connected && ws.threads.isEmpty() && ws.hosts.isEmpty()) {
            store.clearSync()
            lastPersistedWorkspace = ws
        } else if (ws.threads.isNotEmpty() || ws.connectionState is CoreConnectionState.Connected) {
            store.saveFromWorkspaceSync(ws)
            lastPersistedWorkspace = ws
        }
    }

    companion object {
        const val DEFAULT_SAVE_DEBOUNCE_MS: Long = 1_500L

        fun forContext(context: Context, clockMs: () -> Long = System::currentTimeMillis): HotShellColdStartCoordinator =
            HotShellColdStartCoordinator(HotShellDiskSnapshotStore.forContext(context, clockMs), clockMs)
    }
}
