package si.goat.mobile.features.liveview.overlay

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.lang.ref.WeakReference
import si.goat.mobile.core.rpc.ThreadItemIds
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.liveview.LiveViewHostRpc
import java.util.Locale
import java.util.UUID
import si.goat.mobile.features.threads.find.HistoryHitSource
import si.goat.mobile.features.threads.find.HistorySearchClient
import si.goat.mobile.features.threads.find.HistorySearchHit
import si.goat.mobile.features.threads.find.HistorySearchRequest
import si.goat.mobile.features.threads.find.HistorySearchResult
import si.goat.mobile.features.threads.find.HistorySearchScope
import si.goat.mobile.features.liveview.remotebrowser.AutomationActivity
import si.goat.mobile.features.liveview.remotebrowser.AutomationFeedEntry
import si.goat.mobile.features.liveview.remotebrowser.ComputerUseStopClient
import si.goat.mobile.features.threads.board.MobileWireBoardProjector
import si.goat.mobile.features.voice.HostVoiceWavTranscriber
import si.goat.mobile.features.voice.VoiceTranscriber
import java.util.concurrent.ConcurrentHashMap

/**
 * Live [Wave11FServices] backed by [GoatCoreClient] so `LiveGoatCoreClient` and every wrapper around it
 * expose `ThreadBrowserPreview`, `ThreadDevicePreview`, `HistorySearchClient`, and
 * `ComputerUseStopClient` instead of falling back to [Wave11FServices.None]. Pass the outermost client:
 * it forwards calls and registers frame listeners even while startup still gates the live client.
 */
internal fun liveWave11FServices(coreClient: GoatCoreClient): Wave11FServices {
    val threadServices = LiveWave11FThreadServices(coreClient)
    val browserSource = LiveRemoteBrowserSource(coreClient, threadServices)
    val deviceSource = LiveDevicePreviewSource(coreClient)
    return Wave11FServices(
        remoteBrowserSource = browserSource,
        devicePreviewSource = deviceSource,
        thread = threadServices,
    ).also { threadServices.services = it }
}

/** More threads than stay subscribed at once, which is 8 for each computer. */
private const val MAX_KEPT_THREADS = 256


