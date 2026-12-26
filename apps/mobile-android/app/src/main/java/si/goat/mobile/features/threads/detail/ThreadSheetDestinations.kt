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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import si.goat.mobile.R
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
import si.goat.mobile.features.threads.agents.nativeStopTarget
import si.goat.mobile.features.threads.agents.stopNativeAgent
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
internal fun GoatDestinationRegistry.registerThreadSheetDestinations(coreClient: GoatCoreClient, draftStore: ThreadDraftStore? = null) {
    register(GoatRouteName.ThreadInspectorFullscreen) { route ->
        val ref = (route as GoatRoute.ThreadInspectorFullscreen).ref
        val navigator = LocalGoatNavigator.current
        DiffViewerScreen(
            threadId = ref.threadId,
            environmentId = ref.environmentId,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            draftStore = draftStore,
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
        val resources = LocalContext.current.resources
        var stopError by remember(agentsRoute.ref) { mutableStateOf<String?>(null) }
        var openedAgentId by remember(agentsRoute.ref) { mutableStateOf<String?>(null) }
        Column(modifier = Modifier.fillMaxWidth()) {
            ThreadSheetActionHelper.BlockerBanner(errorMessage = stopError, onDismiss = { stopError = null })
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
                transcriptFor = { entry -> if (entry.asTranscriptAgent() == null) null else ({ openedAgentId = entry.id }) },
                onStopSubagent = { entry ->
                    if (!canStopAgentSheetEntry(entry)) return@ThreadAgentsSheetContent
                    nativeStopTarget(entry)?.let { native ->
                        stopError = null
                        scope.launch { stopError = stopNativeAgent(coreClient, key, native)?.text(resources) }
                        return@ThreadAgentsSheetContent
                    }
                    val childId = entry.childThreadId?.takeIf { it.isNotBlank() } ?: return@ThreadAgentsSheetContent
                    val targetEnv = entry.childEnvironmentId?.takeIf { it.isNotBlank() } ?: agentsRoute.ref.environmentId
                    val targetKey = coreClient.threadKey(targetEnv, childId)
                    stopError = null
                    scope.launch {
                        val (ok, msg) = ThreadSheetActionHelper.evaluateResult(coreClient.stopThreadRun(targetKey))
                        if (!ok && msg != null) stopError = msg
                    }
                },
            )
        }
        sections.allEntries.firstOrNull { it.id == openedAgentId }?.asTranscriptAgent()?.let { agent ->
            val reader = remember(coreClient, key) { ThreadControlCoordinator(key, agentsRoute.ref.environmentId, coreClient, scope) {} }
            ThreadSubagentTranscriptSheet(
                agent,
                fetch = { itemId, runId, onFailed, onLoaded -> reader.fetchTurnItem(itemId, runId, onError = onFailed, onLoaded = onLoaded) },
                onClose = { openedAgentId = null },
            )
        }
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
            Text(stringResource(R.string.l10n_ts_settings_title), style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            TextButton(onClick = { navigator.goBack() }) { Text(stringResource(R.string.action_close), color = colors.foregroundMuted) }
        }
        Text(
            text = stringResource(R.string.l10n_ts_model, selection.modelLabel.ifBlank { stringResource(R.string.l10n_ts_model_default) }),
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foreground,
        )
        if (navigator.canOpen(GoatRouteName.ThreadModelPicker)) {
            TextButton(onClick = { navigator.navigate(GoatRoute.ThreadModelPicker(ref)) }) {
                Text(stringResource(R.string.l10n_ts_change_model))
            }
        }
        HorizontalDivider(color = colors.divider)
        var actionPending by remember { mutableStateOf(false) }
        var actionError by remember { mutableStateOf<String?>(null) }
        val forkFailed = stringResource(R.string.l10n_ts_fork_failed)
        val clearFailed = stringResource(R.string.l10n_ts_clear_failed)
        ThreadSheetActionHelper.BlockerBanner(errorMessage = actionError, onDismiss = { actionError = null })
        (coreClient as? ThreadsListActionsClient)?.let { listActions ->
            TextButton(
                enabled = !actionPending,
                onClick = {
                    if (actionPending) return@TextButton
                    actionPending = true
                    actionError = null
                    scope.launch {
                        try {
                            val (res, newId) = listActions.forkThread(key, newWorktree = false)
                            val (ok, err) = ThreadSheetActionHelper.evaluateResult(res)
                            if (!ok) {
                                actionError = err
                                return@launch
                            }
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
                        } catch (error: Throwable) {
                            actionError = error.message ?: forkFailed
                        } finally {
                            actionPending = false
                        }
                    }
                },
            ) { Text(stringResource(R.string.l10n_ts_fork)) }
        }
        (coreClient as? ThreadExtendedActionsClient)?.let { ext ->
            TextButton(
                enabled = !actionPending,
                onClick = {
                    if (actionPending) return@TextButton
                    actionPending = true
                    actionError = null
                    scope.launch {
                        try {
                            val res = ext.clearThreadSession(key)
                            val (ok, err) = ThreadSheetActionHelper.evaluateResult(res)
                            if (!ok) {
                                actionError = err
                                return@launch
                            }
                            navigator.goBack()
                        } catch (cancelled: CancellationException) {
                            throw cancelled
                        } catch (error: Throwable) {
                            actionError = error.message ?: clearFailed
                        } finally {
                            actionPending = false
                        }
                    }
                },
            ) { Text(stringResource(R.string.l10n_ts_clear_session), color = colors.danger) }
        }
    }
}

