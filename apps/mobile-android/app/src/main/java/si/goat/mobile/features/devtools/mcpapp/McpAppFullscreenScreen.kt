package si.goat.mobile.features.devtools.mcpapp

import android.os.Handler
import android.os.Looper
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt
import kotlinx.coroutines.flow.MutableStateFlow
import si.goat.mobile.R
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.McpAppDocument
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Full-screen MCP app modal (`features/threads/McpAppFullscreenScreen.tsx` + `McpAppWebView.tsx`).
 * Resolves the stored tool call from [host] with `route.revision`, observes `awaitingUser` on
 * `host.conversationThreadFor(...)` to auto-exit when approvals or user input arrive while on top,
 * and mounts the sandboxed outer-document WebView with a secret-guarded JS relay.
 */
@Composable
fun McpAppFullscreenScreen(
    route: GoatRoute.ThreadMcpApp,
    host: GoatRichContentHost,
) {
    val navigator = LocalGoatNavigator.current
    val environmentId = route.ref.environmentId
    val threadId = route.ref.threadId
    val itemId = route.itemId

    val routeInStack = navigator.stack.any { it.route == route }
    var wasInStack by remember(route) { mutableStateOf(routeInStack) }
    if (routeInStack && !wasInStack) {
        wasInStack = true
    }
    val isTopRoute = if (wasInStack) {
        navigator.topRoute == route
    } else {
        navigator.stack.none { it.route == route }
    }

    val latestIsTopRoute = rememberUpdatedState(isTopRoute)
    val topRouteFlow = remember(route) { MutableStateFlow(isTopRoute) }
    SideEffect { topRouteFlow.value = isTopRoute }

    val exitCoordinator = remember(route, navigator) {
        McpAppFullscreenExitCoordinator(
            isTopRoute = { latestIsTopRoute.value },
            onGoBack = { navigator.goBack() },
        )
    }

    LaunchedEffect(isTopRoute, exitCoordinator) {
        exitCoordinator.onTopRouteChanged(isTopRoute)
    }

    BackHandler(enabled = true) { exitCoordinator.requestExit() }

    if (environmentId.isBlank() || threadId.isBlank() || itemId.isBlank()) {
        McpAppUnavailableScreen(onClose = { exitCoordinator.requestExit() })
        return
    }

    val conversationThreadId = host.conversationThreadFor(
        environmentId = environmentId,
        threadId = threadId,
        requested = route.conversationThreadId,
    )
    val awaitingUser by host.observeAwaitingUser(environmentId, conversationThreadId).collectAsStateWithLifecycle()

    LaunchedEffect(host, environmentId, conversationThreadId, exitCoordinator, topRouteFlow) {
        exitCoordinator.observeAutoExit(
            host = host,
            environmentId = environmentId,
            conversationThreadId = conversationThreadId,
            topRouteFlow = topRouteFlow,
        )
    }

    McpAppFullscreenContent(
        route = route,
        conversationThreadId = conversationThreadId,
        host = host,
        awaitingUser = awaitingUser,
        isTopRoute = isTopRoute,
        onClose = { exitCoordinator.requestExit() },
    )
}

@Composable
private fun McpAppUnavailableScreen(onClose: () -> Unit) {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(GoatTheme.colors.screen)
            .statusBarsPadding(),
    ) {
        McpAppHeader(title = stringResource(R.string.mcp_app_default_title), onClose = onClose)
        Box(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .navigationBarsPadding(),
        ) {
            Text(
                text = stringResource(R.string.mcp_app_unavailable),
                style = MaterialTheme.typography.bodyMedium,
                color = GoatTheme.colors.foregroundMuted,
                modifier = Modifier.padding(24.dp),
            )
        }
    }
}

@Composable
private fun McpAppHeader(
    title: String,
    onClose: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.screen),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.HeaderRowHeight)
                .padding(start = 16.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = title,
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f)
                    .semantics { heading() },
            )
            IconButton(
                onClick = onClose,
                modifier = Modifier.size(GoatTokens.MinTouchTarget),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Close,
                    contentDescription = stringResource(R.string.mcp_app_exit_fullscreen),
                    tint = colors.foreground,
                    modifier = Modifier.size(20.dp),
                )
            }
        }
        HorizontalDivider(
            thickness = GoatTokens.BorderWidth,
            color = colors.border,
        )
    }
}

