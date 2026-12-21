package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.SmartToy
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.zIndex
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import org.json.JSONObject
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.navigation.GoatThreadRef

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

internal suspend fun loadThreadProjectScriptsCached(
    coreClient: GoatCoreClient,
    threadKey: String,
    environmentId: String,
    workspaceRoot: String?,
    nowMs: Long = System.currentTimeMillis(),
): List<ThreadProjectScript> {
    val root = workspaceRoot?.trim()?.takeIf { it.isNotEmpty() } ?: return emptyList()
    val cacheKey = "${environmentId.trim()}|$root"
    projectScriptsCache[cacheKey]?.takeIf { nowMs - it.loadedAtMs < PROJECT_SCRIPTS_TTL_MS }?.let { return it.scripts }
    val preview = runCatching { coreClient.loadFilePreview(threadKey, "goat.json", 1, 200) }.getOrNull()
    val content = (preview as? CoreValueResult.Success)
        ?.value
        ?.slice
        ?.lines
        ?.joinToString("\n") { it.text }
        .orEmpty()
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

internal enum class ThreadBotFollowMode { FOLLOW, STOP }

internal suspend fun dispatchThreadBotFollowRpc(
    coreClient: GoatCoreClient,
    ref: GoatThreadRef,
    bot: BotSummary,
    mode: ThreadBotFollowMode,
): CoreValueResult<String> {
    val rpc = coreClient as? LiveViewHostRpc
        ?: return CoreValueResult.Failure("Bot follow is unavailable on this connection.", isUnavailable = true)
    val rawTid = HostScopedThreadId.parse(ref.threadId, ref.environmentId).threadId
    val method = if (mode == ThreadBotFollowMode.FOLLOW) "channel.followThread" else "channel.stopFollowingThread"
    val params = JSONObject()
        .put("environmentId", ref.environmentId)
        .put("threadId", rawTid)
        .put("botId", bot.id)
    return rpc.performLiveViewRpc(
        environmentId = ref.environmentId.takeIf { it.isNotBlank() },
        method = method,
        params = params,
        clientRequestId = "crq-${UUID.randomUUID()}",
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ThreadBotFollowPickerSheet(
    mode: ThreadBotFollowMode,
    bots: List<BotSummary>,
    onPick: (BotSummary) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        containerColor = colors.screen,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(bottom = 20.dp),
        ) {
            Text(
                text = if (mode == ThreadBotFollowMode.FOLLOW) "Choose a bot to follow" else "Stop a bot from following",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold,
                color = colors.foreground,
                modifier = Modifier
                    .padding(horizontal = 20.dp, vertical = 10.dp)
                    .semantics { heading() },
            )
            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            bots.forEachIndexed { index, bot ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = GoatTokens.MinTouchTarget)
                        .clickable(role = Role.Button) {
                            onDismiss()
                            onPick(bot)
                        }
                        .padding(horizontal = 20.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.SmartToy,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(20.dp),
                    )
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = bot.name.ifBlank { bot.id },
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.foreground,
                        )
                        if (bot.roleSummary.isNotBlank()) {
                            Text(
                                text = bot.roleSummary,
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
                if (index < bots.lastIndex) {
                    HorizontalDivider(
                        thickness = GoatTokens.BorderWidth,
                        color = colors.divider,
                        modifier = Modifier.padding(horizontal = 20.dp),
                    )
                }
            }
        }
    }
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
    onRequestRevertCheckpoint: (Int) -> Unit,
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
        )
    }
    val headerSlice by headerFlow.collectAsStateWithLifecycle(initialValue = initialHeader)
    val headerFeedFlow = remember(feedController) {
        feedController.uiState.map { it.presentation to it.latestCheckpointTurn }.distinctUntilChanged()
    }
    val (presentation, latestCheckpointTurn) = headerFeedFlow.collectAsStateWithLifecycle(
        initialValue = feedController.uiState.value.presentation to feedController.uiState.value.latestCheckpointTurn,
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
            latestCheckpointTurn = latestCheckpointTurn,
            onRequestRevertCheckpoint = onRequestRevertCheckpoint,
        )
    }
}
