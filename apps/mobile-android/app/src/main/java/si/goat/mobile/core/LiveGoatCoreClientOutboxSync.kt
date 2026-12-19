package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Thread page loading, send-first Rust outbox dispatch, hot-shell cache painting, and bot-list
 * refresh extracted from [LiveGoatCoreClientRuntime] to keep every Kotlin file <= 600 lines.
 */
internal class LiveGoatCoreClientOutboxSync(
    private val bridge: NativeClientBridge,
    private val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val streamingDeltaFlows: ConcurrentHashMap<String, MutableStateFlow<String>>,
    private val latestSeqByThread: ConcurrentHashMap<String, Long>,
    private val frames: LiveGoatCoreClientFrames,
    private val hostLookup: (String) -> PersistedPairedHost?,
    private val isConnected: (String) -> Boolean,
    private val activeEnvironmentIdProvider: () -> String?,
    private val monotonicOutboxGeneration: (String, Long) -> Long,
    private val performCanonicalRpc: suspend (String?, String, JSONObject, String?) -> CoreValueResult<String>,
    private val clockMs: () -> Long,
) {
    fun resolveScopedThreadId(rawThreadId: String): HostScopedThreadId =
        HostScopedThreadId.parse(rawThreadId, activeEnvironmentIdProvider().orEmpty())

    fun defaultThreadSnapshot(scopedThreadId: String): ThreadDetailSnapshot {
        val summary = workspaceFlow.value.threads.firstOrNull { it.id == scopedThreadId }
        return ThreadDetailSnapshot(
            threadId = scopedThreadId,
            title = summary?.title ?: "Thread",
            environmentName = summary?.environmentName ?: workspaceFlow.value.activeEnvironmentName ?: "Host",
            modelLabel = "Auto",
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
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("before", MAX_SAFE_WIRE_INTEGER)
            put("limit", 50)
        }
        val res = performCanonicalRpc(scoped.environmentId.ifBlank { null }, LiveGoatCoreClient.METHOD_READ_PAGE, params, null)
        if (res is CoreValueResult.Success) {
            val page = LiveGoatCoreClientProjections.parseThreadPage(res.value)
            for (item in page.items) {
                item.approval?.approvalId?.let { frames.recordThreadRequestTarget(it, scoped.environmentId, scoped.threadId) }
                item.ask?.let { ask ->
                    frames.recordThreadRequestTarget(ask.askId, scoped.environmentId, scoped.threadId)
                    frames.recordAskQuestionId(ask.askId, ask.questionId)
                }
            }
            if (page.maxSeq > 0L) latestSeqByThread[scoped.compositeId] = page.maxSeq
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
                base.copy(
                    items = page.items,
                    outbox = outbox,
                    runBoundaries = page.runBoundaries,
                    isStreaming = nextIsStreaming,
                    availableModels = models.ifEmpty { base.availableModels },
                    isOffline = !isConnected(scoped.environmentId),
                )
            }
        }
    }

    suspend fun dispatchReadyOutbox(
        attached: LiveGoatCoreClientRuntime.AttachedSocket,
        targetClientRequestId: String?,
        targetEntryId: String?,
    ): CoreActionResult {
        val gen = monotonicOutboxGeneration(attached.environmentId, attached.attachmentEpoch)
        val ready = bridge.takeReadyOutboxEntries(attached.environmentId, gen, clockMs(), 32)
        var targetOutcome: CoreActionResult = CoreActionResult.Accepted
        for (entry in ready) {
            val parsed = runCatching { JSONObject(entry.payloadJson) }.getOrNull() ?: JSONObject()
            val method = parsed.optString("rpcMethod", LiveGoatCoreClient.METHOD_SEND_INPUT)
            val params = parsed.optJSONObject("params") ?: parsed
            when (val res = performCanonicalRpc(attached.environmentId, method, params, entry.clientRequestId)) {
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
        return targetOutcome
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

    suspend fun refreshBotsForEnvironment(environmentId: String) {
        val envName = hostLookup(environmentId)?.label ?: environmentId
        val res = performCanonicalRpc(environmentId, LiveGoatCoreClient.METHOD_LIST_BOTS, JSONObject(), UUID.randomUUID().toString())
        if (res is CoreValueResult.Success) {
            val bots = LiveGoatCoreClientProjections.parseBotsList(res.value, envName).map { it.copy(rosterEnvironmentId = environmentId) }
            workspaceFlow.update { it.copy(bots = bots) }
        }
    }

    companion object {
        private const val MAX_SAFE_WIRE_INTEGER: Long = 9_007_199_254_740_991L
    }
}