/**
 * Coordinates [ComposerModelPickerSheet] commit + dismiss so an immediate `onDismiss()` after
 * `onSelect()` never cancels the suspending `updateComposerSelection` RPC mid-flight or pops twice.
 */
internal class ThreadModelPickerPopGuard(
    private val scope: CoroutineScope,
    private val onError: ((String) -> Unit)? = null,
    /** Shown when the computer gave no words of its own; the route passes it in the phone's language. */
    private val fallbackError: String = "Could not update model selection.",
    private val onPop: () -> Unit,
) {
    private var committing = false
    private var popped = false
    private var dismissSeenForActiveSelect = false
    private var suppressNextDismiss = false

    fun onSelect(commit: suspend () -> Unit) {
        if (committing || popped) return
        committing = true
        dismissSeenForActiveSelect = false
        suppressNextDismiss = false
        scope.launch {
            try {
                commit()
                popOnce()
            } catch (cancelled: CancellationException) {
                if (scope.isActive) popOnce()
                throw cancelled
            } catch (error: Throwable) {
                if (onError != null) {
                    if (!dismissSeenForActiveSelect) suppressNextDismiss = true
                    onError.invoke(error.message ?: fallbackError)
                } else {
                    popOnce()
                }
            } finally {
                committing = false
            }
        }
    }

    fun onSelectAction(commit: suspend () -> si.goat.mobile.core.auth.CoreActionResult) {
        if (committing || popped) return
        committing = true
        dismissSeenForActiveSelect = false
        suppressNextDismiss = false
        scope.launch {
            try {
                val (ok, err) = ThreadSheetActionHelper.evaluateResult(commit())
                if (ok) {
                    popOnce()
                } else if (onError != null) {
                    if (!dismissSeenForActiveSelect) suppressNextDismiss = true
                    onError.invoke(err ?: fallbackError)
                } else {
                    popOnce()
                }
            } catch (cancelled: CancellationException) {
                if (scope.isActive) popOnce()
                throw cancelled
            } catch (error: Throwable) {
                if (onError != null) {
                    if (!dismissSeenForActiveSelect) suppressNextDismiss = true
                    onError.invoke(error.message ?: fallbackError)
                } else {
                    popOnce()
                }
            } finally {
                committing = false
            }
        }
    }

    fun onDismiss() {
        if (committing) {
            dismissSeenForActiveSelect = true
            return
        }
        if (suppressNextDismiss) {
            suppressNextDismiss = false
            return
        }
        popOnce()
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
    var commitError by remember(key) { mutableStateOf<String?>(null) }
    var sheetInstance by remember(key) { mutableStateOf(0) }
    val modelFailed = stringResource(R.string.l10n_ts_model_failed)
    val popGuard = remember(scope, navigator, key, modelFailed) {
        ThreadModelPickerPopGuard(
            scope = scope,
            fallbackError = modelFailed,
            onPop = {
                commitError = null
                navigator.goBack()
            },
            onError = { msg ->
                commitError = msg
                sheetInstance += 1
            },
        )
    }
    androidx.compose.runtime.key(sheetInstance) {
        ComposerModelPickerSheet(
            models = models,
            selection = selection,
            onSelect = { next ->
                commitError = null
                popGuard.onSelectAction { coreClient.updateComposerSelection(key, next) }
            },
            onDismiss = { popGuard.onDismiss() },
            errorMessage = commitError,
            onDismissError = { commitError = null },
        )
    }
}

@Composable
private fun ThreadQueueRouteScreen(ref: GoatThreadRef, coreClient: GoatCoreClient) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val scope = rememberCoroutineScope()
    val key = remember(coreClient, ref) { coreClient.threadKey(ref.environmentId, ref.threadId) }
    val thread by coreClient.observeThread(key).collectAsStateWithLifecycle()
    val queued = thread?.outbox.orEmpty()
    var queueError by remember(key) { mutableStateOf<String?>(null) }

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
            Text(stringResource(R.string.l10n_ts_queued_title), style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            TextButton(onClick = { navigator.goBack() }) { Text(stringResource(R.string.action_close), color = colors.foregroundMuted) }
        }
        ThreadSheetActionHelper.BlockerBanner(errorMessage = queueError, onDismiss = { queueError = null })
        if (queued.isEmpty()) {
            Text(stringResource(R.string.l10n_ts_queued_empty), color = colors.foregroundMuted)
        } else {
            LazyColumn(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                items(queued, key = { it.id }) { item ->
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(item.text, color = colors.foreground)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            (coreClient as? ThreadExtendedActionsClient)?.let { ext ->
                                TextButton(
                                    onClick = {
                                        scope.launch {
                                            val (_, err) = ThreadSheetActionHelper.evaluateResult(ext.promoteQueuedToSteer(key, item.id))
                                            queueError = err
                                        }
                                    },
                                ) {
                                    Text(stringResource(R.string.b23t_steer))
                                }
                            }
                            TextButton(
                                onClick = {
                                    scope.launch {
                                        val (_, err) = ThreadSheetActionHelper.evaluateResult(coreClient.retryOutboxItem(key, item.id))
                                        queueError = err
                                    }
                                },
                            ) {
                                Text(stringResource(R.string.action_retry))
                            }
                            TextButton(
                                onClick = {
                                    scope.launch {
                                        val (_, err) = ThreadSheetActionHelper.evaluateResult(coreClient.cancelOutboxItem(key, item.id))
                                        queueError = err
                                    }
                                },
                            ) {
                                Text(stringResource(R.string.action_cancel), color = colors.danger)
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
    var stopError by remember(key) { mutableStateOf<String?>(null) }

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
            Text(stringResource(R.string.b26_sheet_background), style = MaterialTheme.typography.titleLarge, color = colors.foreground)
            TextButton(onClick = { navigator.goBack() }) { Text(stringResource(R.string.action_close), color = colors.foregroundMuted) }
        }
        ThreadSheetActionHelper.BlockerBanner(errorMessage = stopError, onDismiss = { stopError = null })
        if (activeItems.isEmpty()) {
            Text(stringResource(R.string.l10n_ts_background_empty), color = colors.foregroundMuted)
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
                                scope.launch {
                                    val (_, err) = ThreadSheetActionHelper.evaluateResult(coreClient.stopThreadRun(targetKey))
                                    stopError = err
                                }
                            },
                        ) {
                            Text(stringResource(R.string.l10n_ts_stop), color = if (canStop) colors.danger else colors.foregroundMuted)
                        }
                    }
                    HorizontalDivider(color = colors.divider)
                }
            }
        }
    }
}
