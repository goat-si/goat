package si.goat.mobile.features.settings.machines.cloudagents

import android.os.SystemClock
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import java.util.UUID
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult

/** Sends a cloud_agent request to the machine and answers with the result as JSON. */
internal typealias CloudAgentsSend = suspend (method: String, params: JSONObject, clientRequestId: String) -> CoreValueResult<String>

/** A step the person has to agree to first. */
internal data class CloudAgentPrompt(val session: CloudAgentSession, val action: CloudAgentAction)

/** What went wrong. The screen has the words. */
internal sealed interface CloudAgentsProblem {
    data class Refused(val message: String) : CloudAgentsProblem

    /** The step may have happened. */
    data class Unsure(val message: String) : CloudAgentsProblem
    data object NotSent : CloudAgentsProblem
    data object Unreadable : CloudAgentsProblem
    data object LimitTooLow : CloudAgentsProblem
}

internal data class CloudAgentsUiState(
    val isLoading: Boolean = false,
    val isLoaded: Boolean = false,
    val sessions: List<CloudAgentSession> = emptyList(),
    val needsYou: Int = 0,
    val working: Int = 0,
    val nextCursor: String? = null,
    val busySessionId: String? = null,
    val problem: CloudAgentsProblem? = null,
    val prompt: CloudAgentPrompt? = null,
    /** Dollars, as the person types them. */
    val newLimit: String = "",
    /** A session that just started and was not opened yet. */
    val startedId: String? = null,
)

/**
 * The steps without a definite answer, by session of one computer. They outlive the page, so a step that is tried after the page was closed uses its
 * old request id. Used on the main thread only.
 */
internal class CloudAgentsHeldSteps {
    /** [outcome] is the shared core's word for it. */
    data class Step(val requestId: String, val outcome: String, val sentAtMs: Long)

    /** [request] tells whether a new start is the same one. */
    data class Start(val request: String, val step: Step)

    val steps = HashMap<CloudAgentStep.Act, Step>()

    /** The one start without a definite answer. */
    var start: Start? = null

    companion object {
        private val byComputer = HashMap<String, CloudAgentsHeldSteps>()

        fun of(environmentId: String): CloudAgentsHeldSteps = byComputer.getOrPut(environmentId, ::CloudAgentsHeldSteps)
    }
}

