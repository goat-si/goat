package si.goat.mobile.features.settings.machines.cloudagents

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject

internal sealed interface CloudStartCheck {
    data object None : CloudStartCheck
    data object Checking : CloudStartCheck
    data class Done(val check: CloudRepositoryCheck) : CloudStartCheck
    data class Failed(val problem: CloudAgentsProblem) : CloudStartCheck

    val state: String? get() = (this as? Done)?.check?.state
}

/** Why the last start or load did not go through. The screen has the words. */
internal sealed interface CloudStartNotice {
    /** The core's code. */
    data class Refused(val code: String) : CloudStartNotice
    data class Failed(val problem: CloudAgentsProblem) : CloudStartNotice

    /** The session may have started. */
    data class Unsure(val problem: CloudAgentsProblem) : CloudStartNotice
}

internal data class CloudStartUiState(
    val isHandoff: Boolean,
    val form: CloudStartForm? = null,
    val loadProblem: CloudAgentsProblem? = null,
    val projects: List<CloudStartProject> = emptyList(),
    val place: CloudStartPlace? = null,
    val check: CloudStartCheck = CloudStartCheck.None,
    /** The person starts although the access could not be verified. */
    val isAgreed: Boolean = false,
    val isStarting: Boolean = false,
    val notice: CloudStartNotice? = null,
    /** An earlier start may be running. The person has to say that this one is meant as another. */
    val asksForAnother: Boolean = false,
    val message: String = "",
) {
    /** The core refuses the same starts. This only keeps the button from promising one. */
    val canStart: Boolean
        get() = !isStarting && form != null && form.problem == null && message.isNotBlank() &&
            (place == null || check.state == "ready" || (check.state == "unverified" && isAgreed))
}

