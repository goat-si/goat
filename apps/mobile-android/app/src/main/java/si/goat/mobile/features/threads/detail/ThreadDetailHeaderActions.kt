package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.zIndex
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.auth.NewTaskContextWireCodec
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.navigation.GoatThreadRef

/** Active goal lifecycle state for gating Pause / Resume / Clear goal menu rows (`W5-P1-4`). */
enum class ThreadGoalMenuState { NONE, ACTIVE, PAUSED }

internal data class ThreadGoalMenuActions(
    val onPauseGoal: (() -> Unit)? = null,
    val onResumeGoal: (() -> Unit)? = null,
    val onClearGoal: (() -> Unit)? = null,
)

internal fun resolveDefaultGoalMenuActions(
    canControlGoal: Boolean,
    goalState: ThreadGoalMenuState,
    onControl: (GoalControlAction) -> Unit,
): ThreadGoalMenuActions {
    if (!canControlGoal) return ThreadGoalMenuActions()
    return when (goalState) {
        ThreadGoalMenuState.NONE -> ThreadGoalMenuActions()
        ThreadGoalMenuState.ACTIVE -> ThreadGoalMenuActions(
            onPauseGoal = { onControl(GoalControlAction.PAUSE) },
            onResumeGoal = null,
            onClearGoal = { onControl(GoalControlAction.CLEAR) },
        )
        ThreadGoalMenuState.PAUSED -> ThreadGoalMenuActions(
            onPauseGoal = null,
            onResumeGoal = { onControl(GoalControlAction.RESUME) },
            onClearGoal = { onControl(GoalControlAction.CLEAR) },
        )
    }
}

/**
 * Parses all runnable scripts from repository `goat.json` content (`W5-P1-4`), applying RN
 * `projectScriptMenuLabel` (`packages/shared/src/projectScripts.ts:104-111`) and synthetic
 * `goat-file-setup` IDs when `id` is omitted on `runOnWorktreeCreate` entries.
 */
fun parseAllProjectScriptsFromGoatJson(rawJson: String): List<ThreadProjectScript> {
    if (rawJson.isBlank()) return emptyList()
    val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return emptyList()
    val arr = root.optJSONArray("scripts") ?: return emptyList()
    var setupIndex = 0
    val seenIds = HashSet<String>()
    return buildList(arr.length()) {
        for (i in 0 until arr.length()) {
            val obj = arr.optJSONObject(i) ?: continue
            val command = if (obj.isNull("command")) "" else obj.optString("command", "").trim()
            if (command.isEmpty()) continue
            val rawId = if (obj.isNull("id")) "" else obj.optString("id", "").trim()
            val name = if (obj.isNull("name")) "" else obj.optString("name", "").trim()
            val runOnWorktreeCreate = obj.optBoolean("runOnWorktreeCreate", false)
            val runOnSettle = obj.optBoolean("runOnSettle", false)
            val runAsCheck = obj.optBoolean("runAsCheck", false)
            val syntheticSetupId = if (runOnWorktreeCreate) {
                setupIndex += 1
                if (setupIndex == 1) "goat-file-setup" else "goat-file-setup-$setupIndex"
            } else {
                null
            }
            val effectiveId = rawId.ifEmpty { syntheticSetupId ?: name }
            if (effectiveId.isEmpty() || !seenIds.add(effectiveId)) continue
            val label = ThreadChromeSnapshot.projectScriptMenuLabel(
                name = name.ifEmpty { effectiveId },
                runOnWorktreeCreate = runOnWorktreeCreate,
                runOnSettle = runOnSettle,
                runAsCheck = runAsCheck,
            )
            add(ThreadProjectScript(id = effectiveId, label = label, command = command))
        }
    }
}

private data class CachedScripts(val loadedAtMs: Long, val scripts: List<ThreadProjectScript>)
private val projectScriptsCache = ConcurrentHashMap<String, CachedScripts>()
private const val PROJECT_SCRIPTS_TTL_MS = 60_000L

internal fun clearProjectScriptsCacheForTest() {
    projectScriptsCache.clear()
}

