package si.goat.mobile.features.devtools.terminal

import android.content.Context
import androidx.compose.runtime.saveable.listSaver
import java.util.UUID
import org.json.JSONObject
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.unwrapLiveCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.PendingTerminalLaunch
import si.goat.mobile.features.devtools.PendingTerminalLaunchTarget
import si.goat.mobile.features.devtools.resolveTerminalTransportAndMachine
import si.goat.mobile.features.devtools.stagePendingTerminalLaunch
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.threadRefFor

/**
 * True for a terminal route without a thread. Its thread key is just the machine with a separator, which
 * [HostScopedThreadId.parse] would read as a thread of that name.
 */
internal fun namesNoThread(threadKey: String?, environmentId: String?): Boolean =
    threadKey.isNullOrBlank() || threadKey.trim() == HostScopedThreadId.format(environmentId, "")

internal data class LauncherMachine(
    val id: String,
    val label: String,
    val online: Boolean,
    val canOperate: Boolean = true,
    /** Paired with this phone. A linked machine is reached through a paired one, which cannot start a thread there. */
    val direct: Boolean = true,
)

/** A thread a terminal can join, with a folder its machine can open. */
internal data class LauncherThread(val ref: GoatThreadRef, val folder: String, val usedAtMs: Long)

/** What the person picked or typed. A folder belongs to the machine it was chosen on. */
internal data class NewTerminalChoice(
    val machineId: String? = null,
    val folderMachineId: String? = null,
    val pickedFolder: String? = null,
    val typedFolder: String = "",
    val query: String = "",
) {
    companion object {
        /** Keeps the choice when the phone is turned. */
        val Saver = listSaver<NewTerminalChoice, String?>(
            save = { listOf(it.machineId, it.folderMachineId, it.pickedFolder, it.typedFolder, it.query) },
            restore = { NewTerminalChoice(it[0], it[1], it[2], it[3].orEmpty(), it[4].orEmpty()) },
        )
    }
}

/** Why no terminal can open yet. */
internal enum class NewTerminalBlock { NO_MACHINES, NONE_ONLINE, OFFLINE, NO_ACCESS, NEEDS_THREAD, BAD_FOLDER }

internal data class FolderChip(val path: String, val label: String)

/** The launcher as it is drawn, and what Open terminal does. */
internal data class NewTerminalPlan(
    val searchVisible: Boolean,
    val recentMachines: List<LauncherMachine>,
    val otherMachines: List<LauncherMachine>,
    val machine: LauncherMachine?,
    val folders: List<FolderChip>,
    val typedFolder: String,
    val folder: String,
    val thread: LauncherThread?,
    val cwd: String,
    /** Typed into the new shell first: the host does not expand "~", so the shell goes there itself. */
    val initialInput: String?,
    val block: NewTerminalBlock?,
)

/** Rules of RN NewTerminalSheet.tsx and packages/goat2-client mobileTerminalSheet.ts. */
internal object NewTerminalLogic {
    const val HOME = "~"
    const val SEARCH_FROM_MACHINES = 5
    private const val RECENT_MACHINES = 3
    private const val RECENT_FOLDERS = 6
    private val DRIVE_PATH = Regex("""^[A-Za-z]:[\\/].*""")

    fun isAbsoluteFolder(path: String): Boolean = path.startsWith("/") || path.startsWith("\\\\") || DRIVE_PATH.matches(path)

    fun isHomeRelative(path: String): Boolean = path == HOME || path.startsWith("~/")

    private fun trimmed(path: String): String = path.trimEnd('/', '\\').ifEmpty { path }

    /** cd for a folder under home. Null for a path that could mean something else to the shell. */
    fun homeRelativeCd(path: String): String? {
        val rest = path.removePrefix(HOME).trim('/')
        return when {
            rest.isEmpty() -> "cd ~\r"
            rest.any { it.code < 0x20 || it.code == 0x7F } || ".." in rest.split('/') -> null
            else -> "cd ~/'" + rest.replace("'", "'\\''") + "'\r"
        }
    }

    fun folderChips(threads: List<LauncherThread>): List<FolderChip> {
        val recent = threads.groupBy { trimmed(it.folder.trim()) }
            .mapValues { (_, users) -> users.maxOf { it.usedAtMs } }
            .entries.sortedByDescending { it.value }.take(RECENT_FOLDERS)
            .map { (path, _) -> FolderChip(path, path.substringAfterLast('/').substringAfterLast('\\').ifEmpty { path }) }
        return recent + FolderChip(HOME, HOME)
    }

