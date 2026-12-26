package si.goat.mobile.features.artifacts

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.ArtifactRecord
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.richcontent.ProvideRichContent
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.theme.GoatTheme

internal enum class InitialLoadStatus {
    LOADING,
    WAITING,
    FAILED,
}

/**
 * Full-screen route viewer mirroring RN `ArtifactViewerScreen` (ArtifactViewerScreen.tsx:31-147)
 * combined with the `useNativeHeader = true` viewer branch of `ScopedArtifacts` (ArtifactsBrowser.tsx:536-740).
 */
@Composable
fun ArtifactViewerScreen(
    route: GoatRoute.ArtifactViewer,
    host: GoatRichContentHost,
    workspace: StateFlow<WorkspaceSnapshot>? = null,
) {
    val navigator = LocalGoatNavigator.current
    val colors = GoatTheme.colors
    val parsed = remember(route) { parseArtifactViewerRoute(route) }
    val knownHosts = workspace?.let { flow -> flow.collectAsStateWithLifecycle().value.hosts }.orEmpty()
    val machineFallback = stringResource(R.string.artifacts_machine_fallback)
    val args = parsed?.let { routeArgs ->
        val name = resolveArtifactMachineName(
            routeLabel = routeArgs.machineLabel,
            environmentId = routeArgs.environmentId,
            knownName = knownHosts.firstOrNull { it.id == routeArgs.environmentId }?.name,
        )
        // Sentences such as "Connect to %s" still need words when nothing names the machine.
        routeArgs.copy(machineLabel = name ?: machineFallback, machineName = name)
    }

    if (args == null) {
        ArtifactViewerPlaceholder(
            title = stringResource(R.string.artifacts_default_title),
            subtitle = null,
            onBack = { navigator.goBack() },
        ) {
            Text(
                text = stringResource(R.string.artifacts_load_failed),
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(16.dp),
            )
        }
        return
    }

    ArtifactDrafts.goneText(args.environmentId, args.artifactId)?.let { text ->
        val leave: () -> Unit = {
            ArtifactDrafts.forget(args.environmentId, args.artifactId)
            navigator.goBack()
        }
        ArtifactViewerPlaceholder(
            title = stringResource(R.string.artifacts_default_title),
            subtitle = args.machineName,
            onBack = { navigator.goBack() },
        ) { GoneArtifactText(text, onDiscard = leave) }
        return
    }

    when (val cacheState = rememberArtifactCache(host, args.environmentId)) {
        ArtifactCacheState.Denied -> {
            ArtifactViewerPlaceholder(
                title = stringResource(R.string.artifacts_default_title),
                subtitle = args.machineName,
                onBack = { navigator.goBack() },
            ) {
                Text(
                    text = stringResource(R.string.artifacts_load_failed),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(16.dp),
                )
            }
        }
        ArtifactCacheState.Loading -> {
            ArtifactViewerPlaceholder(
                title = stringResource(R.string.artifacts_default_title),
                subtitle = args.machineName,
                onBack = { navigator.goBack() },
            ) {
                Box(
                    modifier = Modifier.fillMaxSize(),
                    contentAlignment = Alignment.Center,
                ) {
                    CircularProgressIndicator(
                        color = colors.foreground,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(28.dp),
                    )
                }
            }
        }
        is ArtifactCacheState.Ready -> {
            ArtifactViewerLoaded(
                args = args,
                host = host,
                cache = cacheState.cache,
                onBack = { navigator.goBack() },
            )
        }
    }
}

/**
 * RN ArtifactViewerScreen's first load (ArtifactViewerScreen.tsx:79-97): a cached copy opens at once; offline it
 * waits or fails; otherwise it reads the artifact live. A refused read clears the offline copies and still ends
 * failed, so the screen shows "Could not load artifacts" and Retry instead of loading forever.
 */