/** A new cloud session, or a handoff that goes on from a session's branch. */
internal class CloudStartModel(
    private val send: CloudAgentsSend,
    private val held: CloudAgentsHeldSteps,
    private val sessionRules: CloudAgentsRules,
    private val rules: CloudStartRules,
    private val nowMs: () -> Long,
    private val scope: CoroutineScope,
    private val makeId: () -> String,
    private val projects: () -> List<CloudStartProject>,
    handoff: CloudStartPlace?,
    private val onStarted: (CloudAgentSession) -> Unit,
) {
    private val _uiState = MutableStateFlow(CloudStartUiState(isHandoff = handoff != null, place = handoff))
    val uiState: StateFlow<CloudStartUiState> = _uiState.asStateFlow()

    private var overview = ""
    private var readTurn = 0
    private var overviewTurn = 0
    private var checkTurn = 0
    private var checked: CloudStartChecked? = null

    fun load() {
        if (_uiState.value.isStarting) return
        _uiState.update { it.copy(loadProblem = null, projects = projects()) }
        scope.launch {
            when (val problem = readAccounts()) {
                null -> checkRepository(refresh = false)
                else -> _uiState.update {
                    if (it.form == null) it.copy(loadProblem = problem) else it.copy(notice = CloudStartNotice.Failed(problem))
                }
            }
        }
    }

    fun type(text: String) = _uiState.update { it.copy(message = text) }

    fun change(change: CloudStartChange) {
        val before = _uiState.value
        val choice = before.form?.choice
        if (before.isStarting || choice == null) return
        val next = rules.form(overview, choice, change) ?: return
        val isOther = next.choice.account != choice.account
        _uiState.update { it.copy(form = next, notice = null, isAgreed = it.isAgreed && !isOther) }
        if (isOther) check()
    }

    fun workIn(place: CloudStartPlace?) {
        val before = _uiState.value
        if (before.isStarting || before.isHandoff || before.place == place) return
        _uiState.update { it.copy(place = place, isAgreed = false, notice = null) }
        check()
    }

    fun agree() = _uiState.update { it.copy(isAgreed = true) }

    fun check(refresh: Boolean = false) {
        scope.launch { checkRepository(refresh) }
    }

    fun dismissQuestion() = _uiState.update { it.copy(asksForAnother = false) }

    /** [isAnother]: the person knows that an earlier start may be running. */
    fun start(isAnother: Boolean = false) {
        if (_uiState.value.isStarting) return
        _uiState.update { it.copy(isStarting = true, notice = null, asksForAnother = false) }
        scope.launch {
            try {
                startNow(isAnother)?.let(onStarted)
            } finally {
                _uiState.update { it.copy(isStarting = false) }
            }
        }
    }

    /**
     * Asks whether the account reaches the repository. The provider can name the account's models meanwhile, so the accounts are read again
     * after it.
     */
    private suspend fun checkRepository(refresh: Boolean) {
        val turn = ++checkTurn
        checked = null
        val state = _uiState.value
        val choice = state.form?.choice
        val account = choice?.account
        val place = state.place
        val request = if (place == null || account == null) {
            null
        } else {
            rules.request(overview, CloudStartStep.Check(choice, place, refresh)) as? CloudStartRequest.Built
        }
        if (place == null || account == null || request == null) {
            _uiState.update { it.copy(check = CloudStartCheck.None) }
            return
        }
        _uiState.update { it.copy(check = CloudStartCheck.Checking) }
        val answer = send.ask(request.json, makeId())
        if (turn != checkTurn) return
        val result = when (answer) {
            is CloudAgentsAnswer.Failed -> CloudStartCheck.Failed(answer.problem)
            is CloudAgentsAnswer.Done -> rules.check(answer.json)?.let { CloudStartCheck.Done(it) }
                ?: CloudStartCheck.Failed(CloudAgentsProblem.Unreadable)
        }
        _uiState.update { it.copy(check = result) }
        if (result is CloudStartCheck.Done) checked = CloudStartChecked(account, place, result.check.state)
        // Without an answer the accounts stay as they were. A start reads them once more.
        if (result is CloudStartCheck.Done) readAccounts()
    }

    private suspend fun startNow(isAnother: Boolean): CloudAgentSession? {
        // The account can have lost the model since it was chosen, so the accounts are read right before the request is built.
        readAccounts()?.let { problem ->
            _uiState.update { it.copy(notice = CloudStartNotice.Failed(problem)) }
            return null
        }
        val state = _uiState.value
        val form = state.form ?: return null
        val step = CloudStartStep.Start(form.choice, state.message, state.place, checked, state.isAgreed)
        return when (val request = rules.request(overview, step)) {
            // The page names a choice that is gone next to where it is changed.
            is CloudStartRequest.Refused -> {
                if (form.problem == null) _uiState.update { it.copy(notice = CloudStartNotice.Refused(request.code)) }
                null
            }
            is CloudStartRequest.Built -> run(request.json, isAnother)
        }
    }

    /** The computer never runs one request id twice. It is kept until the outcome is known, also while the page is closed. */
    private suspend fun run(request: JSONObject, isAnother: Boolean): CloudAgentSession? {
        if (isAnother) held.start = null
        val earlier = held.start
        val print = request.toString()
        val retry = rules.retry(earlier?.step?.outcome, earlier?.request == print)
        if (retry == "ask") {
            _uiState.update { it.copy(asksForAnother = true) }
            return null
        }
        val repeated = earlier?.step.takeIf { retry == "repeat" }
        val tried = CloudAgentsHeldSteps.Step(
            requestId = repeated?.requestId ?: makeId(),
            outcome = repeated?.outcome ?: sessionRules.stepOutcome("start", null, null),
            sentAtMs = nowMs(),
        )
        held.start = CloudAgentsHeldSteps.Start(print, tried)
        val failed = when (val answer = send.ask(request, tried.requestId)) {
            is CloudAgentsAnswer.Failed -> answer
            is CloudAgentsAnswer.Done -> {
                val session = sessionRules.projection(answer.json, overview)?.sessions?.firstOrNull()
                if (session != null) {
                    held.start = null
                    return session
                }
                CloudAgentsAnswer.Failed(CloudAgentsProblem.Unreadable)
            }
        }
        val outcome = sessionRules.stepOutcome("start", failed.code, repeated?.outcome)
        val isRefused = outcome == "refused"
        held.start = if (isRefused) null else CloudAgentsHeldSteps.Start(print, tried.copy(outcome = outcome))
        val notice = if (isRefused) CloudStartNotice.Failed(failed.problem) else CloudStartNotice.Unsure(failed.problem)
        _uiState.update { it.copy(notice = notice) }
        return null
    }

    /** Null when the accounts were read. */
    private suspend fun readAccounts(): CloudAgentsProblem? {
        val request = sessionRules.requestFor(CloudAgentStep.Overview) ?: return CloudAgentsProblem.NotSent
        val turn = ++readTurn
        val answer = when (val answer = send.ask(request, makeId())) {
            is CloudAgentsAnswer.Failed -> return answer.problem
            is CloudAgentsAnswer.Done -> answer.json
        }
        // An answer that was asked for later is already here, and it knows more.
        if (turn < overviewTurn) return null
        // The choice is read after the wait, because the person can have changed it.
        val next = rules.form(answer, _uiState.value.form?.choice ?: CloudStartChoice()) ?: return CloudAgentsProblem.Unreadable
        overview = answer
        overviewTurn = turn
        _uiState.update { it.copy(form = next) }
        return null
    }
}
