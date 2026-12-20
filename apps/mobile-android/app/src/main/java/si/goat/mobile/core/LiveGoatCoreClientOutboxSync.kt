package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap

/**
 * Thread page loading, send-first Rust outbox dispatch, and hot-shell cache painting extracted from [LiveGoatCoreClientRuntime] to keep every Kotlin file <= 600 lines.
 */
internal class LiveGoatCoreClientOutboxSync(
    private val bridge: NativeClientBridge,
    private val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val streamingDeltaFlows: ConcurrentHashMap<String, MutableStateFlow<String>>,
    private val latestSeqByThread: ConcurrentHashMap<String, Long>,
    private val oldestLoadedSeqByThread: ConcurrentHashMap<String, Long>,
    private val frames: LiveGoatCoreClientFrames,
    private val isConnected: (String) -> Boolean,
    private val activeEnvironmentIdProvider: () -> String?,
    private val resolveTransportAndMachine: (String?) -> Pair<String?, JSONObject?>,
    private val monotonicOutboxGeneration: (String, Long) -> Long,
    private val performCanonicalRpc: suspend (String?, String, JSONObject, String?) -> CoreValueResult<String>,
    private val clockMs: () -> Long,
) {
    fun resolveScopedThreadId(rawThreadId: String): HostScopedThreadId =
        HostScopedThreadId.parse(rawThreadId, activeEnvironmentIdProvider().orEmpty())

    fun defaultThreadSnapshot(scopedThreadId: String): ThreadDetailSnapshot {
        val summary = workspaceFlow.value.threads.firstOrNull { it.id == scopedThreadId }
        val selection = frames.threadModels.current(scopedThreadId)
        return ThreadDetailSnapshot(
            threadId = scopedThreadId,
            title = summary?.title ?: "Thread",
            environmentName = summary?.environmentName ?: workspaceFlow.value.activeEnvironmentName ?: "Host",
            modelLabel = selection.modelLabel,
            composerSelection = selection,
            availableModels = frames.usageAndCatalog.availableModels(resolveScopedThreadId(scopedThreadId).environmentId),
            isStreaming = false,
            items = emptyList(),
            isOffline = workspaceFlow.value.isOffline,
            projectName = summary?.projectName.orEmpty(),
        )
    }

    fun paintHotShellFromCache() {
        val cards = bridge.queryShellCards(environmentId = null, limit = 100)
        if (cards.isNotEmpty()) {
            val hostsMap = workspaceFlow.value.hosts.associateBy { it.id }
            val projected = LiveGoatCoreClientProjections.projectShellCards(cards, hostsMap, clockMs())
            workspaceFlow.update { current ->
                current.copy(
                    threads = projected,
                    cacheSummary = current.cacheSummary.copy(
                        cachedThreadsCount = projected.size,
                        durableMetadataPreserved = true,
                    ),
                )
            }
        }
        refreshInboxItems()
    }

    fun refreshInboxItems() {
        if (frames.hasAuthoritativeInbox()) return
        val activity = bridge.listActivityItems(clockMs())
        if (activity.isEmpty()) return
        val hostsMap = workspaceFlow.value.hosts.associateBy { it.id }
        val projected = LiveGoatCoreClientProjections.projectActivityItems(activity, hostsMap, clockMs())
        val needsYou = projected.count { it.requiresAction }
        workspaceFlow.update { current ->
            current.copy(
                inboxItems = projected,
                needsYouCount = maxOf(current.needsYouCount, needsYou),
            )
        }
    }

    suspend fun loadThreadPage(scopedThreadId: String) {
        val scoped = resolveScopedThreadId(scopedThreadId)
        val (transportEnv, machineRef) = resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("before", MAX_SAFE_WIRE_INTEGER)
            put("limit", 50)
            machineRef?.let { put("machine", it) }
        }
        val res = performCanonicalRpc(transportEnv, LiveGoatCoreClient.METHOD_READ_PAGE, params, null)
        if (res is CoreValueResult.Success) {
            val page = LiveGoatCoreClientProjections.parseThreadPage(res.value)
            if (frames.threadModels.current(scoped.compositeId).modelId.isEmpty()) {
                val root = runCatching { JSONObject(res.value) }.getOrNull()
                val lines = root?.optJSONArray("lines") ?: root?.optJSONObject("page")?.optJSONArray("lines")
                if (lines != null) for (i in 0 until lines.length()) {
                    lines.optJSONObject(i)?.let { frames.threadModels.line(scoped.compositeId, it) }
                }
            }
            for (item in page.items) {
                item.approval?.approvalId?.let { frames.recordThreadRequestTarget(it, scoped.environmentId, scoped.threadId) }
                item.ask?.let { ask ->
                    frames.recordThreadRequestTarget(ask.askId, scoped.environmentId, scoped.threadId)
                    frames.recordAskQuestionId(ask.askId, ask.questionId)
                }
            }
            if (page.maxSeq > 0L) latestSeqByThread.merge(scoped.compositeId, page.maxSeq, ::maxOf)
            val prevOldest = oldestLoadedSeqByThread[scoped.compositeId]
            val hadOlderPages = prevOldest != null && page.minSeq > 0L && prevOldest < page.minSeq
            if (page.minSeq > 0L) oldestLoadedSeqByThread.merge(scoped.compositeId, page.minSeq, ::minOf)
            val outbox = LiveGoatCoreClientProjections.projectOutboxItems(
                bridge.listOutboxEntries(scoped.environmentId.ifBlank { null }),
                scoped.environmentId,
                scoped.threadId,
            )
            val cardRunning = workspaceFlow.value.threads.firstOrNull { it.id == scoped.compositeId }?.isRunning == true
            val hasActiveMarkdown = runCatching { bridge.activeMarkdownText() }.getOrNull()?.isNotBlank() == true
            val nextIsStreaming = if (page.sawRunLifecycle && !page.hasOpenRun) {
                false
            } else {
                page.hasOpenRun || cardRunning || hasActiveMarkdown
            }
            if (!nextIsStreaming) {
                streamingDeltaFlows[scoped.compositeId]?.value = ""
            }
            val models = frames.usageAndCatalog.availableModels(scoped.environmentId)
            threadFlows.getOrPut(scoped.compositeId) {
                MutableStateFlow(defaultThreadSnapshot(scoped.compositeId))
            }.update { current ->
                val base = current ?: defaultThreadSnapshot(scoped.compositeId)
                // Preserve any older history pages already loaded on refresh/resync instead of wiping them.
                val freshIds = page.items.mapTo(HashSet()) { it.id }
                val preservedOlder = if (hadOlderPages) {
                    base.items.filterNot { it.id in freshIds }
                } else {
                    emptyList()
                }
                val mergedItems = if (preservedOlder.isNotEmpty()) page.items + preservedOlder else page.items
                val nextHasMore = if (hadOlderPages) base.hasMoreHistory else page.hasMore
                base.copy(
                    items = mergedItems,
                    outbox = outbox,
                    runBoundaries = page.runBoundaries,
                    isStreaming = nextIsStreaming,
                    availableModels = models.ifEmpty { base.availableModels },
                    isOffline = !isConnected(scoped.environmentId),
                    hasMoreHistory = nextHasMore,
                )
            }
        }
    }

    suspend fun dispatchReadyOutbox(
        attached: LiveGoatCoreClientRuntime.AttachedSocket,
        targetClientRequestId: String?,
        targetEntryId: String?,
    ): CoreActionResult = frames.threadModels.delivery(attached.environmentId).withLock {
        val gen = monotonicOutboxGeneration(attached.environmentId, attached.attachmentEpoch)
        val ready = bridge.takeReadyOutboxEntries(attached.environmentId, gen, clockMs(), 32)
        var targetOutcome: CoreActionResult = if (targetEntryId != null && ready.none { it.entryId == targetEntryId }) {
            CoreActionResult.QueuedOffline(targetEntryId, "Message is waiting in the outbox.")
        } else CoreActionResult.Accepted
        for (entry in ready) {
            val parsed = runCatching { JSONObject(entry.payloadJson) }.getOrNull() ?: JSONObject()
            val method = parsed.optString("rpcMethod", LiveGoatCoreClient.METHOD_SEND_INPUT)
            val params = parsed.optJSONObject("params") ?: parsed
            val config = parsed.optJSONObject("changeThread")
            val sync = if (entry.environmentId != attached.environmentId || parsed.length() == 0 ||
                (parsed.has("changeThread") && (config == null || !parsed.has("params")))) {
                CoreValueResult.Failure("Invalid queued message.")
            } else if (config != null && method == LiveGoatCoreClient.METHOD_SEND_INPUT) {
                if (config.string("threadId") != entry.threadId || params.string("threadId") != entry.threadId) {
                    CoreValueResult.Failure("Queued model does not match the thread.")
                } else {
                    performCanonicalRpc(attached.environmentId, LiveGoatCoreClient.METHOD_CHANGE_THREAD, config,
                        "model-${entry.clientRequestId}")
                }
            } else null
            if (sync is CoreValueResult.Success && config != null) {
                frames.threadModels.apply(HostScopedThreadId.format(entry.environmentId, entry.threadId), config)
            }
            val result = if (sync is CoreValueResult.Failure) sync
                else performCanonicalRpc(attached.environmentId, method, params, entry.clientRequestId)
            when (val res = result) {
                is CoreValueResult.Success -> bridge.ackOutboxDelivered(entry.clientRequestId, clockMs())
                is CoreValueResult.Failure -> {
                    bridge.recordOutboxFailure(
                        clientRequestId = entry.clientRequestId,
                        socketGeneration = gen,
                        error = res.message,
                        permanent = !res.isUnavailable,
                        nowMs = clockMs(),
                    )
                    if (entry.clientRequestId == targetClientRequestId || entry.entryId == targetEntryId) {
                        targetOutcome = if (res.isUnavailable) {
                            CoreActionResult.QueuedOffline(entry.entryId, "Delivery deferred; retrying when host responds.")
                        } else {
                            CoreActionResult.Rejected(res.message)
                        }
                    }
                }
            }
        }
        refreshOutboxSnapshots()
        targetOutcome
    }

    fun refreshOutboxSnapshots() {
        val entries = bridge.listOutboxEntries(null)
        val activeEnv = activeEnvironmentIdProvider().orEmpty()
        for ((scopedId, flow) in threadFlows) {
            val parsed = HostScopedThreadId.parse(scopedId, activeEnv)
            val items = LiveGoatCoreClientProjections.projectOutboxItems(entries, parsed.environmentId, parsed.threadId)
            flow.update { current -> current?.copy(outbox = items) }
        }
    }

    companion object {
        private const val MAX_SAFE_WIRE_INTEGER: Long = 9_007_199_254_740_991L
    }
}