    fun plan(
        machines: List<LauncherMachine>,
        threads: List<LauncherThread>,
        choice: NewTerminalChoice,
        /** The machine this launcher was opened for, then the one used last. */
        preferredMachineIds: List<String>,
        rememberedFolder: (machineId: String) -> String?,
    ): NewTerminalPlan {
        val threadsByMachine = threads.groupBy { it.ref.environmentId }.mapValues { (_, list) -> list.sortedByDescending { it.usedAtMs } }
        fun usedAt(machine: LauncherMachine) = threadsByMachine[machine.id]?.first()?.usedAtMs ?: 0L
        fun usable(machine: LauncherMachine) =
            machine.online && machine.canOperate && (machine.direct || machine.id in threadsByMachine)

        // A pick stays even when its machine goes offline; the default moves on to one that works.
        val machine = if (choice.machineId != null) {
            machines.firstOrNull { it.id == choice.machineId }
        } else {
            preferredMachineIds.firstNotNullOfOrNull { id -> machines.firstOrNull { it.id == id && usable(it) } }
                ?: machines.filter(::usable).maxByOrNull(::usedAt)
        }
        val order = compareByDescending<LauncherMachine>(::usable).thenBy(String.CASE_INSENSITIVE_ORDER) { it.label }
        val searchVisible = machines.size >= SEARCH_FROM_MACHINES
        val query = if (searchVisible) choice.query.trim() else ""
        val recent = if (!searchVisible || query.isNotEmpty()) emptyList() else {
            machines.filter { it.id == choice.machineId || usedAt(it) > 0L }
                .sortedWith(compareByDescending<LauncherMachine> { it.id == choice.machineId }.thenByDescending(::usedAt))
                .take(RECENT_MACHINES)
        }
        val others = machines.filter { it !in recent && it.label.contains(query, ignoreCase = true) }.sortedWith(order)

        val machineThreads = machine?.let { threadsByMachine[it.id] }.orEmpty()
        val folders = folderChips(machineThreads)
        val ownsFolder = choice.folderMachineId != null && choice.folderMachineId == machine?.id
        val typed = if (ownsFolder) choice.typedFolder else ""
        val folder = typed.trim().ifEmpty { null }
            ?: choice.pickedFolder?.takeIf { ownsFolder }
            ?: machine?.let { rememberedFolder(it.id) }?.takeIf { last -> folders.any { it.path == last } }
            ?: folders.first().path
        val thread = machineThreads.firstOrNull { trimmed(it.folder) == trimmed(folder) } ?: machineThreads.firstOrNull()
        val home = isHomeRelative(folder)
        val cd = if (home) homeRelativeCd(folder) else null
        return NewTerminalPlan(
            searchVisible = searchVisible,
            recentMachines = recent,
            otherMachines = others,
            machine = machine,
            folders = folders,
            typedFolder = typed,
            folder = folder,
            thread = thread,
            cwd = if (home) thread?.folder ?: "/" else folder,
            initialInput = cd,
            block = when {
                machines.isEmpty() -> NewTerminalBlock.NO_MACHINES
                machine == null -> NewTerminalBlock.NONE_ONLINE
                !machine.online -> NewTerminalBlock.OFFLINE
                !machine.canOperate -> NewTerminalBlock.NO_ACCESS
                !machine.direct && machineThreads.isEmpty() -> NewTerminalBlock.NEEDS_THREAD
                if (home) cd == null else !isAbsoluteFolder(folder) -> NewTerminalBlock.BAD_FOLDER
                else -> null
            },
        )
    }

    /** RN nextOpenTerminalId: the first free number, and a suffix so two phones never pick the same id. */
    fun nextTerminalId(existing: Collection<String>, suffix: String): String {
        val used = existing.mapNotNullTo(mutableSetOf()) { TERMINAL_NUMBER.find(it)?.groupValues?.get(1)?.toIntOrNull() }
        return "term-" + generateSequence(1) { it + 1 }.first { it !in used } + "-" + suffix
    }

    private val TERMINAL_NUMBER = Regex("^term-(\\d+)(?:-|$)")
}

internal fun launcherThreads(workspace: WorkspaceSnapshot, metadata: Map<String, ThreadListItemMetadata>): List<LauncherThread> =
    workspace.threads.mapNotNull { thread ->
        val details = metadata[thread.id]
        if (thread.isArchived || details?.isSideChat == true || details?.isHiddenBotObservation == true) return@mapNotNull null
        val folder = listOf(details?.worktreePath, details?.projectWorkspaceRoot, thread.workspaceRoot, thread.threadCwd)
            .firstOrNull { !it.isNullOrBlank() }
        // A GOAT Bot thread reports "~", which a host refuses as a terminal's folder.
        folder?.takeIf(NewTerminalLogic::isAbsoluteFolder)
            ?.let { LauncherThread(threadRefFor(thread.id, workspace), it, thread.updatedEpochMs) }
    }

