package si.goat.mobile.features.agentawareness

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

// ComposerCommandPopover.tsx:194
private const val PULL_REQUEST_SECTION = "Pull requests"

/**
 * Drives the composer trigger menu, the subagent roster, and capsule Stop.
 * Menu selection follows use-composer-command-menu.ts:320-394.
 * Background stop follows floating-working-status.ts:333-396.
 * Force stop follows ThreadDetailScreen.tsx:828-847.
 * '#' pull requests follow use-composer-command-menu.ts:640-658 and 1075-1098.
 */
data class AgentAwarenessUiState(
    val composer: ComposerInsertion = ComposerInsertion(),
    val alert: AgentAlert? = null,
    val cursor: Int = 0,
    val trigger: ComposerTrigger? = null,
    val sections: List<TriggerMenuSection> = emptyList(),
    val emptyMessage: String? = null,
    val pendingAction: ComposerTriggerAction? = null,
    val turn: ThreadTurnSubagents? = null,
    val pill: SubagentPillSegment? = null,
    val statusLabel: String? = null,
    val stopAction: CapsuleStopAction? = null,
    val stopping: Boolean = false,
    val stopAlert: AgentAlert? = null,
    val pendingForceStopId: String? = null,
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

    private var background: List<BackgroundTask> = emptyList()
    private var parentBusy: Boolean = false
    private var canOperate: Boolean = true
    private var runStop: RunStopState? = null
    private var forceStoppingId: String? = null
    private var working: Boolean = false
    private var draftGeneration = 0L

    /** apps/mobile/src/features/threads/use-composer-command-menu.ts:320-394. */
    fun onDraftChanged(
        text: String,
        cursor: Int,
        records: List<ComposerContextRecord> = _uiState.value.contextRecords,
    ) {
        val generation = ++draftGeneration
        val trigger = ComposerTriggerDetector.detect(text, cursor)
        _uiState.update {
            it.copy(
                composer = referencedComposer(text, records),
                cursor = cursor,
                trigger = trigger,
                sections = emptyList(),
                emptyMessage = null,
            )
        }
        viewModelScope.launch { loadDraftMenu(trigger, generation) }
    }

    fun selectRow(row: TriggerMenuRow) {
        ++draftGeneration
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
                        )
                    }
                }
            }
        }
    }

    fun consumePendingAction() {
        _uiState.update { it.copy(pendingAction = null) }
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
        this.background = background
        this.parentBusy = parentBusy
        this.canOperate = canOperate
        this.runStop = runStop
        val active = runs.lastOrNull { it.active && !it.rolledBack }
        working = active != null
        val turn = SubagentRoster.derive(runs, subagents)
        val now = nowMs()
        val started = if (active != null) active.startedAtMs ?: now else null
        _uiState.update { state ->
            state.copy(
                turn = turn,
                pill = SubagentRoster.pillSegment(turn),
                statusLabel = CapsuleStopPolicy.statusLabel(
                    runStop,
                    background,
                    started,
                    now,
                    backgroundWaits(background),
                ),
                stopAction = CapsuleStopPolicy.resolve(
                    runStop,
                    background,
                    state.stopping,
                    canOperate,
                    working,
                ),
            ).withForceStopTarget()
        }
    }

    /** apps/mobile/src/features/threads/floating-working-status.ts:333-396 and ThreadDetailScreen.tsx:746-756. */
    fun stopBackgroundWork() {
        viewModelScope.launch {
            if (!canOperate || _uiState.value.stopping || forceStoppingId != null) return@launch
            val tasks = background
            _uiState.update { state ->
                state.copy(
                    stopping = true,
                    stopAlert = null,
                    stopAction = CapsuleStopPolicy.resolve(runStop, tasks, true, canOperate, working),
                ).withForceStopTarget()
            }
            try {
                val ids = CapsuleStopPolicy.backgroundStopThreadIds(parentThreadId, parentBusy, tasks)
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

    private suspend fun stopError(operation: suspend () -> Result<Unit>): Throwable? = try {
        operation().exceptionOrNull()
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Exception) {
        error
    }

    private fun finishStop() {
        _uiState.update {
            it.copy(
                stopping = false,
                stopAction = CapsuleStopPolicy.resolve(runStop, background, false, canOperate, working),
            ).withForceStopTarget()
        }
    }

    private fun AgentAwarenessUiState.withForceStopTarget(): AgentAwarenessUiState {
        val action = if (stopAction != null && forceStoppingId != null && stopAction.runId == forceStoppingId) {
            stopAction.copy(enabled = false, label = "Force stopping...")
        } else stopAction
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

    /** apps/mobile/src/features/threads/ThreadDetailScreen.tsx:608-622. Interruptions are silent. */
    fun confirmForceStop(runId: String? = _uiState.value.pendingForceStopId) {
        if (runId == null) return
        viewModelScope.launch {
            val state = _uiState.value
            if (!canOperate || state.stopping || forceStoppingId != null) return@launch
            if (runId != state.pendingForceStopId || runId != state.forceStopTarget) return@launch
            forceStoppingId = runId
            _uiState.update { it.copy(pendingForceStopId = null, stopAlert = null).withForceStopTarget() }
            try {
                val error = stopError { repository.forceStop(runId) }
                if (error != null && error !is CancellationException) {
                    _uiState.update { it.copy(stopAlert = AgentAlert("Could not force stop the agent")) }
                }
            } finally {
                forceStoppingId = null
                finishStop()
            }
        }
    }

    fun dismissAlert() {
        _uiState.update { it.copy(alert = null) }
    }

    fun dismissStopMessage() {
        _uiState.update { it.copy(stopAlert = null) }
    }

    private suspend fun loadDraftMenu(trigger: ComposerTrigger?, generation: Long) {
        val (sections, empty) = menuFor(trigger)
        if (generation != draftGeneration) return
        _uiState.update {
            it.copy(
                sections = sections,
                emptyMessage = empty,
            )
        }
    }

    /** apps/mobile/src/features/threads/use-composer-command-menu.ts:230-287,668. */
    private suspend fun menuFor(
        trigger: ComposerTrigger?,
    ): Pair<List<TriggerMenuSection>, String?> {
        if (trigger == null) return emptyList<TriggerMenuSection>() to null
        return when (trigger.kind) {
            ComposerTriggerKind.PATH -> {
                val parsed = ComposerTriggerMenuLogic.parseMentionQuery(trigger.query)
                if (parsed.kind == null && parsed.text.isBlank()) {
                    listOf(ComposerTriggerMenuLogic.bareAtCategories()) to null
                } else {
                    val sections = ComposerTriggerMenuLogic.rankMentions(
                        parsed,
                        repository.mentionCandidates(parsed),
                        nowMs(),
                    )
                    sections to blankMessage(ComposerTriggerKind.PATH, trigger.query, sections)
                }
            }
            ComposerTriggerKind.SKILL -> {
                val sections = rankSkills(trigger.query, repository.skillCandidates(trigger.query))
                sections to blankMessage(ComposerTriggerKind.SKILL, trigger.query, sections)
            }
            ComposerTriggerKind.SLASH_COMMAND -> {
                val sections = ComposerTriggerMenuLogic.slashCommands(
                    trigger.query,
                    slashContext.copy(atMessageStart = trigger.rangeStart == 0),
                    repository.skillCandidates(trigger.query),
                )
                sections to blankMessage(ComposerTriggerKind.SLASH_COMMAND, trigger.query, sections)
            }
            ComposerTriggerKind.PULL_REQUEST -> pullRequestMenu(trigger.query)
        }
    }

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

    private fun backgroundWaits(tasks: List<BackgroundTask>): Boolean =
        tasks.any { task ->
            task.waiting || task.kind == "subagent" || task.kind == "background_task"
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

    /**
     * '#' rows only, repository order, no frecency re-rank. use-composer-command-menu.ts:640-658.
     */
    private suspend fun pullRequestMenu(query: String): Pair<List<TriggerMenuSection>, String?> {
        val rows = repository.pullRequestCandidates(query).map { candidate ->
            TriggerMenuRow(
                id = candidate.id,
                title = "#" + candidate.number,
                description = candidate.description.takeIf { it.isNotBlank() },
                insertText = "#${candidate.number}",
                pullRequest = candidate,
            )
        }
        val sections = if (rows.isEmpty()) emptyList() else listOf(TriggerMenuSection(PULL_REQUEST_SECTION, rows))
        return sections to blankMessage(ComposerTriggerKind.PULL_REQUEST, query, sections)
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
