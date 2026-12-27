package si.goat.mobile.features.settings.projectoverview.servers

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
import si.goat.mobile.features.settings.projectoverview.ProjectEditAccess

/** Sends a command to the computer and answers with the result as JSON. */
internal typealias ProjectServersSend = suspend (method: String, params: JSONObject, clientRequestId: String) -> CoreValueResult<String>

/** A step the person has to agree to first. */
internal sealed interface ProjectServerPrompt {
    data class Remove(val server: ProjectServerItem, val confirm: String) : ProjectServerPrompt
    data class Keep(val server: ProjectServerItem) : ProjectServerPrompt
    data object StopAll : ProjectServerPrompt
}

/** What went wrong. The screen has the words. */
internal sealed interface ProjectServersProblem {
    data class Refused(val message: String) : ProjectServersProblem

    /** The step may have happened. */
    data class Unsure(val message: String) : ProjectServersProblem
    data object Gone : ProjectServersProblem
    data object NotSent : ProjectServersProblem
    data object Unreadable : ProjectServersProblem
}

internal data class ProjectServersUiState(
    /** Null until the first answer. */
    val page: ProjectServersPage? = null,
    val isLoading: Boolean = false,
    /** The computer does not let this phone see them, so there is nothing to show. */
    val isHidden: Boolean = false,
    /** A step is on its way. */
    val isBusy: Boolean = false,
    /** The idle time of the open server was just started again. Nothing else on the page would show it. */
    val isIdleReset: Boolean = false,
    /** What went wrong with the last step. It stays while the list is read again, which only shows where things stand now. */
    val stepProblem: ProjectServersProblem? = null,
    val listProblem: ProjectServersProblem? = null,
    val prompt: ProjectServerPrompt? = null,
    val openId: String? = null,
    val output: ProjectServerOutput? = null,
    val isReadingOutput: Boolean = false,
    val outputProblem: ProjectServersProblem? = null,
) {
    val problem: ProjectServersProblem? get() = stepProblem ?: listProblem
    val open: ProjectServerItem? get() = page?.servers?.firstOrNull { it.id == openId }
}