/** The cloud sessions of one machine. */
internal class CloudAgentsViewModel(
    private val send: CloudAgentsSend,
    private val held: CloudAgentsHeldSteps,
    private val rules: CloudAgentsRules = CloudAgentsRules.core,
    /** Milliseconds that only go up. */
    private val nowMs: () -> Long = SystemClock::elapsedRealtime,
    private val scope: CoroutineScope? = null,
    private val makeId: () -> String = { UUID.randomUUID().toString() },
    private val startRules: CloudStartRules = CloudStartRules.core,
    private val projects: () -> List<CloudStartProject> = { emptyList() },
) : ViewModel() {
    private sealed interface Outcome<out T> {
        data class Done<T>(val value: T) : Outcome<T>
        data class Failed(val problem: CloudAgentsProblem, val code: String? = null) : Outcome<Nothing>
    }

    private val activeScope: CoroutineScope get() = scope ?: viewModelScope
    private val _uiState = MutableStateFlow(CloudAgentsUiState())
    val uiState: StateFlow<CloudAgentsUiState> = _uiState.asStateFlow()

    private var overview = ""
    private var generation = 0

    /** The start pages by the session they go on from. They outlive a page, so going back loses no text and a start that runs is seen again. */
    private val starts = HashMap<String?, CloudStartModel>()

    /** The page of a new session, or of a handoff from a session's repository and branch. */
    fun startPage(handoffFrom: String? = null): CloudStartModel = starts.getOrPut(handoffFrom) {
        val from = _uiState.value.sessions.firstOrNull { it.id == handoffFrom }
        CloudStartModel(
            send = send, held = held, sessionRules = rules, rules = startRules, nowMs = nowMs, scope = activeScope, makeId = makeId, projects = projects,
            handoff = from?.repository?.let { CloudStartPlace(it, from.branch) },
            onStarted = { session ->
                starts.remove(handoffFrom)
                _uiState.update { state ->
                    state.with(listOf(session) + state.sessions.filter { it.id != session.id }).copy(isLoaded = true, startedId = session.id)
                }
                load()
            },
        )
    }

    fun startedIsOpen() = _uiState.update { it.copy(startedId = null) }

    fun load() {
        val current = ++generation
        _uiState.update { it.copy(isLoading = true, problem = null) }
        activeScope.launch {
            val page = when (val answer = answer(CloudAgentStep.Overview)) {
                is Outcome.Failed -> answer
                is Outcome.Done -> {
                    if (current == generation) overview = answer.value
                    val listed = nowMs()
                    projection(CloudAgentStep.List(cursor = null)).also { if (it is Outcome.Done) settleStart(listed) }
                }
            }
            if (current != generation) return@launch
            _uiState.update {
                when (page) {
                    is Outcome.Failed -> it.copy(isLoading = false, problem = page.problem)
                    is Outcome.Done -> it.copy(
                        isLoading = false, isLoaded = true, sessions = page.value.sessions, nextCursor = page.value.nextCursor,
                        needsYou = page.value.needsYou, working = page.value.working,
                    )
                }
            }
        }
    }

    /** The computer lists a session before it asks the provider, so a list from after a start shows what became of it. */
    private fun settleStart(listedMs: Long) {
        val step = held.start?.step ?: return
        if (rules.refreshSettles(step.outcome, listedMs - step.sentAtMs)) held.start = null
    }

    fun loadMore() {
        val cursor = _uiState.value.nextCursor ?: return
        val current = generation
        activeScope.launch {
            val page = projection(CloudAgentStep.List(cursor))
            if (current != generation || _uiState.value.nextCursor != cursor) return@launch
            _uiState.update { state ->
                when (page) {
                    is Outcome.Failed -> state.copy(problem = page.problem)
                    is Outcome.Done -> {
                        val known = state.sessions.mapTo(HashSet()) { it.id }
                        state.with(state.sessions + page.value.sessions.filter { it.id !in known }).copy(nextCursor = page.value.nextCursor)
                    }
                }
            }
        }
    }

    /** Asks the provider about one session. The machine stays asleep. */
    fun refresh(id: String) = change(id) {
        val start = nowMs()
        projection(CloudAgentStep.Open(id)).also { page ->
            if (page is Outcome.Done) {
                held.steps.entries.removeAll { (step, tried) -> step.id == id && rules.refreshSettles(tried.outcome, start - tried.sentAtMs) }
            }
        }
    }

    fun choose(action: CloudAgentAction, session: CloudAgentSession) {
        if (_uiState.value.busySessionId != null || !action.available) return
        if (action.confirm != null) {
            _uiState.update { it.copy(prompt = CloudAgentPrompt(session, action), newLimit = "") }
        } else {
            perform(CloudAgentStep.Act(session.id, action.action, isAgreed = false, maxCostCents = null))
        }
    }

    fun typeLimit(text: String) = _uiState.update { it.copy(newLimit = text) }

    fun dismissPrompt() = _uiState.update { it.copy(prompt = null) }

    fun agree() {
        val state = _uiState.value
        val prompt = state.prompt ?: return
        val raises = prompt.action.action == "raise_budget"
        val cents = if (raises) rules.limitCents(state.newLimit, prompt.session.maxCostCents) else null
        _uiState.update { it.copy(prompt = null) }
        if (raises && cents == null) {
            _uiState.update { it.copy(problem = CloudAgentsProblem.LimitTooLow) }
            return
        }
        perform(CloudAgentStep.Act(prompt.session.id, prompt.action.action, isAgreed = true, maxCostCents = cents))
    }

    private fun perform(step: CloudAgentStep.Act) = change(step.id) {
        val earlier = held.steps[step]
        // Held before it is sent, so a page that is closed meanwhile does not lose it.
        val tried = CloudAgentsHeldSteps.Step(
            requestId = earlier?.requestId ?: makeId(),
            outcome = earlier?.outcome ?: rules.stepOutcome(step.action, null, null),
            // The computer only repeats "unknown", so this try runs nothing.
            sentAtMs = earlier?.takeIf { it.outcome == "unknown" }?.sentAtMs ?: nowMs(),
        )
        held.steps[step] = tried
        val page = projection(step, tried.requestId)
        if (page !is Outcome.Failed) {
            held.steps.remove(step)
            // The answer may be the one of the earlier try, from long ago.
            return@change if (earlier == null) page else projection(CloudAgentStep.Open(step.id)) as? Outcome.Done ?: page
        }
        val outcome = rules.stepOutcome(step.action, page.code, earlier?.outcome)
        if (outcome == "refused" || outcome == "repeatable") held.steps.remove(step) else held.steps[step] = tried.copy(outcome = outcome)
        val message = (page.problem as? CloudAgentsProblem.Refused)?.message
        if (outcome == "refused" || message == null) page else page.copy(problem = CloudAgentsProblem.Unsure(message))
    }

    private fun change(id: String, step: suspend () -> Outcome<CloudAgentsProjection>) {
        if (_uiState.value.busySessionId != null) return
        _uiState.update { it.copy(busySessionId = id, problem = null) }
        activeScope.launch {
            try {
                when (val page = step()) {
                    is Outcome.Failed -> _uiState.update { it.copy(problem = page.problem) }
                    is Outcome.Done -> page.value.sessions.firstOrNull()?.let { next ->
                        _uiState.update { state ->
                            state.with(state.sessions.map { if (it.id == id) next else it })
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busySessionId = null) }
            }
        }
    }

    /** The tones are the core's. */
    private fun CloudAgentsUiState.with(sessions: List<CloudAgentSession>) = copy(
        sessions = sessions, needsYou = sessions.count { it.tone == "needs_you" }, working = sessions.count { it.tone == "working" },
    )

    private suspend fun projection(step: CloudAgentStep, requestId: String = makeId()): Outcome<CloudAgentsProjection> =
        when (val answer = answer(step, requestId)) {
            is Outcome.Failed -> answer
            is Outcome.Done -> rules.projection(answer.value, overview)?.let { Outcome.Done(it) }
                ?: Outcome.Failed(CloudAgentsProblem.Unreadable)
        }

    private suspend fun answer(step: CloudAgentStep, requestId: String = makeId()): Outcome<String> {
        val request = rules.requestFor(step) ?: return Outcome.Failed(CloudAgentsProblem.NotSent, code = "invalid_request")
        return when (val answer = send.ask(request, requestId)) {
            is CloudAgentsAnswer.Failed -> Outcome.Failed(answer.problem, answer.code)
            is CloudAgentsAnswer.Done -> Outcome.Done(answer.json)
        }
    }
}
