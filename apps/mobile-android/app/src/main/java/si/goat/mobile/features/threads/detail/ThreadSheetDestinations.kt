package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.SubagentRunStatus
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.agents.SubagentEntry
import si.goat.mobile.features.threads.agents.SubagentPillSegment
import si.goat.mobile.features.threads.agents.SubagentStatus
import si.goat.mobile.features.threads.agents.ThreadAgentsSheetContent
import si.goat.mobile.features.threads.agents.canStopAgentSheetEntry
import si.goat.mobile.features.threads.agents.deriveAgentsCapsulePill
import si.goat.mobile.features.threads.agents.projectThreadAgentsSheetSections
import si.goat.mobile.features.devtools.diff.DiffViewerScreen
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.pages.SettingsSubScreen
import si.goat.mobile.features.settings.rememberSettingsActions
import si.goat.mobile.features.settings.rememberSettingsSuiteViewModel
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Registers the remaining thread tool/sheet destinations (`ThreadInspectorFullscreen`,
 * `ThreadSettingsSheet`, `ThreadModelPicker`, `ThreadQueue`, `ThreadBackgroundWork`) so every
 * [GoatRouteName] entry has a live Compose destination backed by [GoatCoreClient].
 */
internal fun GoatDestinationRegistry.registerThreadSheetDestinations(coreClient: GoatCoreClient) {
    register(GoatRouteName.ThreadInspectorFullscreen) { route ->
        val ref = (route as GoatRoute.ThreadInspectorFullscreen).ref
        val navigator = LocalGoatNavigator.current
        DiffViewerScreen(
            threadId = ref.threadId,
            environmentId = ref.environmentId,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
        )
    }

    register(GoatRouteName.ThreadSettingsSheet) { route ->
        val ref = (route as GoatRoute.ThreadSettingsSheet).ref
        ThreadSettingsSheetRoute(ref = ref, coreClient = coreClient)
    }

    register(GoatRouteName.ThreadModelPicker) { route ->
        val ref = (route as GoatRoute.ThreadModelPicker).ref
        ThreadModelOrSettingsRoute(ref = ref, coreClient = coreClient)
    }

    register(GoatRouteName.ThreadQueue) { route ->
        val ref = (route as GoatRoute.ThreadQueue).ref
        ThreadQueueRouteScreen(ref = ref, coreClient = coreClient)
    }

    register(GoatRouteName.ThreadBackgroundWork) { route ->
        val ref = (route as GoatRoute.ThreadBackgroundWork).ref
        ThreadBackgroundWorkRouteScreen(ref = ref, coreClient = coreClient)
    }
}

/**
 * Collects a `distinctUntilChanged` floating capsule [SubagentPillSegment] aligned 1:1 with
 * [ThreadAgentsSheet] so streaming workspace updates never recompose `ThreadFeedPane` unless
 * the capsule label/count actually changes.
 */
@Composable
internal fun rememberEffectiveAgentsCapsulePill(
    ref: GoatThreadRef,
    coreClient: GoatCoreClient,
    fallbackPill: SubagentPillSegment?,
): SubagentPillSegment? {
    val pillFlow = remember(coreClient, ref, fallbackPill) {
        val threadKey = coreClient.threadKey(ref.environmentId, ref.threadId)
        val metadataFlow = (coreClient as? ThreadsListClient)?.threadsListMetadata
            ?: MutableStateFlow<Map<String, ThreadListItemMetadata>>(emptyMap())
        combine(
            coreClient.observeThread(threadKey),
            coreClient.workspace,
            metadataFlow,
        ) { snapshot, workspace, metadata ->
            deriveAgentsCapsulePill(
                sections = projectThreadAgentsSheetSections(ref, snapshot, workspace, metadata),
                fallbackPill = fallbackPill,
            )
        }.distinctUntilChanged()
    }
    return pillFlow.collectAsStateWithLifecycle(initialValue = fallbackPill).value
}

/**
 * Registers `GoatRouteName.ThreadAgents` backed by [GoatCoreClient.observeThread] and
 * [GoatCoreClient.stopThreadRun], scoped strictly to the composable lifecycle (zero leaked
 * background scopes or collectors across recompositions).
 */
