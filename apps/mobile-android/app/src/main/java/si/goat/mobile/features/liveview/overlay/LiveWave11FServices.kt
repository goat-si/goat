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
    )
}


internal class LiveWave11FThreadServices(
    private val coreClient: GoatCoreClient,
) : Wave11FThreadServices, AutoCloseable {
    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc
    private val browserTabFlows = ConcurrentHashMap<String, MutableStateFlow<List<Wave11FBrowserTab>>>()
    /** Which subscription last named each tab: "$thread" to tab to subscription id. */
    private val browserTabSubs = ConcurrentHashMap<String, ConcurrentHashMap<String, String>>()
    private val computerUseEmergencyStoppedByEnv = ConcurrentHashMap<String, Boolean>()
    private val clearedAutomationDetailByKey = ConcurrentHashMap<String, WeakReference<si.goat.mobile.features.threads.ThreadDetailSnapshot>>()
    private val automationSignalVersion = MutableStateFlow(0L)
    private val boardFlows = ConcurrentHashMap<String, MutableStateFlow<Wave11FBoardBinding?>>()
    private val boardBindingsById = ConcurrentHashMap<String, RustProjectedThreadBoardBinding>()
    private val boardDiscoveryStarted = ConcurrentHashMap.newKeySet<String>()
    private val activeDiscoveryScopes = ConcurrentHashMap.newKeySet<CoroutineScope>()
    private val frameListenerHandles = mutableListOf<AutoCloseable>()
    @Volatile private var closed = false

    init {
        liveRpc?.let { rpc ->
            frameListenerHandles += rpc.registerBoardUpdateListener(::onBoardUpdateFrame)
            frameListenerHandles += rpc.registerBrowserTabOwnerListener(::onBrowserTabOwnerFrame)
            frameListenerHandles += rpc.registerComputerUseStateListener(::onComputerUseStateFrame)
        }
    }

    override fun close() {
        closed = true
        for (scope in activeDiscoveryScopes.toList()) {
            scope.cancel()
        }
        activeDiscoveryScopes.clear()
        for (handle in frameListenerHandles) {
            runCatching { handle.close() }
        }
        frameListenerHandles.clear()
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

    override fun browserTabs(environmentId: String, threadId: String): StateFlow<List<Wave11FBrowserTab>> {
        val key = threadFlowKey(environmentId, threadId)
        // Rust hosts push `HostFrame::BrowserTabOwner` on the active `subscribe_thread` stream;
        // there is no separate `subscribe_browser_tab_owners` ClientFrame.
        val tabs = browserTabFlows.computeIfAbsent(key) { MutableStateFlow(emptyList()) }
        val env = environmentId.trim()
        // The host owns the tabs: without a connection none of them is known to be open.
        return DerivedStateFlow(tabs, coreClient.workspace) {
            if (coreClient.workspace.value.hosts.any { it.id == env && !it.isOnline }) {
                browserTabSubs.remove(key)
                tabs.value = emptyList()
            }
            tabs.value
        }
    }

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
        if (computerUseEmergencyStoppedByEnv[env] == true) return emptyList()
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
        if (cleanTabId.isEmpty()) return
        val key = threadFlowKey(environmentId, threadId)
        val flow = browserTabFlows.computeIfAbsent(key) { MutableStateFlow(emptyList()) }
        val next = flow.value.filterNot { it.tabId == cleanTabId } + Wave11FBrowserTab(tabId = cleanTabId, machine = machine)
        flow.value = next
    }

    internal fun recordBrowserTabClosed(environmentId: String, threadId: String, tabId: String) {
        val cleanTabId = tabId.trim()
        if (cleanTabId.isEmpty()) return
        val key = threadFlowKey(environmentId, threadId)
        browserTabFlows[key]?.let { flow ->
            flow.value = flow.value.filterNot { it.tabId == cleanTabId }
        }
    }

    /**
     * Applies a host `browser_tab_owner` frame into [browserTabFlows]. `browser_tab_owners_caught_up` ends the full
     * list of a new subscription: a tab that list did not name was closed while nobody listened.
     */
    internal fun onBrowserTabOwnerFrame(environmentId: String, root: JSONObject) {
        val threadId = root.optString("threadId", "").trim()
        val subId = root.optString("subId", "").trim()
        if (root.optString("type") == "browser_tab_owners_caught_up") {
            if (threadId.isEmpty() || subId.isEmpty()) return
            val key = threadFlowKey(environmentId, threadId)
            val named = browserTabSubs[key]?.filterValues { it == subId }?.keys.orEmpty()
            browserTabFlows[key]?.update { tabs -> tabs.filter { it.tabId in named } }
            return
        }
        val tabId = root.optString("tabId", "").trim()
        if (threadId.isEmpty() || tabId.isEmpty()) return
        if (subId.isNotEmpty()) browserTabSubs.computeIfAbsent(threadFlowKey(environmentId, threadId)) { ConcurrentHashMap() }[tabId] = subId
        val closed = root.optBoolean("closed", false)
        val machine = root.optJSONObject("machine")?.optString("name", "")?.trim()?.ifEmpty { null }
        if (closed) {
            recordBrowserTabClosed(environmentId, threadId, tabId)
        } else {
            recordBrowserTabOpen(environmentId, threadId, tabId, machine)
        }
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
        computerUseEmergencyStoppedByEnv[env] = emergencyStopped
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
        for (binding in boardBindingsById.values) {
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
        val flow = boardFlows.computeIfAbsent(key) { MutableStateFlow(null) }
        if (!closed && flow.value == null && boardDiscoveryStarted.add(key)) {
            val rpc = liveRpc
            if (rpc != null) {
                val target = decodeWave11FRemoteTarget(
                    threadId = threadId,
                    fallbackEnvironmentId = environmentId,
                    hosts = coreClient.workspace.value.hosts,
                )
                val discoveryScope = CoroutineScope(SupervisorJob() + rpc.liveViewDispatcher)
                activeDiscoveryScopes.add(discoveryScope)
                discoveryScope.launch {
                    try {
                        discoverBoardForThread(key, target, flow)
                    } finally {
                        if (flow.value == null) boardDiscoveryStarted.remove(key)
                        activeDiscoveryScopes.remove(discoveryScope)
                        discoveryScope.cancel()
                    }
                }
            } else {
                boardDiscoveryStarted.remove(key)
            }
        }
        return flow.asStateFlow()
    }

    internal suspend fun discoverBoardForThread(
        flowKey: String,
        target: Wave11FRemoteTarget,
        flow: MutableStateFlow<Wave11FBoardBinding?>,
    ): Wave11FBoardBinding? {
        val rpc = liveRpc ?: return null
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
        if (res !is CoreValueResult.Success) {
            boardDiscoveryStarted.remove(flowKey)
            return null
        }
        val root = runCatching { JSONObject(res.value) }.getOrNull() ?: return null
        val boardAction = root.optJSONObject("boardAction")
            ?: root.optJSONObject("value")?.optJSONObject("boardAction")
            ?: root
        val resultObj = boardAction.optJSONObject("result") ?: boardAction
        val boardsArr = resultObj.optJSONArray("boards")
        val firstBoard = boardsArr?.optJSONObject(0)
        val summaryObj = firstBoard?.optJSONObject("summary") ?: firstBoard
        val summaryMeta = MobileWireBoardProjector.decodeSummaryMeta(summaryObj)
        val boardId = summaryMeta?.boardId.orEmpty()
        if (boardId.isEmpty()) {
            boardDiscoveryStarted.remove(flowKey)
            return null
        }
        val bindingKey = "${target.transportEnvironmentId.orEmpty()}::${target.remoteNodeId.orEmpty()}::$boardId"
        val binding = boardBindingsById.computeIfAbsent(bindingKey) {
            RustProjectedThreadBoardBinding(
                boardId = boardId,
                coreClient = coreClient,
                target = target,
                initialSummary = summaryMeta,
            )
        }
        if (summaryMeta != null) {
            binding.applySummaryMeta(summaryMeta)
        }
        flow.value = binding
        return binding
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
                            messageId = h.optString("messageId", "").trim().ifEmpty { null },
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
                            messageId = match.messageId,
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
                val entryId = m.optString("entryId", "").trim()
                if (entryId.isEmpty()) continue
                val item = itemsById[entryId]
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

/** A history search the host could not run. */
private class HistorySearchFailedException(message: String) : Exception(message)

@OptIn(kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi::class)
/** A list computed from two states on every read, without a coroutine of its own. */
private class DerivedStateFlow<T>(
    private val first: StateFlow<*>,
    private val second: StateFlow<*>,
    private val project: () -> List<T>,
) : StateFlow<List<T>> {
    override val value: List<T>
        get() = project()

    override val replayCache: List<List<T>>
        get() = listOf(value)

    override suspend fun collect(collector: FlowCollector<List<T>>): Nothing {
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