internal class LiveWave11FThreadServices(
    private val coreClient: GoatCoreClient,
) : Wave11FThreadServices, AutoCloseable {
    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc
    private val browserTabLists = RecentByKey<LiveBrowserTabs>(MAX_KEPT_THREADS)
    private val emergencyStops = ConcurrentHashMap<String, MutableStateFlow<Boolean?>>()
    private val clearedAutomationDetailByKey = ConcurrentHashMap<String, WeakReference<si.goat.mobile.features.threads.ThreadDetailSnapshot>>()
    private val automationSignalVersion = MutableStateFlow(0L)
    private val boardFlows = RecentByKey<MutableStateFlow<Wave11FBoardBinding?>>(MAX_KEPT_THREADS)
    private val boardBindingsById = RecentByKey<RustProjectedThreadBoardBinding>(MAX_KEPT_THREADS)

    /** Guards the two below. */
    private val boardLock = Any()

    /** The lookups under way, by thread. A lookup that no longer stands here was closed and shows nothing. */
    private val boardLookups = HashMap<String, CoroutineScope>()
    private var boardUpdates: AutoCloseable? = null

    /** The client's listeners hold this object, and through it the services, for as long as the client lives. */
    internal var services: Wave11FServices? = null

    init {
        // A connected host does not repeat that computer use was stopped, and only this phone knows which tabs it closed.
        liveRpc?.let { rpc ->
            rpc.registerBrowserTabOwnerListener(::onBrowserTabOwnerFrame)
            rpc.registerComputerUseStateListener(::onComputerUseStateFrame)
        }
    }

    /** Ends the board work. [board] starts it again. */
    override fun close() {
        val (lookups, updates) = synchronized(boardLock) {
            (boardLookups.values.toList() to boardUpdates).also {
                boardLookups.clear()
                boardUpdates = null
                boardFlows.clear()
                boardBindingsById.clear()
            }
        }
        lookups.forEach { it.cancel() }
        updates?.close()
    }

    private fun threadFlowKey(environmentId: String, threadId: String): String {
        val rawTid = HostScopedThreadId.parse(threadId, environmentId).threadId
        return "${environmentId.trim()}::$rawTid"
    }

    private fun scopedThreadKey(environmentId: String, threadId: String): String =
        if (environmentId.isNotBlank() && !threadId.contains("::")) {
            coreClient.threadKey(environmentId, threadId)
        } else {
            threadId
        }

    private fun tabsOf(environmentId: String, threadId: String): LiveBrowserTabs =
        browserTabLists.getOrPut(threadFlowKey(environmentId, threadId)) { LiveBrowserTabs() }

    /** The tabs this phone knows to be open. */
    override fun browserTabs(environmentId: String, threadId: String): StateFlow<List<Wave11FBrowserTab>> {
        val tabs = liveTabs(environmentId, threadId)
        return DerivedStateFlow(tabs, coreClient.workspace) { tabs.value.known }
    }

    /** Everything the host said about the thread's tabs, for the live view that shows one of them. */
    internal fun liveTabs(environmentId: String, threadId: String): StateFlow<LiveBrowserTabs.State> {
        // Rust hosts push `HostFrame::BrowserTabOwner` on the active `subscribe_thread` stream;
        // there is no separate `subscribe_browser_tab_owners` ClientFrame.
        val list = tabsOf(environmentId, threadId)
        val env = environmentId.trim()
        // The host owns the tabs: without a connection none of them is known to be open.
        return DerivedStateFlow(list.state, coreClient.workspace) {
            if (coreClient.workspace.value.hosts.any { it.id == env && !it.isOnline } && list.state.value.named.isNotEmpty()) list.clear()
            list.state.value
        }
    }

    /** Whether the person stopped computer use on this computer. Null until it says so. */
    internal fun emergencyStopped(environmentId: String): StateFlow<Boolean?> = emergencyStopOf(environmentId).asStateFlow()

    private fun emergencyStopOf(environmentId: String) = emergencyStops.computeIfAbsent(environmentId.trim()) { MutableStateFlow(null) }

    override fun automationFeed(environmentId: String, threadId: String): StateFlow<List<AutomationFeedEntry>> {
        val key = threadFlowKey(environmentId, threadId)
        val env = environmentId.trim()
        val threadFlow = coreClient.observeThread(scopedThreadKey(environmentId, threadId))
        return DerivedStateFlow(threadFlow, automationSignalVersion) { computeAutomationFeed(key, env, threadId, threadFlow.value) }
    }

    private fun computeAutomationFeed(
        flowKey: String,
        env: String,
        threadId: String,
        detail: si.goat.mobile.features.threads.ThreadDetailSnapshot?,
    ): List<AutomationFeedEntry> {
        if (emergencyStopOf(env).value == true) return emptyList()
        val clearedRef = clearedAutomationDetailByKey[flowKey]
        if (clearedRef != null) {
            val clearedDetail = clearedRef.get()
            if (clearedDetail != null && clearedDetail === detail) return emptyList()
            clearedAutomationDetailByKey.remove(flowKey, clearedRef)
        }
        return projectThreadAutomationFeed(detail, threadId)
    }

    internal fun recordBrowserTabOpen(environmentId: String, threadId: String, tabId: String, machine: String?) {
        val cleanTabId = tabId.trim()
        if (cleanTabId.isNotEmpty()) tabsOf(environmentId, threadId).opened(cleanTabId, machine)
    }

    internal fun recordBrowserTabClosed(environmentId: String, threadId: String, tabId: String) {
        val cleanTabId = tabId.trim()
        if (cleanTabId.isNotEmpty()) tabsOf(environmentId, threadId).closed(cleanTabId)
    }

    /** Applies what the host says about the thread's tabs, and the error that announces a new list of them. */
    internal fun onBrowserTabOwnerFrame(environmentId: String, root: JSONObject) {
        if (root.optString("type") == "error") {
            val subId = root.optString("subId", "").trim()
            if (root.optString("code") == OWNER_STREAM_LAGGED && subId.isNotEmpty()) {
                val prefix = "${environmentId.trim()}::"
                browserTabLists.entries().firstOrNull { (key, tabs) -> key.startsWith(prefix) && tabs.restartList(subId) }
            }
            return
        }
        val threadId = root.optString("threadId", "").trim().ifEmpty { return }
        tabsOf(environmentId, threadId).accept(root)
    }

    /**
     * Applies host-wide Rust `HostFrame::ComputerUseState`
     * (`{ type: "computer_use_state", emergencyStopped: bool, reason?: string, stoppedAt?: u64 }`,
     * `crates/goat2-contracts/src/subscribe/host_frame_vcs_runtime.rs:383-405`).
     */
    internal fun onComputerUseStateFrame(environmentId: String, root: JSONObject) {
        val env = environmentId.trim()
        if (env.isEmpty()) return
        val emergencyStopped = root.optBoolean("emergencyStopped", false)
        emergencyStopOf(env).value = emergencyStopped
        automationSignalVersion.update { it + 1L }
    }

    internal fun clearAutomationFeed(environmentId: String, threadId: String) {
        val key = threadFlowKey(environmentId, threadId)
        val currentDetail = coreClient.observeThread(scopedThreadKey(environmentId, threadId)).value
        if (currentDetail != null) {
            if (clearedAutomationDetailByKey.size >= 64) {
                clearedAutomationDetailByKey.entries.removeIf { it.value.get() == null }
            }
            clearedAutomationDetailByKey[key] = WeakReference(currentDetail)
        }
        automationSignalVersion.update { it + 1L }
    }

    /** Dispatches an inbound `board_update` frame projected once via Rust `mobile_wire_ffi` (`RS-9`). */
    internal fun onBoardUpdateFrame(frame: JSONObject) {
        val projected = MobileWireBoardProjector.projectBoardUpdate(
            rawJson = frame.toString(),
            expectedMachineNodeId = null,
            enforceMachineScope = false,
        ) ?: return
        val boardId = projected.boardId.ifEmpty { frame.optString("boardId", "").trim() }
        if (boardId.isEmpty()) return
        for ((_, binding) in boardBindingsById.entries()) {
            if (binding.boardId == boardId && binding.remoteMachineNodeId == projected.machineNodeId) {
                binding.applyProjectedUpdate(projected)
            }
        }
    }

    override val computerUseStop: ComputerUseStopClient = ComputerUseStopClient { environmentId, machine, threadId, reason ->
        // P0-25 / S9-01: Dispatch canonical stop_computer_use (even when threadId is null).
        val rpc = liveRpc ?: return@ComputerUseStopClient
        val target = if (!threadId.isNullOrBlank()) {
            decodeWave11FRemoteTarget(threadId, fallbackEnvironmentId = environmentId, hosts = coreClient.workspace.value.hosts)
        } else {
            null
        }
        val transportEnv = target?.transportEnvironmentId ?: environmentId.trim().ifEmpty { null }
        val machineRef = target?.machineRefJson ?: machine?.takeIf { it.nodeId.isNotBlank() }?.let { m ->
            val node = m.nodeId.trim()
            val name = m.name.trim().ifEmpty { coreClient.workspace.value.hosts.firstOrNull { it.id == node }?.name ?: node }
            JSONObject().put("nodeId", node).put("name", name)
        }
        val params = JSONObject().apply {
            sanitizeControlReason(reason)?.let { put("reason", it) }
            machineRef?.let { put("machine", it) }
        }
        val res = rpc.performLiveViewRpc(
            transportEnv,
            "stop_computer_use",
            params,
            "crq-${UUID.randomUUID()}",
        )
        if (res is CoreValueResult.Failure) error(res.message)
        if (!threadId.isNullOrBlank()) {
            clearAutomationFeed(environmentId, threadId)
        }
    }

    override fun board(environmentId: String, threadId: String): StateFlow<Wave11FBoardBinding?> {
        val key = threadFlowKey(environmentId, threadId)
        val rpc = liveRpc
        val (flow, lookup) = synchronized(boardLock) {
            if (rpc != null && boardUpdates == null) boardUpdates = rpc.registerBoardUpdateListener(::onBoardUpdateFrame)
            val flow = boardFlows.getOrPut(key) { MutableStateFlow(null) }
            val lookup = if (rpc == null || flow.value != null || key in boardLookups) null else CoroutineScope(SupervisorJob() + rpc.liveViewDispatcher)
            lookup?.let { boardLookups[key] = it }
            flow to lookup
        }
        if (rpc != null) lookup?.launch {
            try {
                val target = decodeWave11FRemoteTarget(
                    threadId = threadId,
                    fallbackEnvironmentId = environmentId,
                    hosts = coreClient.workspace.value.hosts,
                )
                lookUpBoard(rpc, target, flow) { boardLookups[key] === lookup }
            } finally {
                synchronized(boardLock) { if (boardLookups[key] === lookup) boardLookups.remove(key) }
                lookup.cancel()
            }
        }
        return flow.asStateFlow()
    }

    private suspend fun lookUpBoard(
        rpc: LiveViewHostRpc,
        target: Wave11FRemoteTarget,
        flow: MutableStateFlow<Wave11FBoardBinding?>,
        isWanted: () -> Boolean,
    ) {
        val action = JSONObject()
            .put("action", "list_for_thread")
            .put("threadId", target.rawThreadId)
        val params = JSONObject().apply {
            put("action", action)
            target.machineRefJson?.let { put("machine", it) }
        }
        val res = rpc.performLiveViewRpc(
            target.transportEnvironmentId,
            "board_action",
            params,
            "crq-${UUID.randomUUID()}",
        )
        if (res !is CoreValueResult.Success) return
        val root = runCatching { JSONObject(res.value) }.getOrNull() ?: return
        val boardAction = root.optJSONObject("boardAction")
            ?: root.optJSONObject("value")?.optJSONObject("boardAction")
            ?: root
        val resultObj = boardAction.optJSONObject("result") ?: boardAction
        val boardsArr = resultObj.optJSONArray("boards")
        val firstBoard = boardsArr?.optJSONObject(0)
        val summaryObj = firstBoard?.optJSONObject("summary") ?: firstBoard
        val summaryMeta = MobileWireBoardProjector.decodeSummaryMeta(summaryObj)
        val boardId = summaryMeta?.boardId.orEmpty()
        if (boardId.isEmpty()) return
        val bindingKey = "${target.transportEnvironmentId.orEmpty()}::${target.remoteNodeId.orEmpty()}::$boardId"
        val binding = synchronized(boardLock) {
            if (!isWanted()) return
            boardBindingsById.getOrPut(bindingKey) {
                RustProjectedThreadBoardBinding(
                    boardId = boardId,
                    coreClient = coreClient,
                    target = target,
                    initialSummary = summaryMeta,
                )
            }
        }
        if (summaryMeta != null) {
            binding.applySummaryMeta(summaryMeta)
        }
        flow.value = binding
    }

    override val historySearch: HistorySearchClient = HistorySearchClient { request: HistorySearchRequest ->
        val hosts = coreClient.workspace.value.hosts
        val hostNamesById = hosts.associate { it.id to it.name }
        val target = decodeWave11FRemoteTarget(request.threadId, hosts = hosts)
        val trimmedQuery = request.query.trim().take(200)
        if (trimmedQuery.codePointCount(0, trimmedQuery.length) < 2) {
            return@HistorySearchClient HistorySearchResult(hits = emptyList(), localOnly = false)
        }

        val rpc = liveRpc
        // P1-18: Wire real `find_in_thread` for single-thread scope first.
        if (request.scope == HistorySearchScope.THREAD && rpc != null && target.rawThreadId.isNotEmpty()) {
            val findParams = JSONObject().apply {
                put("threadId", target.rawThreadId)
                put("query", trimmedQuery)
                put("includeInherited", true)
                target.machineRefJson?.let { put("machine", it) }
            }
            val findRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "find_in_thread", findParams, null)
            if (findRes is CoreValueResult.Success) {
                val parsedHits = parseFindInThreadHits(
                    rawJson = findRes.value,
                    requestThreadId = request.threadId,
                    target = target,
                    hostNamesById = hostNamesById,
                )
                if (parsedHits != null) {
                    return@HistorySearchClient HistorySearchResult(hits = parsedHits, localOnly = false)
                }
            }
        }

        // S2-08: Send explicit `scope` and `threadId` on `search_threads` and preserve `environmentId`/`hostName`.
        if (rpc != null) {
            val searchTargets = when (request.scope) {
                HistorySearchScope.THREAD, HistorySearchScope.SUBTREE ->
                    listOfNotNull(target.transportEnvironmentId ?: hosts.firstOrNull { it.isActive }?.id ?: hosts.firstOrNull()?.id)
                HistorySearchScope.ALL -> hosts.map { it.id }.distinct()
            }
            val collected = ArrayList<HistorySearchHit>()
            var anySuccess = false
            var failure: String? = null
            var localOnly = false
            val titles = coreClient.workspace.value.threads.associate {
                HostScopedThreadId.parse(it.id, it.environmentId).threadId to it.title
            }
            for (envId in searchTargets) {
                val params = JSONObject().apply {
                    put("query", trimmedQuery)
                    put("limit", 30)
                    put("scope", request.scope.wireValue)
                    if (request.scope == HistorySearchScope.THREAD || request.scope == HistorySearchScope.SUBTREE) {
                        put("threadId", target.rawThreadId)
                    }
                }
                val res = rpc.performLiveViewRpc(envId, "search_threads", params, "crq-${UUID.randomUUID()}")
                if (res is CoreValueResult.Failure) failure = failure ?: res.message
                if (res !is CoreValueResult.Success) continue
                anySuccess = true
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: continue
                val wrapper = root.optJSONObject("searchThreads") ?: root
                if (wrapper.optBoolean("localOnly", false)) localOnly = true
                val arr = wrapper.optJSONArray("matches")
                    ?: wrapper.optJSONArray("hits")
                    ?: root.optJSONArray("matches")
                    ?: root.optJSONArray("hits")
                    ?: continue
                for (i in 0 until arr.length()) {
                    val h = arr.optJSONObject(i) ?: continue
                    val hitRawTid = h.optString("threadId", "").trim()
                    if (hitRawTid.isEmpty()) continue
                    val hitEnv = h.optString("host", "").trim().ifEmpty { envId }
                    val scopedTid = if (hitEnv == target.transportEnvironmentId) {
                        if (request.threadId.contains("::")) HostScopedThreadId.format(hitEnv, hitRawTid) else hitRawTid
                    } else {
                        HostScopedThreadId.format(hitEnv, hitRawTid)
                    }
                    collected.add(
                        HistorySearchHit(
                            threadId = scopedTid,
                            title = h.optString("title", "").trim().ifEmpty { titles[hitRawTid] ?: hitRawTid },
                            source = HistoryHitSource.fromWire(h.optString("source", "assistant")),
                            snippet = h.optString("snippet", ""),
                            messageId = h.optString("messageId", "").trim().ifEmpty { null }?.let { ThreadItemIds.wanted(it, h.turn()) },
                            messageCreatedAt = if (h.isNull("messageCreatedAt")) null else h.optString("messageCreatedAt", "").ifBlank { null },
                            hostName = hostNamesById[hitEnv],
                            environmentId = hitEnv.ifBlank { null },
                        ),
                    )
                }
            }
            // "No matches" would be wrong while a machine could not be searched. The call below hides such failures.
            if (collected.isEmpty()) failure?.let { throw HistorySearchFailedException(it) }
            if (anySuccess) {
                return@HistorySearchClient HistorySearchResult(hits = collected, localOnly = localOnly)
            }
        }

        // Fallback to GoatCoreClient.searchThreadMessages when LiveViewHostRpc is absent.
        val envs = hosts.map { it.id }
        val res = coreClient.searchThreadMessages(envs, request.query)
        when (res) {
            // The sheet shows a failed search with Retry; an empty result would read as "no matches".
            is CoreValueResult.Failure -> throw HistorySearchFailedException(res.message)
            is CoreValueResult.Success -> {
                val rawTarget = target.rawThreadId
                val titles = coreClient.workspace.value.threads.associate {
                    HostScopedThreadId.parse(it.id, it.environmentId).threadId to it.title
                }
                val hits = res.value
                    .filter { match ->
                        if (request.scope != HistorySearchScope.THREAD) return@filter true
                        val parsed = HostScopedThreadId.parse(match.threadId, match.environmentId)
                        parsed.threadId == rawTarget &&
                            (parsed.environmentId.isEmpty() || target.transportEnvironmentId == null || parsed.environmentId == target.transportEnvironmentId)
                    }
                    .map { match ->
                        val parsed = HostScopedThreadId.parse(match.threadId, match.environmentId)
                        val crossHost = parsed.environmentId.isNotEmpty() &&
                            parsed.environmentId != target.transportEnvironmentId
                        val scopedTid = if (parsed.environmentId.isNotEmpty() && (crossHost || request.threadId.contains("::"))) {
                            HostScopedThreadId.format(parsed.environmentId, parsed.threadId)
                        } else {
                            match.threadId
                        }
                        HistorySearchHit(
                            threadId = scopedTid,
                            title = titles[parsed.threadId] ?: parsed.threadId,
                            source = HistoryHitSource.fromWire(match.source),
                            snippet = match.snippet,
                            messageId = ThreadItemIds.wanted(match.messageId, match.runId),
                            messageCreatedAt = match.messageCreatedAt,
                            hostName = hostNamesById[parsed.environmentId],
                            environmentId = parsed.environmentId.ifBlank { null },
                        )
                    }
                HistorySearchResult(hits = hits, localOnly = false)
            }
        }
    }

    private fun parseFindInThreadHits(
        rawJson: String,
        requestThreadId: String,
        target: Wave11FRemoteTarget,
        hostNamesById: Map<String, String>,
    ): List<HistorySearchHit>? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        val wrapper = root.optJSONObject("threadFindMatches")
            ?: root.optJSONObject("findInThread")
            ?: root
        val arr = wrapper.optJSONArray("matches") ?: return null
        val threadSnap = coreClient.observeThread(requestThreadId).value
        val itemsById = threadSnap?.items.orEmpty().associateBy { it.id }
        val title = threadSnap?.title?.ifBlank { target.rawThreadId } ?: target.rawThreadId
        val hostName = target.remoteMachineName ?: target.transportEnvironmentId?.let { hostNamesById[it] }
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val m = arr.optJSONObject(i) ?: continue
                val entryId = ThreadItemIds.wanted(m.optString("entryId", "").trim(), m.turn())
                if (entryId.isEmpty()) continue
                val item = itemsById[ThreadItemIds.rowOf(HostScopedThreadId.parse(requestThreadId).threadId, entryId)]
                val source = when (item?.kind) {
                    si.goat.mobile.features.threads.ThreadMessageKind.USER -> HistoryHitSource.USER
                    else -> HistoryHitSource.ASSISTANT
                }
                val occurrence = m.optInt("occurrence", 0).coerceAtLeast(0)
                val snippet = m.optString("snippet", "").trim()
                    .ifEmpty { item?.body?.trim()?.take(180).orEmpty() }
                    .ifEmpty {
                        if (occurrence > 0) "Match #${occurrence + 1} in earlier message" else "Match in earlier message"
                    }
                val sourceThread = if (m.isNull("sourceThreadId")) null else m.optString("sourceThreadId", "").trim().ifEmpty { null }
                val hitThreadId = if (sourceThread != null && sourceThread != target.rawThreadId) {
                    target.transportEnvironmentId?.let { HostScopedThreadId.format(it, sourceThread) } ?: sourceThread
                } else {
                    requestThreadId
                }
                add(
                    HistorySearchHit(
                        threadId = hitThreadId,
                        title = title,
                        source = source,
                        snippet = snippet,
                        messageId = entryId,
                        messageCreatedAt = null,
                        hostName = hostName,
                        environmentId = target.transportEnvironmentId,
                    ),
                )
            }
        }
    }

    // S2-03 / P1-18: Wire host PCM16 WAV voice transcriber (`/api/voice/prewarm`, `/api/voice/transcribe`).
    override val voiceTranscriber: VoiceTranscriber = HostVoiceWavTranscriber(coreClient)
}

