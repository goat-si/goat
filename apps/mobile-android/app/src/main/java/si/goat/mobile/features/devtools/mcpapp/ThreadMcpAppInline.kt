package si.goat.mobile.features.devtools.mcpapp

import android.os.Handler
import android.os.Looper
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import kotlin.math.roundToInt
import si.goat.mobile.R
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.McpAppDocument
import si.goat.mobile.features.richcontent.livehtml.LocalThreadWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS
import si.goat.mobile.features.richcontent.livehtml.WidgetWebViewLruPool
import si.goat.mobile.features.richcontent.livehtml.WidgetWebViewSlotRegistration
import si.goat.mobile.features.richcontent.livehtml.mobileWidgetWebViewLru
import si.goat.mobile.features.richcontent.livehtml.rememberWidgetWebViewSlot
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val InlinePlaceholderShape = RoundedCornerShape(8.dp)

/**
 * Inline MCP app feed host (`features/threads/McpAppWebView.tsx` `ThreadMcpApp` with
 * `displayMode = "inline"`, mounted from `renderFeedEntry.tsx:211-224`).
 *
 * Shares [mobileWidgetWebViewLru] with live-HTML cards to bound live WebViews, releases the
 * WebView and session when evicted, scrolled away, or backgrounded, renders RN's restore
 * placeholder for inactive slots, validates `conversationThreadId` through
 * [GoatRichContentHost.conversationThreadFor], clamps app-reported heights to `[80, 420]` dp,
 * and recreates the inline WebView when fullscreen closes.
 */
@Composable
fun ThreadMcpAppInline(
    environmentId: String,
    threadId: String,
    conversationThreadId: String,
    itemId: String,
    revision: String?,
    host: GoatRichContentHost,
    modifier: Modifier = Modifier,
) {
    ThreadMcpAppInlineInternal(
        environmentId = environmentId,
        threadId = threadId,
        conversationThreadId = conversationThreadId,
        itemId = itemId,
        revision = revision,
        host = host,
        pool = mobileWidgetWebViewLru,
        modifier = modifier,
    )
}

