package si.goat.mobile.features.threads.newtask

import java.lang.ref.WeakReference
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskDefaultMachine
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.LiveGoatBotModelSelection
import si.goat.mobile.features.settings.AttachedLiveSettings
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.usage.ModelSwitchOptionsSanitizer

/**
 * The defaults a new task starts with, read from what each computer already sends: the project's workspace and model
 * (`projects`), "Start from remote" and "Default machine" (`settings`), and the fleet's Home machine.
 */
internal class LiveNewTaskDefaults(private val runtime: LiveGoatCoreClientRuntime) {
    private data class ProjectDefaults(val workspaceMode: NewTaskWorkspaceMode?, val model: String?)

    private val projects = ConcurrentHashMap<String, Map<String, ProjectDefaults>>()
    private val frames = MutableStateFlow(0L)

    /** Changes whenever [applyTo] may answer differently. */
    val version: Flow<Long> = combine(frames, NewTaskLocalPrefs.version, runtime.frames.fleetVersion) { a, b, c -> a + b + c }

    init {
        // The bus lives as long as the process, a client does not.
        val self = WeakReference(this)
        var stop: (() -> Unit)? = null
        stop = HostLiveFeatureFrameBus.register { environmentId, frame -> self.get()?.onFrame(environmentId, frame) ?: stop?.invoke() }
    }

    private fun onFrame(environmentId: String, frame: JSONObject) {
        when (frame.optString("type")) {
            "projects" -> frame.optJSONArray("projects")?.let { recordProjects(environmentId, it) }
            "settings" -> bump()
        }
    }

    /** Also for a relayed machine, whose projects arrive with its new thread options. */
    fun recordProjects(environmentId: String, list: JSONArray) {
        projects[environmentId] = buildMap {
            for (i in 0 until list.length()) {
                val project = list.optJSONObject(i) ?: continue
                val mode = when (project.optString("defaultThreadEnvMode")) {
                    "worktree" -> NewTaskWorkspaceMode.WORKTREE
                    "local" -> NewTaskWorkspaceMode.LOCAL
                    else -> null
                }
                put(project.optString("id").trim(), ProjectDefaults(mode, project.optJSONObject("defaultModelSelection")?.toString()))
            }
        }
        bump()
    }

    private fun bump() = frames.update { it + 1L }

    fun applyTo(catalog: NewTaskCatalog): NewTaskCatalog = catalog.copy(
        environments = catalog.environments.map { it.copy(worktreesStartFromRemote = startsFromRemote(it.environmentId) ?: it.fleet?.let { relay -> startsFromRemote(relay.transportEnvironmentId) }) },
        projects = catalog.projects.map { it.copy(defaultWorkspaceMode = projects[it.environmentId]?.get(it.id)?.workspaceMode) },
        lastProject = catalog.lastProject ?: NewTaskLocalPrefs.lastProject(),
        useLastProject = NewTaskLocalPrefs.useLastProject(),
        defaultMachine = defaultMachine(catalog),
    )

    /** A relayed machine follows the computer that relays it (RN newTaskFleetMachineServerConfig). */
    private fun startsFromRemote(environmentId: String): Boolean? =
        runtime.frames.hostSettingsFor(environmentId)?.takeIf { it.has(START_FROM_REMOTE) }?.optBoolean(START_FROM_REMOTE, true)

    /** The computer whose "Default machine" applies: the one Settings shows, else the connected one. */
    private fun primary(): String? {
        val home = AttachedLiveSettings.service?.takeIf { it.runtime === runtime }?.chosenHomeEnvId
        return listOfNotNull(home, runtime.activeEnvironmentId).firstOrNull(runtime::isDirectlyConnected)
            ?: runtime.workspaceFlow.value.hosts.firstOrNull { runtime.isDirectlyConnected(it.id) }?.id
    }

    private fun defaultMachine(catalog: NewTaskCatalog): NewTaskDefaultMachine {
        val ids = catalog.environments.mapTo(HashSet()) { it.environmentId }
        val primary = primary()
        val settings = primary?.let(runtime.frames::hostSettingsFor)
        val fleet = runtime.frames.fleetState
        // A computer this phone is paired with is known by its environment id, also when the setting names its node.
        val paired = runtime.frames.localNodeIdToEnvironmentIdSnapshot()
        fun environmentOf(node: String) = node.takeIf { it in ids } ?: paired[node] ?: node
        return resolveNewTaskDefaultMachine(
            DefaultMachineInput(
                primary = primary,
                setting = settings?.optString(DEFAULT_MACHINE)?.takeIf { it.isNotBlank() }?.let { if (it == "last" || it == "hub") it else environmentOf(it) },
                settingsKnown = settings != null,
                lastUsed = primary?.let(NewTaskLocalPrefs::lastMachine),
                hub = primary?.let(fleet::homeNodeId)?.let(::environmentOf),
                fleetKnown = primary != null && fleet.hasReportedFleet(primary),
                environments = catalog.environments,
            ),
        )
    }

    fun rememberProject(project: NewTaskProjectRef) = NewTaskLocalPrefs.rememberProject(project)

    /** Remembers where this phone started work last, for the computer whose "Last used" setting reads it. */
    fun rememberMachine(host: String, machine: String) =
        NewTaskLocalPrefs.rememberMachine(primary() ?: host, machine)

    /** The project's own model when its machine still offers it. */
    fun projectModel(environmentId: String, projectId: String, models: List<ComposerModelOption>): ComposerSelection? {
        val raw = projects[environmentId]?.get(projectId)?.model ?: return null
        val named = LiveGoatBotModelSelection.parseModelSelectionWithDescriptors(raw) ?: return null
        val offered = models.firstOrNull { it.id == named.modelId && it.providerInstanceId == named.instanceId } ?: return null
        val descriptors = runtime.frames.usageAndCatalog.descriptorsFor(environmentId, named.instanceId, named.modelId)
        val effort = LiveGoatBotModelSelection.parseModelSelectionWithDescriptors(raw, descriptors)?.reasoningEffort.orEmpty()
        val options = ModelSwitchOptionsSanitizer.extractAllOptionSelections(JSONObject(raw).optJSONArray("options"))
        return ComposerSelection(
            modelId = offered.id, modelLabel = offered.label, effort = effort, providerInstanceId = offered.providerInstanceId, optionSelections = options,
        )
    }

    private companion object {
        const val START_FROM_REMOTE = "newWorktreesStartFromOrigin"
        const val DEFAULT_MACHINE = "defaultExecutionMachine"
    }
}
