package si.goat.mobile.features.settings.machines.cloudagents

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
)

/** The cloud sessions of one machine. */
internal class CloudAgentsViewModel(
    private val send: CloudAgentsSend,
    private val rules: CloudAgentsRules = CloudAgentsRules.core,
    private val scope: CoroutineScope? = null,
    private val makeId: () -> String = { UUID.randomUUID().toString() },
) : ViewModel() {
    private sealed interface Outcome<out T> {
        data class Done<T>(val value: T) : Outcome<T>
        data class Failed(val problem: CloudAgentsProblem, val isDefinite: Boolean) : Outcome<Nothing>
    }

    private val activeScope: CoroutineScope get() = scope ?: viewModelScope
    private val _uiState = MutableStateFlow(CloudAgentsUiState())
    val uiState: StateFlow<CloudAgentsUiState> = _uiState.asStateFlow()

    private var overview = ""
    private var generation = 0

    /** The request id of a step without a definite answer. Sending the step again uses it, so it never runs twice. */
    private val openRequests = HashMap<CloudAgentStep.Act, String>()

    fun load() {
        val current = ++generation
        _uiState.update { it.copy(isLoading = true, problem = null) }
        activeScope.launch {
            val page = when (val answer = answer(CloudAgentStep.Overview)) {
                is Outcome.Failed -> answer
                is Outcome.Done -> {
                    if (current == generation) overview = answer.value
                    projection(CloudAgentStep.List(cursor = null))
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
                        state.copy(
                            sessions = state.sessions + page.value.sessions.filter { it.id !in known }, nextCursor = page.value.nextCursor,
                            needsYou = state.needsYou + page.value.needsYou, working = state.working + page.value.working,
                        )
                    }
                }
            }
        }
    }

    /** Asks the provider about one session. The machine stays asleep. */
    fun refresh(id: String) = change(id) { projection(CloudAgentStep.Open(id)) }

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
        val requestId = openRequests.getOrPut(step, makeId)
        val page = projection(step, requestId)
        when {
            page is Outcome.Failed && !page.isDefinite -> {
                val message = (page.problem as? CloudAgentsProblem.Refused)?.message
                if (message == null) page else page.copy(problem = CloudAgentsProblem.Unsure(message))
            }
            else -> page.also { openRequests.remove(step) }
        }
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
                            val sessions = state.sessions.map { if (it.id == id) next else it }
                            // The tones are the core's.
                            state.copy(
                                sessions = sessions, needsYou = sessions.count { it.tone == "needs_you" },
                                working = sessions.count { it.tone == "working" },
                            )
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busySessionId = null) }
            }
        }
    }

    private suspend fun projection(step: CloudAgentStep, requestId: String = makeId()): Outcome<CloudAgentsProjection> =
        when (val answer = answer(step, requestId)) {
            is Outcome.Failed -> answer
            is Outcome.Done -> rules.projection(answer.value, overview)?.let { Outcome.Done(it) }
                ?: Outcome.Failed(CloudAgentsProblem.Unreadable, isDefinite = false)
        }

    private suspend fun answer(step: CloudAgentStep, requestId: String = makeId()): Outcome<String> {
        val request = rules.requestFor(step) ?: return Outcome.Failed(CloudAgentsProblem.NotSent, isDefinite = true)
        return when (val result = send("cloud_agent", JSONObject().put("request", request), requestId)) {
            is CoreValueResult.Failure ->
                Outcome.Failed(CloudAgentsProblem.Refused(result.message), isDefinite = rules.isDefinite(result.errorCode))
            is CoreValueResult.Success -> runCatching { JSONObject(result.value) }.getOrNull()?.optJSONObject("cloudAgent")
                ?.let { Outcome.Done(it.toString()) } ?: Outcome.Failed(CloudAgentsProblem.Unreadable, isDefinite = false)
        }
    }
}