@Composable
private fun McpAppFullscreenContent(
    route: GoatRoute.ThreadMcpApp,
    conversationThreadId: String,
    host: GoatRichContentHost,
    awaitingUser: Boolean,
    isTopRoute: Boolean,
    onClose: () -> Unit,
) {
    val environmentId = route.ref.environmentId
    val threadId = route.ref.threadId
    val itemId = route.itemId
    val context = LocalContext.current
    val cancelLabel = stringResource(R.string.action_cancel)
    val defaultTitle = stringResource(R.string.mcp_app_default_title)
    val mainHandler = remember { Handler(Looper.getMainLooper()) }
    val latestOnClose = rememberUpdatedState(onClose)
    val latestAwaitingUser = rememberUpdatedState(awaitingUser)
    val latestIsTopRoute = rememberUpdatedState(isTopRoute)
    val confirmController = remember(environmentId, threadId, itemId, cancelLabel) {
        McpAppConfirmController(cancelLabel = cancelLabel)
    }
    val pendingConfirm by confirmController.pending.collectAsStateWithLifecycle()

    var phase by remember(environmentId, threadId, itemId) {
        mutableStateOf<McpAppBodyPhase>(McpAppBodyPhase.Resolving)
    }
    var lastDocument by remember(environmentId, threadId, itemId) {
        mutableStateOf<McpAppDocument?>(null)
    }
    var documentKeyCounter by remember(environmentId, threadId, itemId) { mutableIntStateOf(0) }
    var restoreNonce by remember(environmentId, threadId, itemId) { mutableIntStateOf(0) }
    var lastRestoreNonce by remember(environmentId, threadId, itemId) { mutableIntStateOf(0) }

    LaunchedEffect(environmentId, threadId, itemId, route.revision, restoreNonce) {
        val isRestore = restoreNonce != lastRestoreNonce
        lastRestoreNonce = restoreNonce
        if (!isRestore && lastDocument == null) {
            phase = McpAppBodyPhase.Resolving
        }
        when (val resolved = resolveMcpAppForFullscreen(host, route).result) {
            is HostCallResult.Success -> {
                val current = phase
                if (!isRestore && current is McpAppBodyPhase.Active && current.document == resolved.value) {
                    return@LaunchedEffect
                }
                lastDocument = resolved.value
                phase = McpAppStateMachine.onResolved(resolved.value, documentKey = documentKeyCounter)
            }
            is HostCallResult.Failure -> {
                val fallback = lastDocument
                phase = if (isRestore && fallback != null) {
                    McpAppStateMachine.onRestore(fallback, previousDocumentKey = documentKeyCounter - 1)
                } else {
                    McpAppStateMachine.onResolveFailed()
                }
            }
        }
    }

    DisposableEffect(confirmController) {
        onDispose { confirmController.dismissAll() }
    }

    val headerTitle = when (val current = phase) {
        is McpAppBodyPhase.Active -> McpAppStateMachine.serverLabel(current.document.server, defaultTitle)
        is McpAppBodyPhase.NavigatedAway -> McpAppStateMachine.serverLabel(current.server, defaultTitle)
        is McpAppBodyPhase.Closed -> McpAppStateMachine.serverLabel(current.server, defaultTitle)
        is McpAppBodyPhase.Failed -> McpAppStateMachine.serverLabel(current.server, defaultTitle)
        McpAppBodyPhase.Resolving,
        McpAppBodyPhase.Unavailable,
        -> defaultTitle
    }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(GoatTheme.colors.screen)
            .statusBarsPadding(),
    ) {
        McpAppHeader(title = headerTitle, onClose = onClose)
        BoxWithConstraints(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .navigationBarsPadding(),
        ) {
            val containerWidthDp = maxWidth.value.roundToInt()
            val containerHeightDp = maxHeight.value.roundToInt()
            when (val current = phase) {
                McpAppBodyPhase.Resolving -> McpAppLoadingOverlay()
                McpAppBodyPhase.Unavailable -> {
                    Text(
                        text = stringResource(R.string.mcp_app_unavailable),
                        style = MaterialTheme.typography.bodyMedium,
                        color = GoatTheme.colors.foregroundMuted,
                        modifier = Modifier.padding(24.dp),
                    )
                }
                is McpAppBodyPhase.Active -> {
                    key(current.documentKey, current.generation) {
                        McpAppActiveSessionBody(
                            environmentId = environmentId,
                            threadId = threadId,
                            conversationThreadId = conversationThreadId,
                            itemId = itemId,
                            document = current.document,
                            loaded = current.loaded,
                            surfaceMode = McpAppSurfaceMode.Fullscreen(
                                containerWidthDp = containerWidthDp,
                                containerHeightDp = containerHeightDp,
                                onExitFullscreen = { latestOnClose.value() },
                            ),
                            host = host,
                            context = context,
                            mainHandler = mainHandler,
                            confirmController = confirmController,
                            isAwaitingUser = { latestAwaitingUser.value },
                            isFocused = { latestIsTopRoute.value },
                            onPageLoaded = { phase = McpAppStateMachine.onPageLoaded(phase) },
                            onLoadError = { phase = McpAppStateMachine.onLoadError(phase) },
                            onRenderProcessGone = {
                                phase = McpAppStateMachine.onRenderProcessGone(phase)
                            },
                            onNavigatedAway = {
                                phase = McpAppStateMachine.onNavigatedAway(phase)
                            },
                            onSessionFailed = {
                                phase = McpAppStateMachine.onSessionFailed(current.document.server)
                            },
                        )
                    }
                }
                is McpAppBodyPhase.NavigatedAway -> {
                    val server = McpAppStateMachine.serverLabel(current.server, defaultTitle)
                    McpAppCenteredStatusMessage(
                        text = stringResource(R.string.mcp_app_navigated_away, server),
                    )
                }
                is McpAppBodyPhase.Closed -> {
                    val server = McpAppStateMachine.serverLabel(current.server, defaultTitle)
                    McpAppClosedBody(
                        server = server,
                        onRestore = {
                            documentKeyCounter += 1
                            restoreNonce += 1
                        },
                    )
                }
                is McpAppBodyPhase.Failed -> {
                    val server = McpAppStateMachine.serverLabel(current.server, defaultTitle)
                    McpAppCenteredStatusMessage(
                        text = stringResource(R.string.mcp_app_unable_to_load, server),
                    )
                }
            }
        }
    }

    pendingConfirm?.let { prompt ->
        McpAppConfirmDialog(
            prompt = prompt,
            onApprove = { confirmController.respond(approved = true) },
            onDecline = { confirmController.respond(approved = false) },
        )
    }
}