internal suspend fun loadThreadProjectScriptsCached(
    coreClient: GoatCoreClient,
    threadKey: String,
    environmentId: String,
    workspaceRoot: String?,
    nowMs: Long = System.currentTimeMillis(),
): List<ThreadProjectScript> {
    val root = workspaceRoot?.trim()?.takeIf { it.isNotEmpty() } ?: return emptyList()
    val env = environmentId.trim()
    val cacheKey = "$env|$root"
    projectScriptsCache[cacheKey]?.takeIf { nowMs - it.loadedAtMs < PROJECT_SCRIPTS_TTL_MS }?.let { return it.scripts }

    val rpc = coreClient as? LiveViewHostRpc
    if (rpc != null) {
        val rawTid = HostScopedThreadId.parse(threadKey, env).threadId.trim()
        val envCatalog = coreClient.newTaskCatalog.value.environment(env)
        val fleet = envCatalog?.fleet
        val isFleetRemote = fleet != null
        val transportEnv = fleet?.transportEnvironmentId?.trim()?.takeIf { it.isNotEmpty() } ?: env
        val params = JSONObject()
            .put("cwd", root)
            .put("relativePath", "goat.json")
            .put("allowMissing", true)
            .apply {
                if (rawTid.isNotEmpty()) put("threadId", rawTid)
                if (isFleetRemote && NewTaskContextWireCodec.isValidMachineNodeId(env)) {
                    val label = envCatalog?.label?.trim()?.takeIf { it.isNotEmpty() } ?: env
                    put("machine", JSONObject().put("nodeId", env).put("name", label))
                }
            }
        val res = runCatching {
            rpc.performLiveViewRpc(
                environmentId = transportEnv.takeIf { it.isNotBlank() },
                method = "workspace_read_file",
                params = params,
                clientRequestId = "crq-${UUID.randomUUID()}",
            )
        }.getOrNull() ?: return emptyList()
        if (res !is CoreValueResult.Success) {
            // Never cache transient transport/host failures.
            return emptyList()
        }
        val json = runCatching { JSONObject(res.value) }.getOrNull() ?: return emptyList()
        val fileObj = json.optJSONObject("workspaceFile") ?: json
        if (!fileObj.optBoolean("exists", true)) {
            projectScriptsCache[cacheKey] = CachedScripts(nowMs, emptyList())
            return emptyList()
        }
        val content = fileObj.optString("contents", "").ifEmpty { fileObj.optString("content", "") }
        val parsed = parseAllProjectScriptsFromGoatJson(content)
        projectScriptsCache[cacheKey] = CachedScripts(nowMs, parsed)
        return parsed
    }

    val preview = runCatching { coreClient.loadFilePreview(threadKey, "goat.json", 1, 200) }.getOrNull()
    if (preview !is CoreValueResult.Success) {
        return emptyList()
    }
    val content = preview.value.slice?.lines?.joinToString("\n") { it.text }.orEmpty()
    val parsed = parseAllProjectScriptsFromGoatJson(content)
    projectScriptsCache[cacheKey] = CachedScripts(nowMs, parsed)
    return parsed
}

internal suspend fun loadThreadLiveTerminalCount(
    coreClient: GoatCoreClient,
    threadKey: String,
): Int {
    val snapshot = runCatching { coreClient.loadTerminalSnapshot(threadKey) }.getOrNull()
        as? CoreValueResult.Success ?: return 0
    return snapshot.value.sessions.count { it.status.isInteractive }
}

private val EmptyThreadMetadataFlow: StateFlow<Map<String, ThreadListItemMetadata>> = MutableStateFlow(emptyMap())

private data class ThreadHeaderSlice(
    val title: String,
    val projectName: String,
    val environmentName: String,
    val hasSnapshot: Boolean,
    val localWorkspaceAvailable: Boolean,
    val isStreaming: Boolean = false,
    val runBoundaries: List<ThreadRunBoundary> = emptyList(),
    val isSyncing: Boolean = false,
)

