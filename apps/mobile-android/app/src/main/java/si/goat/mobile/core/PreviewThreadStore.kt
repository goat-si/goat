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
    private val isOfflineProvider: () -> Boolean,
    private val isConnectedProvider: () -> Boolean,
    private val findThreadSummary: (String) -> ThreadSummary?,
    private val markThreadStoppedInWorkspace: (String) -> Unit,
) {
    private val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
    private val streamingFlows = ConcurrentHashMap<String, MutableStateFlow<String>>()
    private val olderItems = ConcurrentHashMap<String, List<ThreadFeedItem>>().apply {
        put("thread-m3b", listOf(ThreadFeedItem("history-1", ThreadMessageKind.USER, "You", "Begin the Android verification.", "earlier")))
    }

    init {
        PreviewFixtures.initialThreadDetails().forEach { (id, snapshot) ->
            threadFlows[id] = MutableStateFlow(if (id == "thread-m3b") snapshot.copy(feed = previewThreadFeed(snapshot.items)) else snapshot)
            streamingFlows[id] = MutableStateFlow("")
        }
    }

    fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> =
        getOrCreateFlow(threadId).asStateFlow()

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
            val now = System.currentTimeMillis()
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
            val updatedFeed = current?.feed?.let { feed ->
                val settled = feed.entries.map { entry ->
                    if (entry is ThreadFeedSourceEntry.Message && entry.message.item.isStreaming) {
                        val item = entry.message.item
                        entry.copy(message = entry.message.copy(
                            item = item.copy(isStreaming = false, body = (item.body + pendingDelta).trimEnd()),
                            updatedAt = now,
                        ))
                    } else {
                        entry
                    }
                }
                val runId = "run-${assistantItem.id}"
                feed.copy(
                    entries = settled + listOf(
                        ThreadFeedSourceEntry.Message(ThreadFeedMessage(userItem, runId, createdAt = now)),
                        ThreadFeedSourceEntry.Message(ThreadFeedMessage(assistantItem, runId, createdAt = now)),
                    ),
                    latestRun = ThreadFeedRun(runId, ThreadFeedRunStatus.COMPLETED, now, now, turnEnded = true),
                    activeWorkStartedAt = null,
                    runlessWorkActive = false,
                )
            }
            current?.copy(
                modelLabel = if (updateActiveSelection) selection.modelLabel else current.modelLabel,
                composerSelection = if (updateActiveSelection) selection else current.composerSelection,
                isStreaming = false,
                items = listOf(assistantItem, userItem) + settledItems,
                feed = updatedFeed,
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
            val now = System.currentTimeMillis()
            val stoppedFeed = current?.feed?.let { feed ->
                feed.copy(
                    entries = feed.entries.map { entry ->
                        if (entry is ThreadFeedSourceEntry.Message && entry.message.item.isStreaming) {
                            val item = entry.message.item
                            entry.copy(message = entry.message.copy(
                                item = item.copy(
                                    isStreaming = false,
                                    body = (item.body + pendingDelta).trimEnd() + "\n\n[Run stopped]",
                                ),
                                updatedAt = now,
                            ))
                        } else {
                            entry
                        }
                    },
                    latestRun = feed.latestRun?.copy(
                        status = ThreadFeedRunStatus.INTERRUPTED, completedAt = now, turnEnded = true,
                    ),
                    activeWorkStartedAt = null,
                    runlessWorkActive = false,
                )
            }
            current?.copy(
                isStreaming = false,
                feed = stoppedFeed,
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

    /** RN `apps/mobile/src/state/use-selected-thread-requests.ts:335-363`: only open requests may be answered. */
    fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision): CoreActionResult {
        val flow = threadFlows[threadId] ?: return CoreActionResult.Rejected("Thread not found.")
        synchronized(flow) {
            val current = flow.value ?: return CoreActionResult.Rejected("Thread not found.")
            val request = current.pendingApprovals.find { it.requestId == requestId } ?: return CoreActionResult.Rejected("Approval no longer open.")
            if (request.responseCapability != RequestResponseCapability.LIVE || !current.canOperateThread || !isConnectedProvider()) return CoreActionResult.Unavailable("This connection cannot respond to approvals.")
            if (resolveApprovalPresentation(request).options.none { it.decision == decision }) return CoreActionResult.Rejected("Approval option not available.")
            val approved = decision == ProviderApprovalDecision.ACCEPT || decision == ProviderApprovalDecision.ACCEPT_FOR_SESSION
            flow.value = current.copy(pendingApprovals = current.pendingApprovals.filterNot { it.requestId == requestId }, items = current.items.map { item ->
                val approval = item.approval
                if (approval?.approvalId == requestId) item.copy(approval = approval.copy(decisionState = if (approved) InlineDecisionState.APPROVED else InlineDecisionState.DENIED)) else item
            })
        }
        return CoreActionResult.Accepted
    }

    fun submitUserInput(threadId: String, requestId: String, answers: Map<String, List<String>>?, dismiss: Boolean): CoreActionResult {
        val flow = threadFlows[threadId] ?: return CoreActionResult.Rejected("Thread not found.")
        synchronized(flow) {
            val current = flow.value ?: return CoreActionResult.Rejected("Thread not found.")
            val request = current.pendingUserInputs.find { it.requestId == requestId } ?: return CoreActionResult.Rejected("Question no longer open.")
            if (request.responseCapability != RequestResponseCapability.LIVE || !current.canOperateThread || !isConnectedProvider()) return CoreActionResult.Unavailable("This connection cannot submit answers.")
            if (dismiss && !request.dismissible) return CoreActionResult.Rejected("Question cannot be dismissed.")
            if (!dismiss && (answers == null || request.questions.any { it.required && answers[it.id].isNullOrEmpty() })) return CoreActionResult.Rejected("Fill in the pending answers.")
            if (!dismiss && answers != null) {
                if (answers.keys.any { key -> request.questions.none { it.id == key } }) return CoreActionResult.Rejected("Unknown question.")
                if (request.questions.any { question ->
                    val values = answers[question.id].orEmpty()
                    values.any { it.isBlank() } || (!question.multiSelect && values.size > 1) ||
                        (!question.allowCustomAnswer && values.any { value -> question.options.none { (it.value ?: it.label.trim()) == value } })
                }) return CoreActionResult.Rejected("Invalid answer.")
            }
            val answer = answers?.values?.flatten()?.joinToString(", ")
            flow.value = current.copy(pendingUserInputs = current.pendingUserInputs.filterNot { it.requestId == requestId }, items = current.items.filterNot { dismiss && it.ask?.askId == requestId }.map { item ->
                val ask = item.ask
                if (ask?.askId == requestId && answer != null) item.copy(ask = ask.copy(selectedAnswer = answer)) else item
            })
        }
        return CoreActionResult.Accepted
    }

    fun loadOlderThreadHistory(threadId: String): CoreActionResult {
        val flow = threadFlows[threadId] ?: return CoreActionResult.Rejected("Thread not found.")
        synchronized(flow) {
            val current = flow.value ?: return CoreActionResult.Rejected("Thread not found.")
            if (!isConnectedProvider()) return CoreActionResult.Unavailable("Reconnect to load older messages.")
            if (!current.hasMoreHistory) return CoreActionResult.Accepted
            val older = olderItems.remove(threadId) ?: return CoreActionResult.Rejected("Older history unavailable.")
            val feed = current.feed?.let { existing ->
                val firstTime = existing.entries.firstOrNull()?.let { entry ->
                    when (entry) {
                        is ThreadFeedSourceEntry.Message -> entry.message.createdAt
                        is ThreadFeedSourceEntry.Activity -> entry.activity.createdAt
                    }
                } ?: 0L
                val earlier = older.asReversed().mapIndexed { index, item ->
                    ThreadFeedSourceEntry.Message(
                        ThreadFeedMessage(item, runId = null, createdAt = firstTime - older.size + index),
                    )
                }
                existing.copy(entries = earlier + existing.entries)
            }
            flow.value = current.copy(items = current.items + older, feed = feed, hasMoreHistory = false)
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
        val snapshot = threadFlows[threadId]?.value
        if (snapshot?.pendingApprovals?.isNotEmpty() == true || snapshot?.pendingUserInputs?.isNotEmpty() == true) return true
        val items = snapshot?.items.orEmpty()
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