internal suspend fun loadInitialArtifact(
    host: GoatRichContentHost,
    cache: ArtifactCache,
    args: ArtifactViewerRouteArgs,
    connected: Boolean,
    connecting: Boolean,
    onStatus: (InitialLoadStatus) -> Unit,
    onArtifact: (ArtifactRecord) -> Unit,
) {
    val cached = withContext(Dispatchers.IO) {
        cache.readDetail(args.artifactId)?.value?.artifact
            ?: cache.readList()?.value?.firstOrNull { it.artifactId == args.artifactId }
    }
    if (cached != null) {
        onArtifact(cached)
        return
    }
    if (!connected) {
        onStatus(if (connecting) InitialLoadStatus.WAITING else InitialLoadStatus.FAILED)
        return
    }
    onStatus(InitialLoadStatus.LOADING)
    val result = host.getArtifact(args.environmentId, args.artifactId)
    if (!cache.current()) return
    when (result) {
        is HostCallResult.Success -> onArtifact(result.value.artifact)
        is HostCallResult.Failure -> {
            if (result.error.isDenied || result.error.isNotFound) ArtifactDrafts.markGone(args.environmentId, args.artifactId)
            if (result.error.isDenied) withContext(Dispatchers.IO) { cache.clear() }
            onStatus(InitialLoadStatus.FAILED)
        }
    }
}


@Composable
private fun ArtifactViewerPlaceholder(
    title: String,
    subtitle: String?,
    onBack: () -> Unit,
    content: @Composable () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .navigationBarsPadding(),
    ) {
        ArtifactViewerTopBar(title = title, subtitle = subtitle, onBack = onBack)
        content()
    }
}