@Composable
internal fun ThreadHeaderSlot(
    ref: GoatThreadRef,
    threadKey: String,
    coreClient: GoatCoreClient,
    viewModel: ThreadViewModel,
    feedController: ThreadFeedController,
    controlCoordinator: ThreadControlCoordinator,
    wave11f: Wave11FThreadSurfaces,
    onNavigateBack: (() -> Unit)?,
    onOpenThread: ((String) -> Unit)?,
    destinations: ThreadChromeDestinations?,
    onOpenComputerUseHistory: () -> Unit,
) {
    val workspace by coreClient.workspace.collectAsStateWithLifecycle()
    val metadataFlow = remember(coreClient) {
        (coreClient as? ThreadsListClient)?.threadsListMetadata ?: EmptyThreadMetadataFlow
    }
    val threadMetadata by metadataFlow.collectAsStateWithLifecycle()
    val headerFlow = remember(viewModel) {
        viewModel.uiState
            .map {
                ThreadHeaderSlice(
                    title = it.title,
                    projectName = it.projectName,
                    environmentName = it.environmentName,
                    hasSnapshot = it.hasSnapshot,
                    localWorkspaceAvailable = it.localWorkspaceAvailable,
                    isStreaming = it.isStreaming,
                    runBoundaries = it.runBoundaries,
                    isSyncing = it.isSyncing,
                )
            }
            .distinctUntilChanged()
    }
    val initialHeader = remember(viewModel) {
        val current = viewModel.uiState.value
        ThreadHeaderSlice(
            title = current.title,
            projectName = current.projectName,
            environmentName = current.environmentName,
            hasSnapshot = current.hasSnapshot,
            localWorkspaceAvailable = current.localWorkspaceAvailable,
            isStreaming = current.isStreaming,
            runBoundaries = current.runBoundaries,
            isSyncing = current.isSyncing,
        )
    }
    val headerSlice by headerFlow.collectAsStateWithLifecycle(initialValue = initialHeader)
    val headerFeedFlow = remember(feedController) {
        feedController.uiState.map { it.presentation }.distinctUntilChanged()
    }
    val presentation = headerFeedFlow.collectAsStateWithLifecycle(
        initialValue = feedController.uiState.value.presentation,
    ).value
    val headerState = remember(headerSlice) {
        ThreadUiState(
            title = headerSlice.title,
            projectName = headerSlice.projectName,
            environmentName = headerSlice.environmentName,
            hasSnapshot = headerSlice.hasSnapshot,
            localWorkspaceAvailable = headerSlice.localWorkspaceAvailable,
            isStreaming = headerSlice.isStreaming,
            runBoundaries = headerSlice.runBoundaries,
            isSyncing = headerSlice.isSyncing,
        )
    }
    val hasQueuedFlow = remember(viewModel) {
        viewModel.uiState
            .map { state -> state.outbox.any { ThreadControlCoordinator.isServerQueuedInputId(it.id) } }
            .distinctUntilChanged()
    }
    val hasQueuedMessages by hasQueuedFlow.collectAsStateWithLifecycle(
        initialValue = viewModel.uiState.value.outbox.any { ThreadControlCoordinator.isServerQueuedInputId(it.id) },
    )
    val followScope = rememberCoroutineScope()
    val followController = remember(coreClient, ref, viewModel) {
        ThreadBotFollowController(coreClient, ref, followScope, viewModel::showFeedback)
    }
    val followBots = remember(workspace.bots, ref) { threadFollowBots(workspace, ref) }
    val canFollow = followBots.isNotEmpty() && resolveThreadChromeMetadata(ref, threadMetadata)?.canOperate != false
    fun followAction(action: ThreadFollowAction): (() -> Unit)? =
        if (canFollow) ({ followController.request(action) }) else null
    Box(modifier = Modifier.fillMaxWidth().zIndex(1f)) {
        ThreadRouteHeader(
            ref = ref,
            state = headerState,
            workspace = workspace,
            presentation = presentation,
            surfaces = wave11f,
            onBack = onNavigateBack,
            destinations = destinations,
            onCopyThreadFeedback = viewModel::showFeedback,
            onOpenComputerUseHistory = onOpenComputerUseHistory,
            controlCoordinator = controlCoordinator,
            hasQueuedMessages = hasQueuedMessages,
            coreClient = coreClient,
            threadKey = threadKey,
            threadMetadata = threadMetadata,
            onOpenThread = onOpenThread,
            onFeedback = viewModel::showFeedback,
            onFollowThread = followAction(ThreadFollowAction.FOLLOW),
            onStopFollowing = followAction(ThreadFollowAction.STOP),
        )
    }
    ThreadBotFollowChooser(followController, followBots)
}