/** The servers of one project on one computer. */
internal class ProjectServersViewModel(
    private val projectId: String,
    private val send: ProjectServersSend,
    private val rules: ProjectServersRules = ProjectServersRules.core,
    private val scope: CoroutineScope? = null,
    private val makeId: () -> String = { UUID.randomUUID().toString() },
) : ViewModel() {
    private sealed interface Outcome<out T> {
        data class Done<T>(val value: T) : Outcome<T>
        data class Failed(val problem: ProjectServersProblem, val kind: String? = null) : Outcome<Nothing>
    }

    private val activeScope: CoroutineScope get() = scope ?: viewModelScope
    private val _uiState = MutableStateFlow(ProjectServersUiState())
    val uiState: StateFlow<ProjectServersUiState> = _uiState.asStateFlow()

    private var access = ProjectEditAccess(canOperate = false, canWriteSettings = false)
    private var listGeneration = 0
    private var outputGeneration = 0

    fun load(access: ProjectEditAccess = this.access) {
        this.access = access
        activeScope.launch { readList() }
    }

    /** The person asks for the list, so what went wrong before is over. */
    fun refresh() {
        _uiState.update { it.copy(stepProblem = null) }
        load()
    }

    /** False when a newer reading overtook this one, whose answer is then left out. */
    private suspend fun readList(): Boolean {
        val current = ++listGeneration
        _uiState.update { it.copy(isLoading = true, listProblem = null) }
        val answer = ask(ProjectServerStep.List(projectId)) { rules.page(it, access) }
        if (current != listGeneration) return false
        _uiState.update { state ->
            when (answer) {
                is Outcome.Failed -> state.copy(
                    isLoading = false, isHidden = answer.kind == "not_allowed", listProblem = answer.problem,
                )
                is Outcome.Done -> state.copy(
                    isLoading = false, isHidden = false, page = answer.value,
                    openId = state.openId.takeIf { id -> answer.value.servers.any { it.id == id } },
                )
            }
        }
        return true
    }

    fun open(serverId: String) {
        _uiState.update { it.copy(openId = serverId, output = null, outputProblem = null, stepProblem = null, isIdleReset = false) }
        readOutput()
    }

    fun close() {
        outputGeneration++
        _uiState.update { it.copy(openId = null, prompt = null, output = null, outputProblem = null, isReadingOutput = false) }
    }

    fun readOutput() {
        val serverId = _uiState.value.openId ?: return
        val current = ++outputGeneration
        _uiState.update { it.copy(isReadingOutput = true, outputProblem = null) }
        activeScope.launch {
            val answer = ask(ProjectServerStep.Logs(serverId), rules::output)
            if (current != outputGeneration) return@launch
            _uiState.update { state ->
                when (answer) {
                    is Outcome.Failed -> state.copy(isReadingOutput = false, outputProblem = answer.problem)
                    is Outcome.Done -> state.copy(isReadingOutput = false, output = answer.value)
                }
            }
        }
    }

    fun choose(action: ProjectServerAction, server: ProjectServerItem) {
        if (_uiState.value.isBusy || !action.available) return
        if (action.confirm != null) ask(ProjectServerPrompt.Remove(server, action.confirm))
        else perform(ProjectServerStep.Act(server.id, action.action))
    }

    /** Only turning it on asks first: from then on nothing but a person ends the server. */
    fun setKeepRunning(server: ProjectServerItem, keepRunning: Boolean) {
        if (_uiState.value.isBusy || !server.canKeep || server.keepRunning == keepRunning) return
        if (keepRunning) ask(ProjectServerPrompt.Keep(server)) else perform(ProjectServerStep.Keep(server.id, keepRunning = false))
    }

    fun stopAll() {
        val state = _uiState.value
        if (!state.isBusy && state.page?.canStopAll == true) ask(ProjectServerPrompt.StopAll)
    }

    private fun ask(prompt: ProjectServerPrompt) = _uiState.update { it.copy(prompt = prompt) }

    fun dismissPrompt() = _uiState.update { it.copy(prompt = null) }

    fun agree() {
        val prompt = _uiState.value.prompt ?: return
        dismissPrompt()
        perform(
            when (prompt) {
                is ProjectServerPrompt.Remove -> ProjectServerStep.Act(prompt.server.id, "remove")
                is ProjectServerPrompt.Keep -> ProjectServerStep.Keep(prompt.server.id, keepRunning = true)
                ProjectServerPrompt.StopAll -> ProjectServerStep.StopAll(projectId)
            },
        )
    }

    /** The list is read again after every step, a failed one too: a restart or a stop of all can end halfway. */
    private fun perform(step: ProjectServerStep) {
        if (_uiState.value.isBusy) return
        _uiState.update { it.copy(isBusy = true, stepProblem = null, isIdleReset = false) }
        activeScope.launch {
            try {
                val answer = ask(step) { }
                _uiState.update { it.copy(stepProblem = (answer as? Outcome.Failed)?.problem) }
                // Busy until the page shows a list from after the step.
                @Suppress("ControlFlowWithEmptyBody")
                while (!readList()) { }
                val isReset = answer is Outcome.Done && step is ProjectServerStep.Act && step.action == "open"
                _uiState.update { it.copy(isIdleReset = isReset && it.openId == step.serverId) }
            } finally {
                _uiState.update { it.copy(isBusy = false) }
            }
            if (step is ProjectServerStep.Act && _uiState.value.openId == step.serverId) readOutput()
        }
    }

    private suspend fun <T : Any> ask(step: ProjectServerStep, read: (replyJson: String) -> T?): Outcome<T> {
        val command = rules.command(step) ?: return Outcome.Failed(ProjectServersProblem.NotSent)
        return when (val result = send(command.method, command.params, makeId())) {
            is CoreValueResult.Failure -> rules.failure(result.errorCode).let { kind ->
                val problem = when (kind) {
                    "gone" -> ProjectServersProblem.Gone
                    "unsure" -> ProjectServersProblem.Unsure(result.message)
                    else -> ProjectServersProblem.Refused(result.message)
                }
                Outcome.Failed(problem, kind)
            }
            is CoreValueResult.Success -> runCatching { JSONObject(result.value) }.getOrNull()?.optJSONObject("projectServers")
                ?.let { read(it.toString()) }?.let { Outcome.Done(it) } ?: Outcome.Failed(ProjectServersProblem.Unreadable)
        }
    }
}