@Composable
internal fun ThreadMcpAppInlineInternal(
    environmentId: String,
    threadId: String,
    conversationThreadId: String,
    itemId: String,
    revision: String?,
    host: GoatRichContentHost,
    pool: WidgetWebViewLruPool,
    modifier: Modifier = Modifier,
) {
    if (
        environmentId.isBlank() ||
        threadId.isBlank() ||
        conversationThreadId.isBlank() ||
        itemId.isBlank()
    ) {
        McpAppInlineBorderedBox(
            modifier = modifier
                .fillMaxWidth()
                .padding(bottom = MCP_APP_INLINE_BOTTOM_MARGIN_DP.dp)
                .height(MCP_APP_INLINE_MAX_HEIGHT_DP.dp),
        ) {
            McpAppCenteredStatusMessage(text = stringResource(R.string.mcp_app_unavailable))
        }
        return
    }

    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val cancelLabel = stringResource(R.string.action_cancel)
    val defaultTitle = stringResource(R.string.mcp_app_default_title)
    val navigator = LocalGoatNavigator.current
    val mainHandler = remember { Handler(Looper.getMainLooper()) }
    val slotKey = remember(environmentId, threadId, itemId) {
        McpAppInlineHeightCache.slotKey(environmentId, threadId, itemId)
    }
    val hostEntryKey = remember(navigator, environmentId, threadId, itemId) {
        navigator.stack.lastOrNull()?.key
    }
    val validatedConversationThreadId = host.conversationThreadFor(
        environmentId = environmentId,
        threadId = threadId,
        requested = conversationThreadId,
    )
    val latestRevision = rememberUpdatedState(revision)
    val presentationController = remember(
        environmentId,
        threadId,
        validatedConversationThreadId,
        itemId,
        navigator,
        hostEntryKey,
    ) {
        McpAppInlinePresentationController(
            environmentId = environmentId,
            threadId = threadId,
            conversationThreadId = validatedConversationThreadId,
            itemId = itemId,
            revisionProvider = { latestRevision.value },
            navigator = navigator,
            hostEntryKey = hostEntryKey,
        )
    }

    val awaitingUser by host.observeAwaitingUser(environmentId, validatedConversationThreadId).collectAsStateWithLifecycle()
    val latestAwaitingUser = rememberUpdatedState(awaitingUser)
    val isHostFocused = presentationController.isHostFocused
    val latestIsHostFocused = rememberUpdatedState(isHostFocused)

    val confirmController = remember(environmentId, threadId, itemId, cancelLabel) {
        McpAppConfirmController(cancelLabel = cancelLabel)
    }
    val pendingConfirm by confirmController.pending.collectAsStateWithLifecycle()

    var heightDp by remember(slotKey, pool) {
        mutableIntStateOf(
            pool.getCachedHeight(slotKey)
                ?: McpAppInlineHeightCache.get(slotKey)
                ?: MCP_APP_INLINE_MAX_HEIGHT_DP,
        )
    }
    var presentedFullscreen by remember(presentationController) { mutableStateOf(false) }
    var phase by remember(environmentId, threadId, itemId) {
        mutableStateOf<McpAppBodyPhase>(McpAppBodyPhase.Resolving)
    }
    var lastDocument by remember(environmentId, threadId, itemId) {
        mutableStateOf<McpAppDocument?>(null)
    }
    var documentKeyCounter by remember(environmentId, threadId, itemId) { mutableIntStateOf(0) }
    var restoreNonce by remember(environmentId, threadId, itemId) { mutableIntStateOf(0) }
    var lastRestoreNonce by remember(environmentId, threadId, itemId) { mutableIntStateOf(0) }
    var sessionEpoch by remember(environmentId, threadId, itemId) { mutableIntStateOf(0) }
    val releaseHandle = remember(environmentId, threadId, itemId) { McpAppReleaseHandle() }

    var isActivityForeground by remember(lifecycleOwner) {
        mutableStateOf(lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED))
    }

    val feedVisibility = LocalThreadWidgetVisibility.current
    val latestFeedVisibility = rememberUpdatedState(feedVisibility)
    val slotState = computeMcpAppInlineSlotState(
        phase = phase,
        presentedFullscreen = presentedFullscreen,
        routeFocused = isHostFocused,
        activityForeground = isActivityForeground,
        feedVisibility = feedVisibility,
    )
    val latestLruEnabled = rememberUpdatedState(slotState.enabled)

    DisposableEffect(lifecycleOwner, pool, slotKey, releaseHandle) {
        var wasForeground = lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
        val observer = LifecycleEventObserver { owner, event ->
            val foreground = owner.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)
            isActivityForeground = foreground
            if (event == Lifecycle.Event.ON_STOP || !foreground) {
                wasForeground = false
                if (latestLruEnabled.value) {
                    pool.updateSlot(
                        id = slotKey,
                        input = WidgetWebViewSlotRegistration(
                            visible = false,
                            streaming = false,
                            sizeVisible = 0f,
                        ),
                    )
                }
                releaseHandle.releaseNow()
                phase = McpAppStateMachine.onDeactivated(phase)
                sessionEpoch += 1
            } else if (!wasForeground && foreground) {
                wasForeground = true
                val visibleNow = latestLruEnabled.value &&
                    latestIsHostFocused.value &&
                    (latestFeedVisibility.value?.visible ?: true)
                if (visibleNow) {
                    pool.updateSlot(
                        id = slotKey,
                        input = WidgetWebViewSlotRegistration(
                            visible = true,
                            streaming = false,
                            sizeVisible = latestFeedVisibility.value?.sizeVisible,
                        ),
                        debounceHydrationMs = MOBILE_WIDGET_HYDRATION_DEBOUNCE_MS,
                    )
                }
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
        }
    }

    val slotActive = rememberWidgetWebViewSlot(
        id = slotKey,
        enabled = slotState.enabled,
        visible = slotState.visible,
        streaming = false,
        sizeVisible = slotState.sizeVisible,
        pool = pool,
    )

    LaunchedEffect(slotActive) {
        if (!slotActive) {
            phase = McpAppStateMachine.onDeactivated(phase)
        }
    }

    LaunchedEffect(presentedFullscreen, isHostFocused) {
        if (presentationController.checkReturnedFromFullscreen()) {
            presentedFullscreen = false
            heightDp = MCP_APP_INLINE_MAX_HEIGHT_DP
            documentKeyCounter += 1
            restoreNonce += 1
        }
    }

    LaunchedEffect(slotKey, pool, heightDp, phase) {
        val loaded = (phase as? McpAppBodyPhase.Active)?.loaded == true
        if (loaded || heightDp != MCP_APP_INLINE_MAX_HEIGHT_DP) {
            pool.setCachedHeight(slotKey, heightDp)
            McpAppInlineHeightCache.put(slotKey, heightDp)
        }
    }

    LaunchedEffect(environmentId, threadId, itemId, revision, restoreNonce) {
        val isRestore = restoreNonce != lastRestoreNonce
        lastRestoreNonce = restoreNonce
        if (!isRestore && lastDocument == null) {
            phase = McpAppBodyPhase.Resolving
        }
        when (val resolved = host.resolveMcpApp(environmentId, threadId, itemId, revision = revision)) {
            is HostCallResult.Success -> {
                val current = phase
                if (!isRestore && current is McpAppBodyPhase.Active && current.document == resolved.value) {
                    return@LaunchedEffect
                }
                if (!isRestore && lastDocument != null && lastDocument != resolved.value) {
                    heightDp = MCP_APP_INLINE_MAX_HEIGHT_DP
                    documentKeyCounter += 1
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

    val containerModifier = modifier
        .fillMaxWidth()
        .padding(bottom = MCP_APP_INLINE_BOTTOM_MARGIN_DP.dp)
        .height(heightDp.dp)

    if (presentedFullscreen) {
        val server = McpAppStateMachine.serverLabel(lastDocument?.server, defaultTitle)
        McpAppInlineBorderedBox(modifier = containerModifier) {
            McpAppCenteredStatusMessage(text = stringResource(R.string.mcp_app_open_fullscreen, server))
        }
    } else {
        when (val current = phase) {
            McpAppBodyPhase.Resolving -> {
                Box(modifier = containerModifier) {
                    McpAppLoadingOverlay()
                }
            }
            McpAppBodyPhase.Unavailable -> {
                McpAppInlineBorderedBox(modifier = containerModifier) {
                    McpAppCenteredStatusMessage(text = stringResource(R.string.mcp_app_unavailable))
                }
            }
            is McpAppBodyPhase.Closed -> {
                val server = McpAppStateMachine.serverLabel(current.server, defaultTitle)
                McpAppInlineBorderedBox(modifier = containerModifier) {
                    McpAppClosedBody(
                        server = server,
                        onRestore = {
                            heightDp = MCP_APP_INLINE_MAX_HEIGHT_DP
                            documentKeyCounter += 1
                            restoreNonce += 1
                        },
                    )
                }
            }
            is McpAppBodyPhase.NavigatedAway -> {
                val server = McpAppStateMachine.serverLabel(current.server, defaultTitle)
                Box(modifier = containerModifier) {
                    McpAppCenteredStatusMessage(
                        text = stringResource(R.string.mcp_app_navigated_away, server),
                    )
                }
            }
            is McpAppBodyPhase.Failed -> {
                val server = McpAppStateMachine.serverLabel(current.server, defaultTitle)
                Box(modifier = containerModifier) {
                    McpAppCenteredStatusMessage(
                        text = stringResource(R.string.mcp_app_unable_to_load, server),
                    )
                }
            }
            is McpAppBodyPhase.Active -> {
                BoxWithConstraints(modifier = containerModifier) {
                    val containerWidthDp = maxWidth.value.roundToInt()
                    if (slotActive && isActivityForeground) {
                        key(current.documentKey, current.generation, sessionEpoch) {
                            McpAppActiveSessionBody(
                                environmentId = environmentId,
                                threadId = threadId,
                                conversationThreadId = validatedConversationThreadId,
                                itemId = itemId,
                                document = current.document,
                                loaded = current.loaded,
                                surfaceMode = McpAppSurfaceMode.Inline(
                                    containerWidthDp = containerWidthDp,
                                    onInlineHeightChanged = { clampedDp -> heightDp = clampedDp },
                                    onEnterFullscreen = { onBeforeNavigate ->
                                        val entered = presentationController.tryEnterFullscreen(
                                            awaitingUser = latestAwaitingUser.value,
                                            userActivated = true,
                                            onBeforeNavigate = onBeforeNavigate,
                                        )
                                        if (entered) {
                                            presentedFullscreen = true
                                        }
                                        entered
                                    },
                                    onClosed = { phase = McpAppStateMachine.onClosed(phase) },
                                    releaseHandle = releaseHandle,
                                ),
                                host = host,
                                context = context,
                                mainHandler = mainHandler,
                                confirmController = confirmController,
                                isAwaitingUser = { latestAwaitingUser.value },
                                isFocused = { latestIsHostFocused.value },
                                onPageLoaded = { phase = McpAppStateMachine.onPageLoaded(phase) },
                                onLoadError = { phase = McpAppStateMachine.onLoadError(phase) },
                                onRenderProcessGone = {
                                    val next = McpAppStateMachine.onRenderProcessGone(phase)
                                    if (next is McpAppBodyPhase.Active) {
                                        heightDp = MCP_APP_INLINE_MAX_HEIGHT_DP
                                    }
                                    phase = next
                                },
                                onNavigatedAway = {
                                    phase = McpAppStateMachine.onNavigatedAway(phase)
                                },
                                onSessionFailed = {
                                    phase = McpAppStateMachine.onSessionFailed(current.document.server)
                                },
                            )
                        }
                    } else {
                        val server = McpAppStateMachine.serverLabel(current.document.server, defaultTitle)
                        McpAppRestorePlaceholder(
                            server = server,
                            onRestore = { pool.touchSlot(slotKey) },
                        )
                    }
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

@Composable
private fun McpAppInlineBorderedBox(
    modifier: Modifier,
    content: @Composable () -> Unit,
) {
    Box(
        modifier = modifier
            .clip(InlinePlaceholderShape)
            .border(GoatTokens.BorderWidth, GoatTheme.colors.border, InlinePlaceholderShape),
    ) {
        content()
    }
}
