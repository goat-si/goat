package si.goat.mobile.features.agentawareness

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.ForceStopResult
import si.goat.mobile.core.ThreadAgentAwarenessSnapshot

// ComposerCommandPopover.tsx:194
private const val PULL_REQUEST_SECTION = "Pull requests"

/**
 * Drives the composer trigger menu, the subagent roster, all 10 floating working statuses,
 * and capsule Stop / Force stop.
 * Menu selection follows use-composer-command-menu.ts:320-394,548-560,693-741.
 * Background stop follows floating-working-status.ts:333-396.
 * Force stop follows ThreadDetailScreen.tsx:608-638,828-847.
 * '#' pull requests follow use-composer-command-menu.ts:640-658 and 1075-1098.
 */
data class AgentAwarenessUiState(
    val composer: ComposerInsertion = ComposerInsertion(),
    val alert: AgentAlert? = null,
    val cursor: Int = 0,
    val trigger: ComposerTrigger? = null,
    val sections: List<TriggerMenuSection> = emptyList(),
    val emptyMessage: String? = null,
    val searchError: String? = null,
    val isSearching: Boolean = false,
    val pendingAction: ComposerTriggerAction? = null,
    val turn: ThreadTurnSubagents? = null,
    val pill: SubagentPillSegment? = null,
    val floatingStatus: FloatingWorkingStatus? = null,
    val statusLabel: String? = null,
    val extensionStatus: ExtensionStatusSummary? = null,
    val queuedCount: Int = 0,
    val devicePreviewCount: Int = 0,
    val browserTabCount: Int = 0,
    val stopAction: CapsuleStopAction? = null,
    val stopping: Boolean = false,
    val stopAlert: AgentAlert? = null,
    val pendingForceStopId: String? = null,
    val pendingHeldStop: FloatingWorkingStatus.Held? = null,
) {
    val stopMessage get() = stopAlert?.message ?: stopAlert?.title
    val draft get() = composer.text
    val contextRecords get() = composer.records
    val confirmForceStop get() = pendingForceStopId != null
    val forceStopTarget get() = stopAction?.takeIf { it.enabled && it.kind == CapsuleStopKind.FORCE_STOP }?.runId
}

