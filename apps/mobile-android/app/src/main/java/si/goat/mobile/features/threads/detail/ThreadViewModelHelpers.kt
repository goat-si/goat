package si.goat.mobile.features.threads.detail

import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSuggestion
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadCardState
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.agents.ComposerTrigger
import si.goat.mobile.features.threads.agents.ComposerTriggerKind
import si.goat.mobile.features.threads.agents.ComposerTriggerMenuLogic
import si.goat.mobile.features.threads.agents.TriggerCandidate

internal data class SubagentRevealTarget(
    val groupId: String,
    val foldToExpand: String?,
) {
    val stableKey: String get() = "subagent-group:$groupId"
}

/** What the thread screen shows for a moment: open sheets, notices and the state of a stop. */
internal data class ThreadChromeUiState(
    val showModelPickerSheet: Boolean = false,
    val showAttachPickerSheet: Boolean = false,
    val showStatusSheet: Boolean = false,
    val statusUsageSummary: String? = null,
    val chosenFollowUp: ComposerDispatchMode? = null,
    val preferences: ThreadPreferences = ThreadPreferences(),
    val card: ThreadCardState = ThreadCardState(),
    val isSyncing: Boolean = false,
    val runStopPhase: ThreadRunStopPhase = ThreadRunStopPhase.NONE,
    val isForceStopping: Boolean = false,
    val feedbackMessage: String? = null,
    /** The last message that told of a success, so [feedbackMessage] is only shown as a warning when it is one. */
    val goodNews: String? = null,
    val isRetryingLoad: Boolean = false,
    val loadErrorMessage: String? = null,
    val dismissedPopoverTrigger: ActiveTriggerQuery? = null,
    val hasBoard: Boolean = false,
    val cursorOffset: Int? = null,
) {
    val followUpBehavior: ComposerDispatchMode get() = ThreadTurnControl.followUp(chosenFollowUp, preferences.followUp, card)
}

private fun pullRequestNumberFromInsert(insertText: String): Int? {
    val trimmed = insertText.trim()
    val raw = if (trimmed.startsWith("[#")) {
        trimmed.removePrefix("[#").substringBefore(']')
    } else {
        trimmed.removePrefix("#")
    }
    return raw.toIntOrNull()
}

internal fun mergeLiveComposerSuggestions(
    threadId: String,
    snapshotSuggestions: List<ComposerSuggestion>,
    liveSuggestions: List<ComposerSuggestion>,
    workspaceThreads: List<ThreadSummary>,
    availableModels: List<ComposerModelOption>,
    liveSkills: List<TriggerCandidate> = emptyList(),
    excludedThreadIds: Set<String> = emptySet(),
    currentEnvironmentId: String = HostScopedThreadId.parse(threadId).environmentId,
): List<ComposerSuggestion> {
    val out = LinkedHashMap<String, ComposerSuggestion>()
    val seenPrNumbers = HashSet<Int>()
    for (s in liveSuggestions) {
        out[s.id] = s
        if (s.trigger == SuggestionTrigger.PULL_REQUEST) {
            pullRequestNumberFromInsert(s.insertText)?.let(seenPrNumbers::add)
        }
    }
    for (s in snapshotSuggestions) {
        if (s.trigger == SuggestionTrigger.PULL_REQUEST) {
            val prNum = pullRequestNumberFromInsert(s.insertText)
            if (prNum != null && !seenPrNumbers.add(prNum)) continue
        }
        out.putIfAbsent(s.id, s)
    }
    for (skill in liveSkills) {
        out.putIfAbsent(
            skill.id,
            ComposerSuggestion(
                id = skill.id,
                trigger = SuggestionTrigger.SKILL,
                insertText = skill.insertText,
                title = skill.title,
                subtitle = skill.description.orEmpty(),
            ),
        )
    }
    val currentRawId = HostScopedThreadId.parse(threadId).threadId
    for (t in workspaceThreads.take(30)) {
        val rawTid = HostScopedThreadId.parse(t.id).threadId
        if (t.id == threadId || rawTid == currentRawId) continue
        if (t.id in excludedThreadIds || rawTid in excludedThreadIds) continue
        val tEnv = t.environmentId.ifBlank { HostScopedThreadId.parse(t.id).environmentId }
        val isRemote = currentEnvironmentId.isNotBlank() && tEnv.isNotBlank() && tEnv != currentEnvironmentId
        out.putIfAbsent(
            "thread:${t.id}",
            ComposerSuggestion(
                id = "thread:${t.id}",
                trigger = SuggestionTrigger.MENTION,
                insertText = ComposerContextWireCodec.formatThreadMention(
                    title = t.title,
                    rawThreadId = rawTid,
                    remoteHostNodeId = if (isRemote) tEnv else null,
                ),
                title = t.title,
                subtitle = t.projectName.ifBlank { t.environmentName },
            ),
        )
        if (t.pullRequestNumber != null) {
            val prNum = t.pullRequestNumber
            if (seenPrNumbers.add(prNum)) {
                out.putIfAbsent(
                    "pr:$prNum",
                    ComposerSuggestion(
                        id = "pr:$prNum",
                        trigger = SuggestionTrigger.PULL_REQUEST,
                        insertText = "#$prNum ",
                        title = "#$prNum ${t.title}",
                        subtitle = t.pullRequestUrl ?: t.projectName,
                    ),
                )
            }
        }
    }
    // The list is cut to size after the typed words filtered it.
    for (m in availableModels) {
        if (m.isLegacy || m.isHidden || m.isUnavailable) continue
        val instanceId = m.providerInstanceId?.ifBlank { null } ?: continue
        out.putIfAbsent(
            "model:${m.selectionKey}",
            ComposerSuggestion(
                id = "model:${m.selectionKey}",
                trigger = SuggestionTrigger.MENTION,
                // Without an @, which the editor would turn into a file chip (composerModelMentions.ts:51-54).
                insertText = "model:$instanceId/${m.id} ",
                title = m.label,
                subtitle = m.provider,
            ),
        )
    }
    return out.values.toList()
}

