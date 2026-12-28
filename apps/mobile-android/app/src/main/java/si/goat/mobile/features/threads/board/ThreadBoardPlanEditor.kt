package si.goat.mobile.features.threads.board

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.liveview.overlay.Wave11FText

// The host's limits (goat2-board validate_plan, BOARD_PLAN_MAX_OUTCOMES), counted in Unicode code points.
internal const val BOARD_PLAN_GOAL_TITLE_LIMIT = 200
internal const val BOARD_PLAN_GOAL_LINE_LIMIT = 500
internal const val BOARD_PLAN_OUTCOME_LIMIT = 500
internal const val BOARD_PLAN_MAX_OUTCOMES = 64

internal const val BOARD_PLAN_GOAL_TITLE = "goal.title"
internal const val BOARD_PLAN_GOAL_LINE = "goal.line"

enum class BoardPlanEditorPhase { LOADING, READY, FAILED }

/** One edit of the board's plan, on top of the revision it was read at (iOS ThreadBoardPlanEditorModel). */
data class BoardPlanEditorState(
    val phase: BoardPlanEditorPhase = BoardPlanEditorPhase.LOADING,
    val baseline: BoardPlanView = BoardPlanView(),
    val goalTitle: String = "",
    val goalLine: String = "",
    val outcomes: List<BoardPlanOutcomeInput> = emptyList(),
    val newOutcome: String = "",
    val isSaving: Boolean = false,
    val notice: Wave11FText? = null,
    /** The plan moved and its new revision could not be read yet, so a save would be refused again. */
    val needsReload: Boolean = false,
    /** What happened elsewhere to a field the person also changed, by outcome id or goal field. */
    val changedElsewhere: Map<String, Wave11FText> = emptyMap(),
) {
    val isDirty: Boolean
        get() = phase == BoardPlanEditorPhase.READY && (
            goalTitle != baseline.goal?.title.orEmpty() ||
                goalLine != baseline.goal?.line.orEmpty() ||
                outcomes != baseline.outcomes.map(::planOutcomeInput) ||
                newOutcome.isNotBlank()
            )

    /** Closing the sheet now would lose edits or the answer to a save. */
    val holdsSheet: Boolean get() = isDirty || isSaving

    /** Why the host would refuse this plan, or null when it can be saved. */
    val problem: Wave11FText?
        get() {
            val title = goalTitle.trim()
            val line = goalLine.trim()
            val kept = baseline.outcomes.associate { it.id to it.text }
            val total = outcomes.size + if (newOutcome.isBlank()) 0 else 1
            return when {
                title.isEmpty() != line.isEmpty() -> Wave11FText.Res(R.string.b22_plan_goal_incomplete)
                title.characterCount() > BOARD_PLAN_GOAL_TITLE_LIMIT ->
                    Wave11FText.Res(R.string.b22_plan_goal_title_long, BOARD_PLAN_GOAL_TITLE_LIMIT)
                line.characterCount() > BOARD_PLAN_GOAL_LINE_LIMIT ->
                    Wave11FText.Res(R.string.b22_plan_goal_line_long, BOARD_PLAN_GOAL_LINE_LIMIT)
                outcomes.any { it.text.isBlank() && kept[it.id] != it.text } -> Wave11FText.Res(R.string.b22_plan_outcome_empty)
                (outcomes.map { it.text } + newOutcome).any { it.trim().characterCount() > BOARD_PLAN_OUTCOME_LIMIT } ->
                    Wave11FText.Res(R.string.b22_plan_outcome_long, BOARD_PLAN_OUTCOME_LIMIT)
                total > BOARD_PLAN_MAX_OUTCOMES -> Wave11FText.Res(R.string.b22_plan_outcomes_full, BOARD_PLAN_MAX_OUTCOMES)
                else -> null
            }
        }

    val canSave: Boolean
        get() = phase == BoardPlanEditorPhase.READY && isDirty && !isSaving && !needsReload && problem == null

    val canAddOutcome: Boolean
        get() = !isSaving && newOutcome.isNotBlank() && outcomes.size < BOARD_PLAN_MAX_OUTCOMES

    /** The line above the form: why Save is off comes before an older notice, unless the plan must be read again first. */
    val message: Wave11FText?
        get() = if (needsReload) notice else problem.takeIf { isDirty } ?: notice

    private fun String.characterCount(): Int = codePointCount(0, length)
}