@Composable
private fun ArtifactViewerLoaded(
    args: ArtifactViewerRouteArgs,
    host: GoatRichContentHost,
    cache: ArtifactCache,
    onBack: () -> Unit,
) {
    val colors = GoatTheme.colors
    val linkPhase by host.observeEnvironmentLink(args.environmentId).collectAsStateWithLifecycle()
    val connected = linkPhase.isConnected
    val connecting = linkPhase.isConnecting

    var artifact by remember(args.environmentId, args.artifactId, cache) { mutableStateOf<ArtifactRecord?>(null) }
    var liveTitle by remember(args.environmentId, args.artifactId, cache) { mutableStateOf<String?>(null) }
    var status by remember(args.environmentId, args.artifactId, cache) { mutableStateOf(InitialLoadStatus.LOADING) }
    var attempt by remember(args.environmentId, args.artifactId, cache) { mutableIntStateOf(0) }

    LaunchedEffect(args.environmentId, args.artifactId, cache, connected, connecting, attempt) {
        loadInitialArtifact(host, cache, args, connected, connecting, onStatus = { status = it }) { artifact = it }
    }

    val currentArtifact = artifact
    if (currentArtifact == null) {
        ArtifactViewerPlaceholder(
            title = liveTitle ?: stringResource(R.string.artifacts_default_title),
            subtitle = args.machineName,
            onBack = onBack,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                when (status) {
                    InitialLoadStatus.WAITING -> {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            CircularProgressIndicator(
                                color = colors.foreground,
                                strokeWidth = 2.dp,
                                modifier = Modifier.size(16.dp),
                            )
                            Text(
                                text = stringResource(R.string.artifacts_waiting_for_connection),
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                    InitialLoadStatus.LOADING -> {
                        Text(
                            text = stringResource(R.string.artifacts_opening),
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.foreground,
                        )
                    }
                    InitialLoadStatus.FAILED -> {
                        Text(
                            text = stringResource(R.string.artifacts_load_failed),
                            style = MaterialTheme.typography.bodyLarge,
                            color = colors.foreground,
                        )
                        if (connected) {
                            val retryLabel = stringResource(R.string.action_retry)
                            GoatSecondaryButton(
                                text = retryLabel,
                                onClick = { attempt += 1 },
                                modifier = Modifier.semantics { contentDescription = retryLabel },
                            )
                        }
                    }
                }
            }
        }
        return
    }

    ScopedArtifactViewer(
        args = args,
        initialArtifact = currentArtifact,
        host = host,
        cache = cache,
        connected = connected,
        connecting = connecting,
        liveTitle = liveTitle,
        onTitleChange = { liveTitle = it },
        onBack = onBack,
    )
}

@Composable
private fun ScopedArtifactViewer(
    args: ArtifactViewerRouteArgs,
    initialArtifact: ArtifactRecord,
    host: GoatRichContentHost,
    cache: ArtifactCache,
    connected: Boolean,
    connecting: Boolean,
    liveTitle: String?,
    onTitleChange: (String) -> Unit,
    onBack: () -> Unit,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val strings = remember(context) { ResourcesArtifactStrings(context.resources) }
    val scope = rememberCoroutineScope()
    val controller = remember(host, args.environmentId, cache, initialArtifact.artifactId, strings) {
        ArtifactsController(
            host = host,
            environmentId = args.environmentId,
            cache = cache,
            scope = scope,
            strings = strings,
            hasInitialArtifact = true,
            initialActions = args.showActions,
            onArtifactChange = { onTitleChange(it.title) },
        ).apply { resumeDraft(initialArtifact.artifactId) }
    }

    DisposableEffect(controller) {
        onDispose { controller.dispose() }
    }

    DisposableEffect(host, args.environmentId, connected) {
        val parityHost = host as? ArtifactParityHost
        val subId = if (connected && parityHost != null) parityHost.subscribeArtifacts(args.environmentId) else null
        onDispose {
            if (subId != null && parityHost != null) {
                parityHost.unsubscribeArtifacts(args.environmentId, subId)
            }
        }
    }

    LaunchedEffect(controller, args.environmentId, connected) {
        ArtifactInvalidationEpochStore.events.collect { event ->
            if (event.environmentId != args.environmentId) return@collect
            val prevViewer = controller.uiState.value.viewer
            val wasTrackingLatest = prevViewer == null || prevViewer.version == null ||
                prevViewer.version == prevViewer.artifact.latestVersion
            val versionAdvanced = prevViewer != null &&
                event.artifact.artifactId == prevViewer.artifact.artifactId &&
                event.artifact.latestVersion > prevViewer.artifact.latestVersion

            controller.applyLiveInvalidation(event)

            val unsaved = ArtifactDrafts.goneText(args.environmentId, initialArtifact.artifactId) != null
            if (event.deleted && event.artifact.artifactId == initialArtifact.artifactId && !unsaved) {
                ArtifactNoticeStore.setNotice(strings.deletedNotice())
                onBack()
            } else if (
                !event.deleted &&
                !event.localWrite &&
                event.artifact.artifactId == initialArtifact.artifactId &&
                connected &&
                versionAdvanced &&
                wasTrackingLatest
            ) {
                controller.openArtifact(
                    artifact = event.artifact,
                    connected = true,
                    initialVersion = event.artifact.latestVersion,
                    forceInitialVersion = true,
                )
            }
        }
    }

    LaunchedEffect(controller, initialArtifact, connected, args.version) {
        controller.openArtifact(
            artifact = initialArtifact,
            connected = connected,
            initialVersion = args.version,
        )
    }

    val state by controller.uiState.collectAsStateWithLifecycle()
    val viewer = state.viewer

    BackHandler(enabled = true) {
        if (state.draft != null) controller.leaveEdit()
        else if (state.sheet != null) controller.closeSheet()
        else controller.closeViewer(onBack)
    }

    val headerTitle = liveTitle ?: viewer?.artifact?.title ?: initialArtifact.title
    val versions = viewer?.detail?.versions.orEmpty()
    val currentVersion = viewer?.version?.let { v -> versions.firstOrNull { it.version == v } }
    val writable = connected && viewer?.detailSource == ArtifactSource.Live
    val toggle = currentVersion?.let { pinToggle(versions, it.version, writable) }
    val mode = viewer?.let { viewerFor(it.artifact.kind) } ?: ArtifactViewerKind.SOURCE

    val richScope = remember(host, args.environmentId, args.machineLabel) {
        RichContentScope(
            host = host,
            environmentId = args.environmentId,
            threadId = null,
            machineLabel = args.machineLabel,
        )
    }

    ProvideRichContent(richScope) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(colors.screen)
                .navigationBarsPadding(),
        ) {
            val versionCount = viewer?.artifact?.versionCount ?: versions.size
            val fullBody = rememberArtifactFullBody(viewer?.takeIf { state.draft == null }, mode, state.showSource)
            ArtifactViewerTopBar(
                title = headerTitle,
                subtitle = if (viewer != null && fullBody != null) artifactFullBodySubtitle(viewer, versionCount, args.machineName.orEmpty(), strings) else args.machineName,
                onBack = { if (state.draft != null) controller.leaveEdit() else controller.closeViewer(onBack) },
            )

            if (viewer == null) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .padding(16.dp),
                    contentAlignment = Alignment.TopStart,
                ) {
                    Text(
                        text = if (state.denied) {
                            stringResource(R.string.artifacts_load_failed)
                        } else {
                            stringResource(R.string.artifacts_opening)
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                }
            } else if (state.draft != null) {
                state.draft?.let { ArtifactEditor(it, controller, connected, Modifier.weight(1f)) }
            } else {
                if (state.actionError != null && state.sheet == null) {
                    GoatFeedbackBanner(
                        message = state.actionError.orEmpty(),
                        isDanger = true,
                        onDismiss = controller::clearActionError,
                        modifier = Modifier.padding(start = 16.dp, top = 12.dp, end = 16.dp),
                    )
                }
                if (fullBody != null) {
                    ArtifactFullBodyView(
                        body = fullBody,
                        versionId = currentVersion?.versionId ?: viewer.artifact.artifactId,
                        title = viewer.artifact.title,
                        modifier = Modifier.weight(1f).fillMaxWidth(),
                    )
                } else {
                    Column(
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth()
                            .verticalScroll(rememberScrollState())
                            .padding(16.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        ArtifactViewerMetaRow(
                            viewer = viewer,
                            versionCount = versionCount,
                            // The header above names the machine already.
                            machineLabel = "",
                        )
                        if (versions.isNotEmpty()) {
                            ArtifactVersionStrip(
                                versions = versions,
                                selectedVersion = viewer.version,
                                onSelectVersion = { controller.selectVersion(it, connected = connected) },
                            )
                        }
                        if (currentVersion != null && toggle != null) {
                            ArtifactPinSection(
                                currentVersion = currentVersion,
                                toggle = toggle,
                                pinBusy = viewer.pinBusy,
                                pinMessage = viewer.pinMessage,
                                machineLabel = args.machineLabel,
                                onTogglePin = { v, pin -> controller.togglePin(v, pin) },
                            )
                        }
                        ArtifactViewerBody(
                            viewer = viewer,
                            mode = mode,
                            showSource = state.showSource,
                            versionId = currentVersion?.versionId ?: viewer.artifact.artifactId,
                            connected = connected,
                            connecting = connecting,
                            machineLabel = args.machineLabel,
                            onShowSource = { controller.setShowSource(true) },
                        )
                    }
                }

                GoatHairline()
                ArtifactViewerBottomBar(
                    showSource = state.showSource,
                    shareEnabled = viewer.text is ArtifactTextState.Ready,
                    onToggleShowSource = controller::toggleShowSource,
                    onOpenVersions = { controller.openSheet(ArtifactSheet.VERSIONS) },
                    onOpenShare = { controller.openSheet(ArtifactSheet.SHARE) },
                    onOpenMore = { controller.openSheet(ArtifactSheet.MORE) },
                )

                when (state.sheet) {
                    ArtifactSheet.SHARE -> {
                        val ready = viewer.text as? ArtifactTextState.Ready
                        if (ready != null) {
                            ArtifactShareSheet(
                                viewer = viewer,
                                readyText = ready.text,
                                actionError = state.actionError,
                                onActionError = controller::setActionError,
                                onDismiss = controller::closeSheet,
                            )
                        }
                    }
                    ArtifactSheet.MORE -> {
                        ArtifactMoreSheet(
                            viewer = viewer,
                            state = state,
                            writable = writable,
                            canEdit = controller.canEditText(state),
                            onEditText = controller::startEdit,
                            onOpenRename = controller::openRename,
                            onRenameValueChange = controller::setRenameValue,
                            onSaveRename = controller::performRename,
                            onCancelRename = controller::closeRename,
                            onToggleStar = controller::performStar,
                            onOpenDeleteConfirm = controller::openConfirmDelete,
                            onConfirmDelete = { controller.performDelete(onDeleted = onBack) },
                            onCancelDelete = controller::closeConfirmDelete,
                            onDismiss = controller::closeSheet,
                        )
                    }
                    ArtifactSheet.VERSIONS -> {
                        ArtifactVersionsSheet(
                            viewer = viewer,
                            state = state,
                            writable = writable,
                            connected = connected,
                            machineLabel = args.machineLabel,
                            onSelectVersion = { controller.selectVersion(it, connected = connected) },
                            onTogglePin = { v, pin -> controller.togglePin(v, pin) },
                            onRestoreVersion = { controller.performRestore(it, connected = connected) },
                            onRefresh = {
                                controller.clearActionError()
                                controller.openArtifact(viewer.artifact, connected = connected)
                            },
                            onDismiss = controller::closeSheet,
                        )
                    }
                    null -> Unit
                }
            }
        }
    }
}