internal fun resolveThreadFeedLoadState(
    effectiveSnapshot: ThreadDetailSnapshot?,
    cacheInvalidationReason: String?,
    connectionState: CoreConnectionState,
    isRetryingLoad: Boolean,
    explicitLoadError: String?,
): ThreadFeedLoadState = when {
    effectiveSnapshot != null -> ThreadFeedLoadState.Ready
    isRetryingLoad -> ThreadFeedLoadState.Loading
    explicitLoadError != null -> ThreadFeedLoadState.Error(explicitLoadError)
    cacheInvalidationReason != null -> ThreadFeedLoadState.Error(cacheInvalidationReason)
    else -> when (connectionState) {
        is CoreConnectionState.Connecting,
        is CoreConnectionState.Reconnecting,
        is CoreConnectionState.Connected,
        -> ThreadFeedLoadState.Loading
        is CoreConnectionState.Unbound -> ThreadFeedLoadState.Error(connectionState.reason)
        CoreConnectionState.Disconnected -> ThreadFeedLoadState.Error(
            "Host disconnected. Retry once the connection is restored.",
        )
        is CoreConnectionState.AuthExpired -> ThreadFeedLoadState.Error(connectionState.message)
        is CoreConnectionState.Error -> ThreadFeedLoadState.Error(connectionState.message)
    }
}

internal fun resolveLatestSubagentRevealTarget(
    items: List<ThreadFeedItem>,
    presentationRows: List<ThreadFeedPresentationRow>,
): SubagentRevealTarget? {
    val latestSubagentItem = items.firstOrNull { it.subagent != null } ?: return null
    val targetRunId = latestSubagentItem.runId
    val chrono = items.asReversed()
    val latestIdx = chrono.indexOfLast { it.subagent != null }
    if (latestIdx < 0) return null
    var anchorIdx = latestIdx
    while (anchorIdx > 0 && chrono[anchorIdx - 1].subagent != null && chrono[anchorIdx - 1].runId == targetRunId) {
        anchorIdx -= 1
    }
    val groupId = "sub:${chrono[anchorIdx].id}"
    val foldToExpand = presentationRows
        .filterIsInstance<ThreadFeedPresentationRow.RunFold>()
        .firstOrNull { !it.expanded && (targetRunId == null || it.runId == targetRunId) }
        ?.foldId
    return SubagentRevealTarget(groupId = groupId, foldToExpand = foldToExpand)
}

/** A draft has one quote, so a message with another one, or with none, cannot join it. */
internal fun ThreadDraftEntry.holdsAnotherQuote(item: OutboxMessageItem): Boolean = quote != null && quote != item.quote

/** Null when the message cannot join the draft without losing a file or a quote. */
internal fun mergePendingEditDraft(
    current: ThreadDraftEntry,
    item: OutboxMessageItem,
    maxAttachments: Int,
): ThreadDraftEntry? {
    if (current.holdsAnotherQuote(item)) return null
    val text = when {
        item.text.isEmpty() -> current.draftText
        current.draftText.isEmpty() -> item.text
        current.draftText == item.text || current.draftText.endsWith("\n\n${item.text}") -> current.draftText
        else -> "${current.draftText}\n\n${item.text}"
    }
    val attachments = item.attachments.filterNot { it in current.attachments }
    if (current.attachments.size + attachments.size > maxAttachments) return null
    return current.appendDraftFiles(attachments).copy(draftText = text, quote = item.quote)
}

internal fun actionResultFeedback(result: CoreActionResult): String? = when (result) {
    CoreActionResult.Accepted -> null
    is CoreActionResult.QueuedOffline -> result.message
    is CoreActionResult.Unavailable -> result.reason
    is CoreActionResult.Rejected -> result.message
}

internal fun actionResultError(result: CoreActionResult): String? = when (result) {
    CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> null
    is CoreActionResult.Unavailable -> result.reason
    is CoreActionResult.Rejected -> result.message
}

internal fun replaceTriggerAtCursor(
    draftText: String,
    cursorOffset: Int?,
    replacement: String,
    trailingSpace: Boolean = false,
): Pair<String, Int> {
    val cursor = cursorOffset?.coerceIn(0, draftText.length) ?: draftText.length
    val trigger = detectActiveComposerTrigger(draftText, cursor) ?: run {
        val joined = draftText + replacement
        return joined to joined.length
    }
    val kind = when (trigger.trigger) {
        SuggestionTrigger.MENTION -> ComposerTriggerKind.PATH
        SuggestionTrigger.SLASH -> ComposerTriggerKind.SLASH_COMMAND
        SuggestionTrigger.SKILL -> ComposerTriggerKind.SKILL
        SuggestionTrigger.PULL_REQUEST -> ComposerTriggerKind.PULL_REQUEST
    }
    val (insertBody, effectiveTrailingSpace) = if (!trailingSpace && replacement.endsWith(" ")) {
        replacement.dropLast(1) to true
    } else {
        replacement to trailingSpace
    }
    return ComposerTriggerMenuLogic.replaceTrigger(
        text = draftText,
        trigger = ComposerTrigger(kind, trigger.query, trigger.startIndex, trigger.endIndex),
        insert = insertBody,
        trailingSpace = effectiveTrailingSpace,
    )
}