internal fun GoatDestinationRegistry.registerThreadAgentsForClient(coreClient: GoatCoreClient) {
    register(GoatRouteName.ThreadAgents) { route ->
        val agentsRoute = route as GoatRoute.ThreadAgents
        val navigator = LocalGoatNavigator.current
        val scope = rememberCoroutineScope()
        val key = remember(coreClient, agentsRoute.ref) {
            coreClient.threadKey(agentsRoute.ref.environmentId, agentsRoute.ref.threadId)
        }
        val thread by coreClient.observeThread(key).collectAsStateWithLifecycle()
        val workspace by coreClient.workspace.collectAsStateWithLifecycle()
        val metadataFlow = remember(coreClient) {
            (coreClient as? ThreadsListClient)?.threadsListMetadata
                ?: MutableStateFlow<Map<String, ThreadListItemMetadata>>(emptyMap())
        }
        val metadata by metadataFlow.collectAsStateWithLifecycle()
        val sections = remember(agentsRoute.ref, thread, workspace, metadata) {
            projectThreadAgentsSheetSections(
                parentRef = agentsRoute.ref,
                snapshot = thread,
                workspace = workspace,
                metadata = metadata,
            )
        }
        ThreadAgentsSheetContent(
            subagents = sections.allEntries,
            onClose = { navigator.goBack() },
            onOpenChildThread = { childThreadId ->
                navigator.goBack()
                navigator.navigate(
                    GoatRoute.Thread(
                        GoatThreadTarget.Existing(
                            GoatThreadRef(agentsRoute.ref.environmentId, childThreadId),
                        ),
                    ),
                )
            },
            onOpenEntry = { entry ->
                val childId = entry.childThreadId?.takeIf { it.isNotBlank() } ?: return@ThreadAgentsSheetContent
                val targetEnv = entry.childEnvironmentId?.takeIf { it.isNotBlank() } ?: agentsRoute.ref.environmentId
                navigator.goBack()
                navigator.navigate(
                    GoatRoute.Thread(
                        GoatThreadTarget.Existing(GoatThreadRef(targetEnv, childId)),
                    ),
                )
            },
            onStopSubagent = { entry ->
                if (!canStopAgentSheetEntry(entry)) return@ThreadAgentsSheetContent
                val childId = entry.childThreadId?.takeIf { it.isNotBlank() } ?: return@ThreadAgentsSheetContent
                val targetEnv = entry.childEnvironmentId?.takeIf { it.isNotBlank() } ?: agentsRoute.ref.environmentId
                val targetKey = coreClient.threadKey(targetEnv, childId)
                scope.launch { coreClient.stopThreadRun(targetKey) }
            },
        )
    }
}

/**
 * Registers `GoatRouteName.SettingsProjectOverview` in its own lane so `registerSettingsSuite`
 * remains disjoint and `Wave12F2SettingsNavigationTest` stays unchanged while the workspace
 * registry reaches 100% route coverage.
 */
internal fun GoatDestinationRegistry.registerProjectOverviewDestination(coreClient: GoatCoreClient) {
    register(GoatRouteName.SettingsProjectOverview) {
        SettingsSubScreen(
            viewModel = rememberSettingsSuiteViewModel(coreClient),
            route = SettingsRoute.PROJECT_OVERVIEW,
            actions = rememberSettingsActions(),
        )
    }
}

@Composable
private fun ThreadSettingsSheetRoute(ref: GoatThreadRef, coreClient: GoatCoreClient) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val key = remember(coreClient, ref) { coreClient.threadKey(ref.environmentId, ref.threadId) }
    val thread by coreClient.observeThread(key).collectAsStateWithLifecycle()
    val selection = thread?.composerSelection ?: si.goat.mobile.features.threads.ComposerSelection()

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("Thread settings", style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            TextButton(onClick = { navigator.goBack() }) { Text("Close", color = colors.foregroundMuted) }
        }
        Text(
            text = "Model: ${selection.modelLabel.ifBlank { "Default" }}",
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foreground,
        )
        if (navigator.canOpen(GoatRouteName.ThreadModelPicker)) {
            TextButton(onClick = { navigator.navigate(GoatRoute.ThreadModelPicker(ref)) }) {
                Text("Change model")
            }
        }
        HorizontalDivider(color = colors.divider)
        var actionPending by remember { mutableStateOf(false) }
        (coreClient as? ThreadsListActionsClient)?.let { listActions ->
            TextButton(
                enabled = !actionPending,
                onClick = {
                    if (actionPending) return@TextButton
                    actionPending = true
                    scope.launch {
                        try {
                            val (_, newId) = listActions.forkThread(key, newWorktree = false)
                            navigator.goBack()
                            if (!newId.isNullOrBlank()) {
                                val unwrapped = when {
                                    newId.startsWith("::$") -> HostScopedThreadId.parse(newId, ref.environmentId)
                                    newId.startsWith("${ref.environmentId}::") ->
                                        HostScopedThreadId(ref.environmentId, newId.removePrefix("${ref.environmentId}::").ifEmpty { newId })
                                    else -> HostScopedThreadId(ref.environmentId, newId)
                                }
                                val targetRef = GoatThreadRef(
                                    environmentId = unwrapped.environmentId.ifBlank { ref.environmentId },
                                    threadId = unwrapped.threadId.ifBlank { newId },
                                )
                                navigator.navigate(
                                    GoatRoute.Thread(GoatThreadTarget.Existing(targetRef)),
                                )
                            }
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } finally {
                            actionPending = false
                        }
                    }
                },
            ) { Text("Fork thread") }
        }
        (coreClient as? ThreadExtendedActionsClient)?.let { ext ->
            TextButton(
                enabled = !actionPending,
                onClick = {
                    if (actionPending) return@TextButton
                    actionPending = true
                    scope.launch {
                        try {
                            ext.clearThreadSession(key)
                            navigator.goBack()
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } finally {
                            actionPending = false
                        }
                    }
                },
            ) { Text("Clear session", color = colors.danger) }
        }
    }
}