internal fun planOutcomeInput(outcome: BoardOutcome): BoardPlanOutcomeInput =
    BoardPlanOutcomeInput(outcome.id, outcome.text, outcome.channel?.takeIf(String::isNotEmpty), outcome.members)

/**
 * Edits the goal and outcomes of one plan and saves them as one revision. When the plan changed meanwhile, the
 * person's edits are put on top of the plan that won and nothing is saved until they save again.
 */
class ThreadBoardPlanEditor(
    private val boardId: String,
    private val client: ThreadBoardClient,
    private val scope: CoroutineScope,
    private val newId: () -> String,
) {
    private val _state = MutableStateFlow(BoardPlanEditorState())
    val state: StateFlow<BoardPlanEditorState> = _state.asStateFlow()

    fun load() {
        _state.value = BoardPlanEditorState()
        scope.launch {
            val plan = readPlan()
            _state.value = if (plan == null) BoardPlanEditorState(phase = BoardPlanEditorPhase.FAILED) else editing(plan)
        }
    }

    fun setGoalTitle(text: String) = edit { it.copy(goalTitle = text) }

    fun setGoalLine(text: String) = edit { it.copy(goalLine = text) }

    fun setNewOutcome(text: String) = edit { it.copy(newOutcome = text) }

    fun setOutcome(id: String, text: String) = edit { state ->
        state.copy(outcomes = state.outcomes.map { if (it.id == id) it.copy(text = text) else it })
    }

    fun removeOutcome(id: String) = edit { state -> state.copy(outcomes = state.outcomes.filterNot { it.id == id }) }

    fun addOutcome() = edit { if (it.canAddOutcome) it.withNewOutcome() else it }

    private fun edit(change: (BoardPlanEditorState) -> BoardPlanEditorState) =
        _state.update { if (it.phase != BoardPlanEditorPhase.READY || it.isSaving) it else change(it) }

    private fun BoardPlanEditorState.withNewOutcome(): BoardPlanEditorState =
        if (newOutcome.isBlank()) this
        else copy(outcomes = outcomes + BoardPlanOutcomeInput(newId(), newOutcome.trim()), newOutcome = "")

    fun save(onSaved: () -> Unit) {
        val before = _state.value
        if (!before.canSave) return
        val sending = before.withNewOutcome().copy(isSaving = true, notice = null)
        if (!_state.compareAndSet(before, sending)) return
        scope.launch {
            try {
                val result = try {
                    client.updatePlan(boardId, sending.toInput())
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    BoardWriteResult.Refused("unavailable")
                }
                when {
                    result is BoardWriteResult.Ok -> onSaved()
                    result is BoardWriteResult.Refused && result.code == BOARD_PLAN_CONFLICT_CODE -> mergeLatest()
                    else -> _state.update { it.copy(notice = Wave11FText.Res(R.string.b22_plan_save_failed)) }
                }
            } finally {
                _state.update { it.copy(isSaving = false) }
            }
        }
    }

    /** Reads the plan again after a conflict whose first read failed. */
    fun reviewLatest() {
        val before = _state.value
        if (!before.needsReload || before.isSaving || !_state.compareAndSet(before, before.copy(isSaving = true))) return
        scope.launch {
            try {
                mergeLatest()
            } finally {
                _state.update { it.copy(isSaving = false) }
            }
        }
    }

    private suspend fun mergeLatest() {
        _state.update { it.copy(notice = Wave11FText.Res(R.string.b22_plan_conflict), needsReload = true) }
        val latest = readPlan() ?: return
        _state.update { mergeBoardPlan(it, latest) }
    }

    /** The form keys its rows by the id of the outcome, so a plan that names one twice keeps the last. */
    private suspend fun readPlan(): BoardPlanView? = try {
        client.readPlan(boardId)?.let { it.copy(outcomes = deduplicateBoardOutcomes(it.outcomes)) }
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        null
    }

    private fun editing(plan: BoardPlanView) = BoardPlanEditorState(
        phase = BoardPlanEditorPhase.READY,
        baseline = plan,
        goalTitle = plan.goal?.title.orEmpty(),
        goalLine = plan.goal?.line.orEmpty(),
        outcomes = plan.outcomes.map(::planOutcomeInput),
    )

    private fun BoardPlanEditorState.toInput(): BoardPlanInput {
        val kept = baseline.outcomes.associate { it.id to it.text }
        val title = goalTitle.trim()
        return BoardPlanInput(
            expectedRevision = baseline.revision,
            goal = if (title.isEmpty()) null else BoardGoal(title, goalLine.trim()),
            outcomes = outcomes.map { if (kept[it.id] == it.text) it else it.copy(text = it.text.trim()) },
        )
    }
}

