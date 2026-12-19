package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * In-memory thread detail, streaming delta, inline approval/ask, and offline outbox store backing
 * [PreviewGoatCoreClient]. Strictly for deterministic tests and explicit Preview/Demo mode.
 */
internal class PreviewThreadStore(
    private val sequence: AtomicInteger,
    private val activeEnvironmentProvider: () -> String,
    private val activeEnvironmentIdProvider: () -> String,
    private val isOfflineProvider: () -> Boolean,
    private val isConnectedProvider: () -> Boolean,
    private val findThreadSummary: (String) -> ThreadSummary?,
    private val findThreadSummaryForEnv: (threadId: String, environmentId: String) -> ThreadSummary?,
    private val findHostName: (String) -> String?,
    private val markThreadStoppedInWorkspace: (String) -> Unit,
) {
    private val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
    private val chromeFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadChromeSnapshot?>>()
    private val streamingFlows = ConcurrentHashMap<String, MutableStateFlow<String>>()

    init {
        PreviewFixtures.initialThreadDetails().forEach { (id, snapshot) ->
            threadFlows[id] = MutableStateFlow(snapshot)
            streamingFlows[id] = MutableStateFlow("")
        }
    }

    fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> =
        getOrCreateFlow(threadId).asStateFlow()

    private fun resolveChromeEnvironmentId(threadId: String, environmentId: String): String =
        environmentId.takeIf { it.isNotBlank() }
            ?: findThreadSummary(threadId)?.environmentId?.takeIf { it.isNotBlank() }
            ?: activeEnvironmentIdProvider()

    private fun chromeKey(threadId: String, environmentId: String): String =
        "${resolveChromeEnvironmentId(threadId, environmentId)}::$threadId"

    fun observeThreadChrome(
        threadId: String,
        environmentId: String = "",
    ): StateFlow<ThreadChromeSnapshot?> {
        val resolvedEnvId = resolveChromeEnvironmentId(threadId, environmentId)
        val key = "$resolvedEnvId::$threadId"
        return chromeFlows.computeIfAbsent(key) {
            MutableStateFlow(
                PreviewThreadChromeFixtures.snapshot(
                    threadId = threadId,
                    summary = findThreadSummaryForEnv(threadId, resolvedEnvId),
                    activeEnvironment = activeEnvironmentProvider(),
                    environmentId = resolvedEnvId,
                    environmentLabel = findHostName(resolvedEnvId),
                ),
            )
        }.asStateFlow()
    }

    fun updateThreadChrome(
        threadId: String,
        snapshot: ThreadChromeSnapshot?,
        environmentId: String = snapshot?.environmentId.orEmpty(),
    ) {
        val key = chromeKey(threadId, environmentId)
        chromeFlows.computeIfAbsent(key) { MutableStateFlow(snapshot) }.value = snapshot
    }

    fun observeStreamingDelta(threadId: String): StateFlow<String> =
        streamingFlows.computeIfAbsent(threadId) { MutableStateFlow("") }.asStateFlow()

    fun putThread(threadId: String, snapshot: ThreadDetailSnapshot) {
        threadFlows[threadId] = MutableStateFlow(snapshot)
        streamingFlows.putIfAbsent(threadId, MutableStateFlow(""))
    }

    fun emitStreamingDelta(threadId: String, delta: String) {
        streamingFlows.computeIfAbsent(threadId) { MutableStateFlow("") }.value = delta
    }

    fun setOfflineFlag(offline: Boolean) {
        threadFlows.values.forEach { flow ->
            flow.update { detail -> detail?.copy(isOffline = offline) }
        }
    }

    /**
     * Evicts volatile cached message histories and streaming buffers while strictly preserving
     * pending offline [ThreadDetailSnapshot.outbox] items and composer selection metadata.
     */
    fun clearVolatileMessageCaches() {
        streamingFlows.values.forEach { it.value = "" }
        threadFlows.forEach { (threadId, flow) ->
            flow.update { current ->
                current?.copy(
                    items = emptyList(),
                    isStreaming = false,
                    unreadBelowCount = 0,
                )
            }
            markThreadStoppedInWorkspace(threadId)
        }
    }

    fun sendMessageWithOptions(
        threadId: String,
        text: String,
        selection: ComposerSelection,
        attachments: List<ComposerAttachment>,
        updateActiveSelection: Boolean = true,
    ): CoreActionResult {
        val trimmed = text.trim()
        if (trimmed.isEmpty() && attachments.isEmpty()) {
            return CoreActionResult.Rejected("Message text cannot be empty.")
        }
        val flow = getOrCreateFlow(threadId)

        if (isOfflineProvider() || !isConnectedProvider()) {
            val outboxId = "outbox-${sequence.incrementAndGet()}"
            val queued = OutboxMessageItem(
                id = outboxId,
                threadId = threadId,
                text = trimmed,
                selection = selection,
                attachments = attachments,
                status = OutboxStatus.QUEUED,
                createdRelativeLabel = "queued",
            )
            flow.update { current ->
                current?.copy(
                    composerSelection = selection,
                    outbox = current.outbox + queued,
                    isOffline = true,
                )
            }
            return CoreActionResult.QueuedOffline(
                outboxId = outboxId,
                message = "Offline: message queued in outbox.",
            )
        }

        // Finalize any previously streaming row before appending the follow-up exchange.
        val pendingDelta = streamingFlows[threadId]?.value.orEmpty()
        streamingFlows[threadId]?.value = ""
        val userItem = ThreadFeedItem(
            id = "u-${sequence.incrementAndGet()}",
            kind = ThreadMessageKind.USER,
            authorLabel = "You",
            body = trimmed,
            timestampLabel = "now",
            attachments = attachments,
        )
        val assistantItem = ThreadFeedItem(
            id = "a-${sequence.incrementAndGet()}",
            kind = ThreadMessageKind.ASSISTANT,
            authorLabel = selection.modelLabel,
            body = "Acknowledged (${selection.mode} · ${selection.effort}): $trimmed",
            timestampLabel = "now",
            isStreaming = false,
        )
        flow.update { current ->
            val settledItems = current?.items.orEmpty().map { existing ->
                if (existing.isStreaming) {
                    existing.copy(
                        isStreaming = false,
                        body = (existing.body + pendingDelta).trimEnd(),
                    )
                } else {
                    existing
                }
            }
            current?.copy(
                modelLabel = if (updateActiveSelection) selection.modelLabel else current.modelLabel,
                composerSelection = if (updateActiveSelection) selection else current.composerSelection,
                isStreaming = false,
                items = listOf(assistantItem, userItem) + settledItems,
            )
        }
        markThreadStoppedInWorkspace(threadId)
        return CoreActionResult.Accepted
    }

    fun stopThreadRun(threadId: String): CoreActionResult {
        val flow = threadFlows[threadId] ?: return CoreActionResult.Rejected("Thread not found.")
        val pendingDelta = streamingFlows[threadId]?.value.orEmpty()
        streamingFlows[threadId]?.value = ""
        flow.update { current ->
            current?.copy(
                isStreaming = false,
                items = current.items.map { item ->
                    if (item.isStreaming) {
                        item.copy(
                            isStreaming = false,
                            body = (item.body + pendingDelta).trimEnd() + "\n\n[Run stopped]",
                        )
                    } else {
                        item
                    }
                },
            )
        }
        markThreadStoppedInWorkspace(threadId)
        return CoreActionResult.Accepted
    }

    fun updateComposerSelection(threadId: String, selection: ComposerSelection): CoreActionResult {
        getOrCreateFlow(threadId).update { current ->
            current?.copy(
                modelLabel = selection.modelLabel,
                composerSelection = selection,
            )
        }
        return CoreActionResult.Accepted
    }

    fun respondToInlineApproval(
        threadId: String,
        approvalId: String,
        approve: Boolean,
    ): CoreActionResult {
        val flow = threadFlows[threadId] ?: return CoreActionResult.Rejected("Thread not found.")
        val existing = flow.value?.items?.firstOrNull { it.approval?.approvalId == approvalId }?.approval
            ?: return CoreActionResult.Rejected("Approval not found.")
        if (existing.decisionState != InlineDecisionState.PENDING) {
            return CoreActionResult.Rejected("Approval already resolved.")
        }
        val targetDecision = if (approve) InlineDecisionState.APPROVED else InlineDecisionState.DENIED
        flow.update { current ->
            current?.copy(
                items = current.items.map { item ->
                    val approval = item.approval
                    if (approval != null && approval.approvalId == approvalId) {
                        item.copy(approval = approval.copy(decisionState = targetDecision))
                    } else {
                        item
                    }
                },
            )
        }
        return CoreActionResult.Accepted
    }

    fun answerInlineAsk(threadId: String, askId: String, answer: String): CoreActionResult {
        val trimmed = answer.trim()
        if (trimmed.isEmpty()) {
            return CoreActionResult.Rejected("Select or type an answer first.")
        }
        val flow = threadFlows[threadId] ?: return CoreActionResult.Rejected("Thread not found.")
        val existing = flow.value?.items?.firstOrNull { it.ask?.askId == askId }?.ask
            ?: return CoreActionResult.Rejected("Question not found.")
        if (existing.selectedAnswer != null) {
            return CoreActionResult.Rejected("Question already answered.")
        }
        flow.update { current ->
            current?.copy(
                items = current.items.map { item ->
                    val ask = item.ask
                    if (ask != null && ask.askId == askId) {
                        item.copy(ask = ask.copy(selectedAnswer = trimmed))
                    } else {
                        item
                    }
                },
            )
        }
        return CoreActionResult.Accepted
    }

    fun hasPendingDecisions(threadId: String): Boolean {
        val items = threadFlows[threadId]?.value?.items.orEmpty()
        return items.any {
            it.approval?.decisionState == InlineDecisionState.PENDING ||
                (it.ask != null && it.ask.selectedAnswer == null)
        }
    }

    fun retryOutboxItem(threadId: String, outboxId: String): CoreActionResult {
        val flow = threadFlows[threadId] ?: return CoreActionResult.Rejected("Thread not found.")
        val queued = flow.value?.outbox?.find { it.id == outboxId }
            ?: return CoreActionResult.Rejected("Outbox message not found.")
        if (isOfflineProvider() || !isConnectedProvider()) {
            flow.update { current ->
                current?.copy(
                    outbox = current.outbox.map {
                        if (it.id == outboxId) {
                            it.copy(
                                status = OutboxStatus.FAILED,
                                errorReason = "Still offline — reconnect to deliver.",
                            )
                        } else {
                            it
                        }
                    },
                )
            }
            return CoreActionResult.Unavailable("Still offline — reconnect to deliver.")
        }
        // Deliver using the original immutable selection captured when the message was queued
        // without clobbering the user's current composer picker selection.
        val delivery = sendMessageWithOptions(
            threadId = threadId,
            text = queued.text,
            selection = queued.selection,
            attachments = queued.attachments,
            updateActiveSelection = false,
        )
        if (delivery is CoreActionResult.Accepted) {
            flow.update { current ->
                current?.copy(outbox = current.outbox.filterNot { it.id == outboxId })
            }
        }
        return delivery
    }

    fun cancelOutboxItem(threadId: String, outboxId: String): CoreActionResult {
        val flow = threadFlows[threadId] ?: return CoreActionResult.Rejected("Thread not found.")
        flow.update { current ->
            current?.copy(outbox = current.outbox.filterNot { it.id == outboxId })
        }
        return CoreActionResult.Accepted
    }

    fun clearThreadUnreadBelow(threadId: String): CoreActionResult {
        threadFlows[threadId]?.update { current -> current?.copy(unreadBelowCount = 0) }
        return CoreActionResult.Accepted
    }

    private fun getOrCreateFlow(threadId: String): MutableStateFlow<ThreadDetailSnapshot?> =
        threadFlows.computeIfAbsent(threadId) { id ->
            val summary = findThreadSummary(id)
            MutableStateFlow(
                ThreadDetailSnapshot(
                    threadId = id,
                    title = summary?.title ?: "New thread",
                    environmentName = summary?.environmentName
                        ?: activeEnvironmentProvider().ifBlank { "Mac Studio (Office)" },
                    modelLabel = "Claude Sonnet 4",
                    isStreaming = summary?.isRunning ?: false,
                    items = emptyList(),
                    availableModels = PreviewFixtures.defaultModels,
                    suggestions = PreviewFixtures.defaultSuggestions,
                    isOffline = isOfflineProvider(),
                ),
            )
        }
}