/**
 * Coordinates [ComposerModelPickerSheet] commit + dismiss so an immediate `onDismiss()` after
 * `onSelect()` never cancels the suspending `updateComposerSelection` RPC mid-flight or pops twice.
 */
internal class ThreadModelPickerPopGuard(
    private val scope: CoroutineScope,
    private val onPop: () -> Unit,
) {
    private var committing = false
    private var popped = false

    fun onSelect(commit: suspend () -> Unit) {
        if (committing || popped) return
        committing = true
        scope.launch {
            try {
                commit()
                popOnce()
            } catch (cancelled: CancellationException) {
                // Only pop if the route scope is still active (internal RPC cancellation);
                // skip popping when the composable scope itself was cancelled externally.
                if (scope.isActive) popOnce()
                throw cancelled
            } catch (_: Throwable) {
                // Close after a failed commit; never leave a dismissed sheet stuck open.
                popOnce()
            } finally {
                committing = false
            }
        }
    }

    fun onDismiss() {
        if (!committing) popOnce()
    }

    private fun popOnce() {
        if (!popped) {
            popped = true
            onPop()
        }
    }
}

@Composable
private fun ThreadModelOrSettingsRoute(ref: GoatThreadRef, coreClient: GoatCoreClient) {
    val navigator = LocalGoatNavigator.current
    val scope = rememberCoroutineScope()
    val key = remember(coreClient, ref) { coreClient.threadKey(ref.environmentId, ref.threadId) }
    val thread by coreClient.observeThread(key).collectAsStateWithLifecycle()
    val models = thread?.availableModels.orEmpty()
    val selection = thread?.composerSelection ?: si.goat.mobile.features.threads.ComposerSelection()
    val popGuard = remember(scope, navigator, key) {
        ThreadModelPickerPopGuard(scope = scope, onPop = { navigator.goBack() })
    }
    ComposerModelPickerSheet(
        models = models,
        selection = selection,
        onSelect = { next ->
            popGuard.onSelect { coreClient.updateComposerSelection(key, next) }
        },
        onDismiss = { popGuard.onDismiss() },
    )
}

@Composable
private fun ThreadQueueRouteScreen(ref: GoatThreadRef, coreClient: GoatCoreClient) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val key = remember(coreClient, ref) { coreClient.threadKey(ref.environmentId, ref.threadId) }
    val thread by coreClient.observeThread(key).collectAsStateWithLifecycle()
    val queued = thread?.outbox.orEmpty()

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("Queued messages", style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            TextButton(onClick = { navigator.goBack() }) { Text("Close", color = colors.foregroundMuted) }
        }
        if (queued.isEmpty()) {
            Text("No queued messages for this thread.", color = colors.foregroundMuted)
        } else {
            LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                items(queued, key = { it.id }) { item ->
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(item.text, color = colors.foreground)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            (coreClient as? ThreadExtendedActionsClient)?.let { ext ->
                                TextButton(onClick = { scope.launch { ext.promoteQueuedToSteer(key, item.id) } }) {
                                    Text("Steer")
                                }
                            }
                            TextButton(onClick = { scope.launch { coreClient.retryOutboxItem(key, item.id) } }) {
                                Text("Retry")
                            }
                            TextButton(onClick = { scope.launch { coreClient.cancelOutboxItem(key, item.id) } }) {
                                Text("Cancel", color = colors.danger)
                            }
                        }
                        HorizontalDivider(color = colors.divider)
                    }
                }
            }
        }
    }
}

@Composable
private fun ThreadBackgroundWorkRouteScreen(ref: GoatThreadRef, coreClient: GoatCoreClient) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val key = remember(coreClient, ref) { coreClient.threadKey(ref.environmentId, ref.threadId) }
    val thread by coreClient.observeThread(key).collectAsStateWithLifecycle()
    val activeItems = remember(thread) {
        thread?.items.orEmpty().filter { it.isStreaming || it.subagent?.status == SubagentRunStatus.RUNNING }
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.statusBars)
            .navigationBarsPadding()
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("Background work", style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            TextButton(onClick = { navigator.goBack() }) { Text("Close", color = colors.foregroundMuted) }
        }
        if (activeItems.isEmpty()) {
            Text("No background work running in this thread.", color = colors.foregroundMuted)
        } else {
            LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                items(activeItems, key = { it.id }) { item ->
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(
                            text = item.subagent?.title ?: item.toolCall?.toolName ?: item.body.take(80),
                            color = colors.foreground,
                            modifier = Modifier.weight(1f),
                        )
                        val childId = item.subagent?.childThreadId?.takeIf { it.isNotBlank() }
                        val canStop = childId != null || item.subagent == null
                        TextButton(
                            enabled = canStop,
                            onClick = {
                                val targetKey = if (childId != null) {
                                    coreClient.threadKey(ref.environmentId, childId)
                                } else {
                                    key
                                }
                                scope.launch { coreClient.stopThreadRun(targetKey) }
                            },
                        ) {
                            Text("Stop", color = if (canStop) colors.danger else colors.foregroundMuted)
                        }
                    }
                    HorizontalDivider(color = colors.divider)
                }
            }
        }
    }
}