/** Puts the edits of [state] on top of [latest], and says where both sides changed one field. */
internal fun mergeBoardPlan(state: BoardPlanEditorState, latest: BoardPlanView): BoardPlanEditorState {
    val base = state.baseline
    val baseTitle = base.goal?.title.orEmpty()
    val baseLine = base.goal?.line.orEmpty()
    val theirTitle = latest.goal?.title.orEmpty()
    val theirLine = latest.goal?.line.orEmpty()
    return state.copy(
        baseline = latest,
        goalTitle = if (state.goalTitle == baseTitle) theirTitle else state.goalTitle,
        goalLine = if (state.goalLine == baseLine) theirLine else state.goalLine,
        outcomes = mergeBoardOutcomes(
            base.outcomes.map(::planOutcomeInput), state.outcomes, latest.outcomes.map(::planOutcomeInput),
        ),
        needsReload = false,
        changedElsewhere = buildMap {
            fun compare(field: String, old: String, mine: String, theirs: String?) {
                if (mine == old || theirs == old || theirs == mine) return
                put(
                    field,
                    if (theirs.isNullOrEmpty()) Wave11FText.Res(R.string.b22_plan_removed_elsewhere)
                    else Wave11FText.Res(R.string.b22_plan_changed_elsewhere, theirs),
                )
            }
            compare(BOARD_PLAN_GOAL_TITLE, baseTitle, state.goalTitle, theirTitle)
            compare(BOARD_PLAN_GOAL_LINE, baseLine, state.goalLine, theirLine)
            val mine = state.outcomes.associate { it.id to it.text }
            val theirs = latest.outcomes.associate { it.id to it.text }
            for (outcome in base.outcomes) {
                val own = mine[outcome.id]
                val other = theirs[outcome.id]
                if (own != null) compare(outcome.id, outcome.text, own, other)
                else if (other != null && other != outcome.text) {
                    put(outcome.id, Wave11FText.Res(R.string.b22_plan_removed_here_changed_elsewhere))
                }
            }
        },
    )
}

/**
 * Keeps every change made elsewhere and every change the person made. An outcome one side edited and the other removed
 * stays. When both edited one outcome the person's text stays.
 */
internal fun mergeBoardOutcomes(
    base: List<BoardPlanOutcomeInput>,
    edited: List<BoardPlanOutcomeInput>,
    latest: List<BoardPlanOutcomeInput>,
): List<BoardPlanOutcomeInput> {
    val baseText = base.associate { it.id to it.text }
    val mine = edited.associateBy { it.id }
    val latestIds = latest.mapTo(HashSet()) { it.id }
    val merged = latest.mapNotNull { theirs ->
        val own = mine[theirs.id]
        when {
            own == null -> theirs.takeIf { baseText[theirs.id] != theirs.text }
            own.text == baseText[theirs.id] -> theirs
            else -> theirs.copy(text = own.text)
        }
    }
    return merged + edited.filter { it.id !in latestIds && baseText[it.id] != it.text }
}