internal fun GoatCoreClient.launcherThreads(): List<LauncherThread> =
    launcherThreads(workspace.value, (this as? ThreadsListClient)?.threadsListMetadata?.value.orEmpty())

internal fun GoatCoreClient.launcherMachines(access: Map<String, TerminalAccess>): List<LauncherMachine> =
    workspace.value.hosts.map { host ->
        LauncherMachine(
            id = host.id,
            label = host.name,
            online = host.isOnline,
            canOperate = access[host.id]?.canOperate != false,
            direct = resolveTerminalTransportAndMachine(this, host.id).second == null,
        )
    }

internal data class LaunchedTerminal(val ref: GoatThreadRef, val terminalId: String)

/**
 * Stages the terminal that [plan] describes for the terminal screen, which opens it. A terminal belongs to a thread: it
 * joins the machine's thread in that folder, and a machine without one gets a new empty thread first. A failure has the
 * host's own message, or a blank one.
 */
internal suspend fun launchNewTerminal(
    client: GoatCoreClient,
    plan: NewTerminalPlan,
    newId: () -> String = { UUID.randomUUID().toString() },
): CoreValueResult<LaunchedTerminal> {
    val machine = plan.machine?.takeIf { plan.block == null } ?: return CoreValueResult.Failure("")
    val ref = plan.thread?.ref ?: when (val created = createTerminalThread(client, machine.id, plan.folder, newId())) {
        is CoreValueResult.Failure -> return created
        is CoreValueResult.Success -> created.value
    }
    val open = client.unwrapLiveCoreClient()?.runtime?.frames?.terminalState
        ?.snapshotForThread(ref.environmentId, ref.threadId)?.sessions.orEmpty().map { it.sessionId }
    val terminalId = NewTerminalLogic.nextTerminalId(open, newId())
    stagePendingTerminalLaunch(
        PendingTerminalLaunchTarget(ref.environmentId, ref.threadId, terminalId),
        PendingTerminalLaunch(cwd = plan.cwd, initialInput = plan.initialInput),
    )
    return CoreValueResult.Success(LaunchedTerminal(ref, terminalId))
}

private suspend fun createTerminalThread(
    client: GoatCoreClient,
    machineId: String,
    folder: String,
    requestId: String,
): CoreValueResult<GoatThreadRef> {
    val rpc = client as? LiveViewHostRpc ?: return CoreValueResult.Failure("", isUnavailable = true)
    val (transport, machineRef) = resolveTerminalTransportAndMachine(client, machineId)
    val model = (client.loadNewTaskModels(machineId, "") as? CoreValueResult.Success)?.value?.defaultSelection
    val params = JSONObject().put("kind", "user").put("runtimeMode", "full-access").put("interactionMode", "default")
    // The host takes an absolute folder; without one the thread has no project, as "~" means everywhere else.
    if (NewTerminalLogic.isAbsoluteFolder(folder)) params.put("cwd", folder)
    if (model != null && model.modelId.isNotBlank() && !model.providerInstanceId.isNullOrBlank()) {
        params.put("modelSelection", JSONObject().put("instanceId", model.providerInstanceId).put("model", model.modelId))
    }
    machineRef?.let { params.put("machine", it) }
    return when (val result = rpc.performLiveViewRpc(transport, "start_thread", params, "crq-" + requestId)) {
        is CoreValueResult.Failure -> result
        is CoreValueResult.Success -> {
            val threadId = runCatching { JSONObject(result.value).optString("threadId") }.getOrDefault("")
            if (threadId.isBlank()) CoreValueResult.Failure("")
            else CoreValueResult.Success(GoatThreadRef(machineId, threadId))
        }
    }
}

/** The machine and the folders terminals were last opened in, on this phone (RN terminalLauncherMemory.ts). */
internal class NewTerminalMemory(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences("goat_terminal_launcher", Context.MODE_PRIVATE)

    val lastMachineId: String? get() = prefs.getString(MACHINE, null)

    fun lastFolder(machineId: String): String? = prefs.getString(FOLDER + machineId, null)

    fun remember(machineId: String, folder: String) =
        prefs.edit().putString(MACHINE, machineId).putString(FOLDER + machineId, folder).apply()

    private companion object {
        const val MACHINE = "machine"
        const val FOLDER = "folder:"
    }
}