/** The turn a hit is from. A later turn can use the id of a message again. */
private fun JSONObject.turn(): String? = if (isNull("runId")) null else optString("runId").trim()

/** A history search the host could not run. */
private class HistorySearchFailedException(message: String) : Exception(message)

@OptIn(kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi::class)
/** A value computed from two states on every read, without a coroutine of its own. */
private class DerivedStateFlow<T>(
    private val first: StateFlow<*>,
    private val second: StateFlow<*>,
    private val project: () -> T,
) : StateFlow<T> {
    override val value: T
        get() = project()

    override val replayCache: List<T>
        get() = listOf(value)

    override suspend fun collect(collector: FlowCollector<T>): Nothing {
        combine(first, second) { _, _ -> project() }
            .distinctUntilChanged()
            .collect(collector)
        awaitCancellation()
    }
}

internal fun projectThreadAutomationFeed(
    detail: si.goat.mobile.features.threads.ThreadDetailSnapshot?,
    threadId: String,
): List<AutomationFeedEntry> {
    if (detail == null) return emptyList()
    val running = detail.items.mapNotNull { item ->
        val tool = item.toolCall ?: return@mapNotNull null
        if (tool.status != si.goat.mobile.features.threads.ToolCallStatus.RUNNING) return@mapNotNull null
        val lowerName = tool.toolName.lowercase(Locale.US)
        val lowerType = tool.itemType.lowercase(Locale.US)
        val isComputerUse = lowerName.contains("screen") ||
            lowerName.contains("computer_use") ||
            lowerName.contains("browser") ||
            lowerName.contains("desktop") ||
            lowerName.contains("phone") ||
            lowerName.contains("live_view") ||
            lowerType.contains("computer_use") ||
            lowerType.contains("screen")
        if (!isComputerUse) return@mapNotNull null
        val target = when {
            lowerName.contains("browser") || lowerName.contains("tab") -> "browser"
            lowerName.contains("phone") || lowerName.contains("device") -> "phone"
            else -> "desktop"
        }
        AutomationActivity(
            status = "running",
            computerUse = true,
            target = target,
            sourceThreadId = null,
            threadId = threadId,
        )
    }
    return if (running.isEmpty()) emptyList() else listOf(AutomationFeedEntry(activities = running))
}