class AgentAwarenessViewModel(
    private val repository: AgentAwarenessRepository,
    private val parentThreadId: String,
    private val slashContext: SlashCommandContext = SlashCommandContext(atMessageStart = true),
    private val nowMs: () -> Long = System::currentTimeMillis,
) : ViewModel() {
    private val _uiState = MutableStateFlow(AgentAwarenessUiState())
    val uiState: StateFlow<AgentAwarenessUiState> = _uiState.asStateFlow()

    private var lastSnapshot: ThreadAgentAwarenessSnapshot = ThreadAgentAwarenessSnapshot(threadId = parentThreadId)
    private var hasPendingApprovalOrInput: Boolean = false
    private var forceStoppingId: String? = null
    private var draftGeneration = 0L
    private var dismissedTrigger: ComposerTrigger? = null

    /** apps/mobile/src/features/threads/use-composer-command-menu.ts:320-394,548-560. */
    fun onDraftChanged(
        text: String,
        cursor: Int,
        records: List<ComposerContextRecord> = _uiState.value.contextRecords,
    ) {
        val generation = ++draftGeneration
        val rawTrigger = ComposerTriggerDetector.detect(text, cursor)
        if (dismissedTrigger != null && dismissedTrigger != rawTrigger) {
            dismissedTrigger = null
        }
        val trigger = if (dismissedTrigger != null && dismissedTrigger == rawTrigger) null else rawTrigger
        _uiState.update {
            it.copy(
                composer = referencedComposer(text, records),
                cursor = cursor,
                trigger = trigger,
                sections = emptyList(),
                emptyMessage = null,
                searchError = null,
                isSearching = trigger != null,
            )
        }
        viewModelScope.launch { loadDraftMenu(trigger, generation) }
    }

    /** apps/mobile/src/features/threads/use-composer-command-menu.ts:548-560, ComposerCommandPopover.tsx:379-394. */
    fun dismissTrigger() {
        val current = _uiState.value.trigger ?: return
        ++draftGeneration
        dismissedTrigger = current
        _uiState.update {
            it.copy(
                trigger = null,
                sections = emptyList(),
                emptyMessage = null,
                searchError = null,
                isSearching = false,
            )
        }
    }

    /** apps/mobile/src/features/threads/ComposerCommandPopover.tsx:411-420. */
    fun retrySearch() {
        val current = _uiState.value.trigger ?: return
        val generation = ++draftGeneration
        _uiState.update { it.copy(searchError = null, isSearching = true) }
        viewModelScope.launch { loadDraftMenu(current, generation) }
    }

    fun selectRow(row: TriggerMenuRow) {
        ++draftGeneration
        dismissedTrigger = null
        viewModelScope.launch {
            val state = _uiState.value
            val trigger = state.trigger ?: return@launch
            if (row.pullRequest != null) {
                insertVisiblePullRequest(state, trigger, row)
                return@launch
            }
            when {
                row.keepsMenuOpen -> {
                    val (next, caret) = ComposerTriggerMenuLogic.replaceTrigger(
                        state.draft,
                        trigger,
                        row.insertText,
                        trailingSpace = false,
                    )
                    onDraftChanged(next, caret)
                }
                row.action != null -> {
                    val (next, caret) = deleteTrigger(state.draft, trigger)
                    _uiState.update {
                        it.copy(
                            composer = referencedComposer(next, state.contextRecords),
                            cursor = caret,
                            trigger = null,
                            sections = emptyList(),
                            emptyMessage = null,
                            searchError = null,
                            isSearching = false,
                            pendingAction = row.action,
                        )
                    }
                }
                else -> {
                    val (next, caret) = ComposerTriggerMenuLogic.replaceTrigger(
                        state.draft,
                        trigger,
                        row.insertText,
                        trailingSpace = !row.insertText.endsWith(' '),
                    )
                    _uiState.update {
                        it.copy(
                            composer = referencedComposer(next, state.contextRecords),
                            cursor = caret,
                            trigger = null,
                            sections = emptyList(),
                            emptyMessage = null,
                            searchError = null,
                            isSearching = false,
                        )
                    }
                }
            }
        }
    }

    fun consumePendingAction() {
        _uiState.update { it.copy(pendingAction = null) }
    }

    /** Loads the thread's latest awareness snapshot from [repository]. */
    fun refreshAwareness(threadId: String = parentThreadId) {
        viewModelScope.launch {
            repository.loadThreadAwareness(threadId).onSuccess { snapshot ->
                applySnapshot(snapshot)
            }
        }
    }

    /** Applies a full [ThreadAgentAwarenessSnapshot] to derive all 10 floating status kinds and segments. */
    fun applySnapshot(
        snapshot: ThreadAgentAwarenessSnapshot,
        hasPendingApprovalOrInput: Boolean = false,
    ) {
        this.lastSnapshot = snapshot
        this.hasPendingApprovalOrInput = hasPendingApprovalOrInput
        recomputeCapsuleState()
    }

    /** packages/client-runtime/src/state/threadSubagents.ts:36-42. */
    fun updateRoster(
        runs: List<TurnRun>,
        subagents: List<SubagentEntry>,
        background: List<BackgroundTask>,
        runStop: RunStopState?,
        parentBusy: Boolean,
        canOperate: Boolean = true,
    ) {
        lastSnapshot = lastSnapshot.copy(
            runs = runs,
            subagents = subagents,
            backgroundTasks = background,
            runStop = runStop,
            parentBusy = parentBusy,
            canOperate = canOperate,
        )
        recomputeCapsuleState()
    }

    private fun recomputeCapsuleState() {
        val snap = lastSnapshot
        val now = nowMs()
        val turn = SubagentRoster.derive(snap.runs, snap.subagents)
        val rawExtension = FloatingWorkingStatusProducer.piExtensionStatus(snap.extensionStatuses)
        _uiState.update { state ->
            val floatingStatus = FloatingWorkingStatusProducer.resolve(
                snapshot = snap,
                nowMs = now,
                stopping = state.stopping,
                forceStoppingId = forceStoppingId,
                hasPendingApprovalOrInput = hasPendingApprovalOrInput,
            )
            val action = when (floatingStatus) {
                is FloatingWorkingStatus.Stop -> floatingStatus.action
                is FloatingWorkingStatus.Background -> floatingStatus.action
                else -> null
            }
            val label = floatingStatus?.let { FloatingWorkingStatusProducer.displayLabel(it, now) }
            state.copy(
                turn = turn,
                pill = SubagentRoster.pillSegment(turn),
                floatingStatus = floatingStatus,
                statusLabel = label,
                extensionStatus = FloatingWorkingStatusProducer.piExtensionForControl(floatingStatus, rawExtension),
                queuedCount = snap.queuedCount.coerceAtLeast(0),
                devicePreviewCount = snap.devicePreviewCount.coerceAtLeast(0),
                browserTabCount = snap.browserTabCount.coerceAtLeast(0),
                stopAction = action,
            ).withForceStopTarget()
        }
    }

    /** apps/mobile/src/features/threads/floating-working-status.ts:333-396 and ThreadDetailScreen.tsx:746-756. */
    fun stopBackgroundWork() {
        viewModelScope.launch {
            val snap = lastSnapshot
            if (!snap.canOperate || _uiState.value.stopping || forceStoppingId != null) return@launch
            val tasks = snap.backgroundTasks
            _uiState.update { it.copy(stopping = true, stopAlert = null) }
            recomputeCapsuleState()
            try {
                val ids = CapsuleStopPolicy.backgroundStopThreadIds(parentThreadId, snap.parentBusy, tasks)
                val labels = stopLabels(tasks)
                val outcomes = ids.map { threadId ->
                    val error = stopError { repository.interruptThread(threadId) }
                    StopOutcome(
                        threadId = threadId,
                        label = labels[threadId] ?: threadId,
                        success = error == null,
                        detail = error?.message,
                        interrupted = error is CancellationException,
                    )
                }
                CapsuleStopPolicy.stopFailureSummary(outcomes)?.let { summary ->
                    _uiState.update { it.copy(stopAlert = AgentAlert("Could not stop background work", summary)) }
                }
            } finally {
                finishStop()
            }
        }
    }

    private suspend fun <T> runStopCall(operation: suspend () -> Result<T>): Result<T> = try {
        operation()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        Result.failure(error)
    }

    private suspend fun stopError(operation: suspend () -> Result<Unit>): Throwable? =
        runStopCall(operation).exceptionOrNull()

    private fun finishStop() {
        _uiState.update { it.copy(stopping = false) }
        recomputeCapsuleState()
    }

    private fun AgentAwarenessUiState.withForceStopTarget(): AgentAwarenessUiState {
        val action = if (stopAction != null && forceStoppingId != null && stopAction.runId == forceStoppingId) {
            stopAction.copy(enabled = false, label = "Force stopping...")
        } else {
            stopAction
        }
        return copy(
            stopAction = action,
            pendingForceStopId = pendingForceStopId?.takeIf { it == action?.runId && action.enabled },
        )
    }

    /** apps/mobile/src/features/threads/ThreadDetailScreen.tsx:837-848 captures the displayed run. */
    fun requestForceStop(runId: String? = _uiState.value.forceStopTarget) {
        if (runId == null || runId != _uiState.value.forceStopTarget) return
        _uiState.update { it.copy(pendingForceStopId = runId) }
    }

    fun cancelForceStop() {
        _uiState.update { it.copy(pendingForceStopId = null) }
    }

    /**
     * apps/mobile/src/features/threads/ThreadDetailScreen.tsx:608-638.
     * Interruptions are silent; `releasing` and `shared` outcomes surface RN's post-stop alerts.
     */
    fun confirmForceStop(runId: String? = _uiState.value.pendingForceStopId) {
        if (runId == null) return
        viewModelScope.launch {
            val state = _uiState.value
            if (!lastSnapshot.canOperate || state.stopping || forceStoppingId != null) return@launch
            if (runId != state.pendingForceStopId || runId != state.forceStopTarget) return@launch
            forceStoppingId = runId
            _uiState.update { it.copy(pendingForceStopId = null, stopAlert = null) }
            recomputeCapsuleState()
            try {
                val result: Result<ForceStopResult> = runStopCall { repository.forceStop(runId) }
                result.fold(
                    onSuccess = { outcome ->
                        FloatingWorkingStatusProducer.forceStopAlert(outcome)?.let { alert ->
                            _uiState.update { it.copy(stopAlert = alert) }
                        }
                    },
                    onFailure = { error ->
                        if (error !is CancellationException) {
                            _uiState.update { it.copy(stopAlert = AgentAlert("Could not force stop the agent")) }
                        }
                    },
                )
            } finally {
                forceStoppingId = null
                finishStop()
            }
        }
    }

    /** apps/mobile/src/features/threads/floating-working-status.ts:90-126. */
    fun pressHeldStatus(held: FloatingWorkingStatus.Held) {
        if (held.canStopHeldTurn && !held.nativeTurnId.isNullOrBlank()) {
            _uiState.update { it.copy(pendingHeldStop = held) }
        } else {
            _uiState.update { it.copy(stopAlert = AgentAlert(held.label, held.description)) }
        }
    }

    fun cancelStopHeldTurn() {
        _uiState.update { it.copy(pendingHeldStop = null) }
    }

    fun confirmStopHeldTurn() {
        val held = _uiState.value.pendingHeldStop ?: return
        val nativeTurnId = held.nativeTurnId ?: return
        _uiState.update { it.copy(pendingHeldStop = null) }
        viewModelScope.launch {
            val result = runStopCall { repository.stopHeldTurn(parentThreadId, nativeTurnId) }
            result.fold(
                onSuccess = { outcome ->
                    FloatingWorkingStatusProducer.heldTurnStopAlert(outcome)?.let { alert ->
                        _uiState.update { it.copy(stopAlert = alert) }
                    }
                },
                onFailure = { error ->
                    if (error !is CancellationException) {
                        _uiState.update {
                            it.copy(
                                stopAlert = AgentAlert(
                                    title = "Could not stop the Codex turn",
                                    message = error.message.orEmpty(),
                                ),
                            )
                        }
                    }
                },
            )
        }
    }

    fun showExtensionStatusDialog(extension: ExtensionStatusSummary) {
        _uiState.update { it.copy(stopAlert = AgentAlert("Pi", extension.fullText)) }
    }

    fun dismissAlert() {
        _uiState.update { it.copy(alert = null) }
    }

    fun dismissStopMessage() {
        _uiState.update { it.copy(stopAlert = null) }
    }

    private data class DraftMenuResult(
        val sections: List<TriggerMenuSection>,
        val emptyMessage: String?,
        val error: String?,
    )

    private suspend fun loadDraftMenu(trigger: ComposerTrigger?, generation: Long) {
        val loaded = menuFor(trigger)
        if (generation != draftGeneration) return
        _uiState.update {
            it.copy(
                sections = loaded.sections,
                emptyMessage = loaded.emptyMessage,
                searchError = loaded.error,
                isSearching = false,
            )
        }
    }

    /** apps/mobile/src/features/threads/use-composer-command-menu.ts:230-287,668-741. */
    private suspend fun menuFor(trigger: ComposerTrigger?): DraftMenuResult {
        if (trigger == null) return DraftMenuResult(emptyList(), null, null)
        return when (trigger.kind) {
            ComposerTriggerKind.PATH -> {
                val parsed = ComposerTriggerMenuLogic.parseMentionQuery(trigger.query)
                if (parsed.kind == null && parsed.text.isBlank()) {
                    DraftMenuResult(listOf(ComposerTriggerMenuLogic.bareAtCategories()), null, null)
                } else {
                    val result = repository.loadMentionCandidates(parsed)
                    val candidates = result.getOrDefault(emptyList())
                    val sections = ComposerTriggerMenuLogic.rankMentions(parsed, candidates, nowMs())
                    val error = result.exceptionOrNull()?.let(::formatSearchError)
                    DraftMenuResult(
                        sections = sections,
                        emptyMessage = if (error != null) null else blankMessage(ComposerTriggerKind.PATH, trigger.query, sections),
                        error = error,
                    )
                }
            }
            ComposerTriggerKind.SKILL -> {
                val result = repository.loadSkillCandidates(trigger.query)
                val sections = rankSkills(trigger.query, result.getOrDefault(emptyList()))
                val error = result.exceptionOrNull()?.let(::formatSearchError)
                DraftMenuResult(
                    sections = sections,
                    emptyMessage = if (error != null) null else blankMessage(ComposerTriggerKind.SKILL, trigger.query, sections),
                    error = error,
                )
            }
            ComposerTriggerKind.SLASH_COMMAND -> {
                val result = repository.loadSkillCandidates(trigger.query)
                val sections = ComposerTriggerMenuLogic.slashCommands(
                    trigger.query,
                    slashContext.copy(atMessageStart = trigger.rangeStart == 0),
                    result.getOrDefault(emptyList()),
                )
                val error = result.exceptionOrNull()?.let(::formatSearchError)
                DraftMenuResult(
                    sections = sections,
                    emptyMessage = if (error != null) null else blankMessage(ComposerTriggerKind.SLASH_COMMAND, trigger.query, sections),
                    error = error,
                )
            }
            ComposerTriggerKind.PULL_REQUEST -> pullRequestMenu(trigger.query)
        }
    }

    private fun formatSearchError(error: Throwable): String =
        error.message?.trim()?.takeIf { it.isNotEmpty() } ?: "Could not search."

    private fun rankSkills(query: String, skills: List<TriggerCandidate>): List<TriggerMenuSection> {
        val trimmed = query.trim()
        val matched = if (trimmed.isEmpty()) {
            skills
        } else {
            skills.mapNotNull { skill ->
                val score = ComposerTriggerMenuLogic.scoreText(trimmed, skill.title, skill.aliases)
                    ?: return@mapNotNull null
                skill to score
            }.sortedWith(
                compareByDescending<Pair<TriggerCandidate, Double>> { it.second }.thenBy { it.first.sortKey },
            ).map { it.first }
        }
        if (matched.isEmpty()) return emptyList()
        return listOf(
            TriggerMenuSection(
                "Skills",
                matched.map { skill ->
                    TriggerMenuRow(skill.id, skill.title, skill.description, skill.insertText)
                },
            ),
        )
    }

    private fun blankMessage(
        kind: ComposerTriggerKind,
        query: String,
        sections: List<TriggerMenuSection>,
    ): String? {
        if (sections.any { it.rows.isNotEmpty() }) return null
        return ComposerTriggerMenuLogic.emptyMessage(kind, query, loading = false)
    }

    private fun stopLabels(tasks: List<BackgroundTask>): Map<String, String> {
        val labels = linkedMapOf(parentThreadId to "this thread")
        for (task in tasks) {
            val childId = task.childThreadId ?: continue
            if (task.kind != "subagent") continue
            val trimmed = task.label.trim()
            labels[childId] = if (trimmed.isEmpty()) childId else trimmed
        }
        return labels
    }

    /** '#' rows only, repository order, no frecency re-rank. use-composer-command-menu.ts:640-658. */
    private suspend fun pullRequestMenu(query: String): DraftMenuResult {
        val result = repository.loadPullRequestCandidates(query)
        val rows = result.getOrDefault(emptyList()).map { candidate ->
            TriggerMenuRow(
                id = candidate.id,
                title = "#" + candidate.number,
                description = candidate.description.takeIf { it.isNotBlank() },
                insertText = "#${candidate.number}",
                pullRequest = candidate,
            )
        }
        val sections = if (rows.isEmpty()) emptyList() else listOf(TriggerMenuSection(PULL_REQUEST_SECTION, rows))
        val error = result.exceptionOrNull()?.let(::formatSearchError)
        return DraftMenuResult(
            sections = sections,
            emptyMessage = if (error != null) null else blankMessage(ComposerTriggerKind.PULL_REQUEST, query, sections),
            error = error,
        )
    }

    /** apps/mobile/src/features/threads/use-composer-command-menu.ts:1075-1103. */
    private fun insertVisiblePullRequest(
        state: AgentAwarenessUiState,
        trigger: ComposerTrigger,
        row: TriggerMenuRow,
    ) {
        if (trigger.kind != ComposerTriggerKind.PULL_REQUEST) return
        val candidate = state.sections.flatMap { it.rows }.firstOrNull { it.id == row.id }?.pullRequest ?: return
        if (state.contextRecords.size >= COMPOSER_CONTEXT_MAX_RECORDS) {
            _uiState.update {
                it.copy(alert = AgentAlert("Too many context items", "Remove some context from the draft and try again."))
            }
            return
        }
        val record = candidate.contextRecord()
        val (next, caret) = ComposerTriggerMenuLogic.replaceTrigger(
            state.draft,
            trigger,
            pullRequestContextReference(candidate.number, record.contextId),
        )
        _uiState.update {
            it.copy(
                composer = referencedComposer(next, state.contextRecords + record),
                alert = null,
                cursor = caret,
                trigger = null,
                sections = emptyList(),
                emptyMessage = null,
                searchError = null,
                isSearching = false,
            )
        }
    }

    private fun deleteTrigger(text: String, trigger: ComposerTrigger): Pair<String, Int> {
        val start = trigger.rangeStart.coerceIn(0, text.length)
        var end = trigger.rangeEnd.coerceIn(start, text.length)
        if (end < text.length && text[end] == ' ') end += 1
        return text.removeRange(start, end) to start
    }
}
