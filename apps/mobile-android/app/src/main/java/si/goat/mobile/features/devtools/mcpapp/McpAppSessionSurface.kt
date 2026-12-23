package si.goat.mobile.features.devtools.mcpapp

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.isActive
import si.goat.mobile.R
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.McpAppBridge
import si.goat.mobile.core.media.McpAppDocument
import si.goat.mobile.core.media.McpAppHostContext
import si.goat.mobile.core.media.McpAppSession
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.markdown.isWebLinkNeverFromAMessage

private val RestorePlaceholderShape = RoundedCornerShape(12.dp)

/** Allows [ThreadMcpAppInline] to release the active session and WebView synchronously on `ON_STOP`. */
internal class McpAppReleaseHandle {
    private var action: (() -> Unit)? = null

    fun bind(onRelease: () -> Unit) {
        action = onRelease
    }

    fun clear() {
        action = null
    }

    fun releaseNow() {
        action?.invoke()
    }
}

/**
 * Mode-specific surface contract for [McpAppActiveSessionBody]. Every callback is required for its
 * surface mode with no empty defaults.
 */
internal sealed interface McpAppSurfaceMode {
    val displayMode: McpAppDisplayMode
    val containerWidthDp: Int

    data class Inline(
        override val containerWidthDp: Int,
        val onInlineHeightChanged: (Int) -> Unit,
        val onEnterFullscreen: (onBeforeNavigate: () -> Unit) -> Boolean,
        val onClosed: () -> Unit,
        val releaseHandle: McpAppReleaseHandle,
    ) : McpAppSurfaceMode {
        override val displayMode: McpAppDisplayMode = McpAppDisplayMode.INLINE
    }

    data class Fullscreen(
        override val containerWidthDp: Int,
        val containerHeightDp: Int,
        val onExitFullscreen: () -> Unit,
    ) : McpAppSurfaceMode {
        override val displayMode: McpAppDisplayMode = McpAppDisplayMode.FULLSCREEN
    }
}

/**
 * Shared live MCP app WebView + host session surface used by both [McpAppFullscreenScreen] and
 * [ThreadMcpAppInline] (`features/threads/McpAppWebView.tsx`).
 */
@Composable
internal fun McpAppActiveSessionBody(
    environmentId: String,
    threadId: String,
    conversationThreadId: String,
    itemId: String,
    document: McpAppDocument,
    loaded: Boolean,
    surfaceMode: McpAppSurfaceMode,
    host: GoatRichContentHost,
    context: Context,
    mainHandler: Handler,
    confirmController: McpAppConfirmController,
    isAwaitingUser: () -> Boolean,
    isFocused: () -> Boolean,
    onPageLoaded: () -> Unit,
    onLoadError: () -> Unit,
    onRenderProcessGone: () -> Unit,
    onNavigatedAway: () -> Unit,
    onSessionFailed: () -> Unit,
) {
    val secret = remember { UUID.randomUUID().toString() }
    val webViewController = remember { McpAppWebViewController() }
    var session by remember { mutableStateOf<ManagedMcpAppSession?>(null) }

    val colors = GoatTheme.colors
    val fontScale = LocalDensity.current.fontScale
    val latestColors = rememberUpdatedState(colors)
    val latestFontScale = rememberUpdatedState(fontScale)
    val latestSurfaceMode = rememberUpdatedState(surfaceMode)
    val latestIsAwaitingUser = rememberUpdatedState(isAwaitingUser)
    val latestIsFocused = rememberUpdatedState(isFocused)

    val bridge = remember(context, confirmController, webViewController, mainHandler) {
        object : McpAppBridge {
            override fun postToApp(message: String) {
                webViewController.postToApp(message)
            }

            override suspend fun confirm(title: String, message: String, action: String): Boolean =
                confirmController.confirm(title, message, action)

            override fun openLink(url: String): Boolean = openExternalHttpLink(context, url)

            override fun shareFile(name: String, mimeType: String, bytes: ByteArray): Boolean {
                if (bytes.size > MCP_APP_MAX_DOWNLOAD_BYTES) return false
                return RichContentSharing.shareBytes(context, name, mimeType, bytes)
            }

            override fun exitFullscreen() {
                val fullscreenMode = latestSurfaceMode.value as? McpAppSurfaceMode.Fullscreen ?: return
                mainHandler.post { fullscreenMode.onExitFullscreen() }
            }

            override fun hostContext(): McpAppHostContext {
                val currentMode = latestSurfaceMode.value
                val heightDp = (currentMode as? McpAppSurfaceMode.Fullscreen)?.containerHeightDp
                return buildMcpAppHostContext(
                    displayMode = currentMode.displayMode.toHostDisplayMode(),
                    containerWidthDp = currentMode.containerWidthDp,
                    containerHeightDp = heightDp,
                    colors = latestColors.value,
                    fontScale = latestFontScale.value,
                )
            }
        }
    }

    LaunchedEffect(environmentId, threadId, conversationThreadId, itemId, bridge) {
        when (
            val opened = host.openMcpAppSession(
                environmentId = environmentId,
                threadId = threadId,
                conversationThreadId = conversationThreadId,
                itemId = itemId,
                bridge = bridge,
            )
        ) {
            is HostCallResult.Success -> {
                if (isActive) {
                    session = ManagedMcpAppSession(opened.value)
                } else {
                    opened.value.close()
                }
            }
            is HostCallResult.Failure -> {
                if (isActive) {
                    onSessionFailed()
                }
            }
        }
    }

    val currentSession = session
    DisposableEffect(currentSession) {
        onDispose {
            confirmController.dismissAll()
            currentSession?.closeOnce()
        }
    }

    val releaseHandle = (surfaceMode as? McpAppSurfaceMode.Inline)?.releaseHandle
    DisposableEffect(releaseHandle, currentSession, webViewController, confirmController) {
        if (releaseHandle != null) {
            releaseHandle.bind {
                confirmController.dismissAll()
                session?.closeOnce()
                webViewController.release()
            }
        }
        onDispose {
            releaseHandle?.clear()
        }
    }

    val displayMode = surfaceMode.displayMode
    val protocolHandler = remember(session, displayMode, webViewController, confirmController) {
        session?.let { activeSession ->
            McpAppProtocolHandler(
                displayMode = displayMode,
                postToApp = { message -> webViewController.postToApp(message) },
                isAwaitingUser = { latestIsAwaitingUser.value() },
                isFocused = { latestIsFocused.value() },
                onInlineHeightChanged = if (displayMode == McpAppDisplayMode.INLINE) {
                    { clampedDp ->
                        (latestSurfaceMode.value as? McpAppSurfaceMode.Inline)
                            ?.onInlineHeightChanged
                            ?.invoke(clampedDp)
                    }
                } else {
                    null
                },
                onEnterFullscreen = if (displayMode == McpAppDisplayMode.INLINE) {
                    {
                        val inline = latestSurfaceMode.value as? McpAppSurfaceMode.Inline
                        inline?.onEnterFullscreen?.invoke {
                            confirmController.dismissAll()
                            activeSession.closeOnce()
                        } == true
                    }
                } else {
                    null
                },
                onExitFullscreen = if (displayMode == McpAppDisplayMode.FULLSCREEN) {
                    {
                        confirmController.dismissAll()
                        activeSession.closeOnce()
                        (latestSurfaceMode.value as? McpAppSurfaceMode.Fullscreen)
                            ?.onExitFullscreen
                            ?.invoke()
                    }
                } else {
                    null
                },
                onRequestTeardown = {
                    confirmController.dismissAll()
                    activeSession.closeOnce()
                    when (val current = latestSurfaceMode.value) {
                        is McpAppSurfaceMode.Fullscreen -> current.onExitFullscreen()
                        is McpAppSurfaceMode.Inline -> current.onClosed()
                    }
                },
                forwardToSession = { messageJson, userActivated ->
                    activeSession.session.receive(messageJson, userActivated)
                },
            )
        }
    }

    Box(modifier = Modifier.fillMaxSize()) {
        val activeSession = session
        val activeProtocol = protocolHandler
        if (activeSession != null && activeProtocol != null) {
            McpAppWebViewHost(
                document = document,
                secret = secret,
                frameDomains = document.frameDomains,
                controller = webViewController,
                onRelayEvent = { event ->
                    when (event) {
                        McpAppRelayEvent.NavigatedAway -> {
                            confirmController.dismissAll()
                            activeSession.closeOnce()
                            onNavigatedAway()
                        }
                        is McpAppRelayEvent.FrameMessage -> {
                            webViewController.markPageReady()
                            activeProtocol.handleFrameMessage(event.messageJson, event.userActivated)
                        }
                    }
                },
                onPageLoaded = onPageLoaded,
                onLoadError = {
                    confirmController.dismissAll()
                    activeSession.closeOnce()
                    onLoadError()
                },
                onRenderProcessGone = {
                    confirmController.dismissAll()
                    activeSession.closeOnce()
                    onRenderProcessGone()
                },
            )
        }
        if (activeSession == null || !loaded) {
            McpAppLoadingOverlay()
        }
    }
}

internal class ManagedMcpAppSession(
    val session: McpAppSession,
) {
    private val closed = AtomicBoolean(false)

    fun closeOnce() {
        if (closed.compareAndSet(false, true)) {
            session.close()
        }
    }
}

@Composable
internal fun McpAppLoadingOverlay() {
    Box(
        modifier = Modifier.fillMaxSize(),
        contentAlignment = Alignment.Center,
    ) {
        CircularProgressIndicator(
            color = GoatTheme.colors.foreground,
            strokeWidth = 2.dp,
            modifier = Modifier.size(28.dp),
        )
    }
}

@Composable
internal fun McpAppCenteredStatusMessage(text: String) {
    Box(
        modifier = Modifier
            .fillMaxSize()
            .padding(24.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.bodyMedium,
            color = GoatTheme.colors.foregroundMuted,
            textAlign = TextAlign.Center,
        )
    }
}

/**
 * Restore placeholder shown for an inactive/evicted inline MCP app slot (`McpAppWebView.tsx:718-730`).
 */
@Composable
internal fun McpAppRestorePlaceholder(
    server: String,
    onRestore: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val restoreDescription = stringResource(R.string.mcp_app_restore_a11y, server)
    Column(
        modifier = modifier
            .fillMaxSize()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .clip(RestorePlaceholderShape)
            .background(colors.card)
            .border(GoatTokens.BorderWidth, colors.border, RestorePlaceholderShape)
            .semantics(mergeDescendants = true) {
                role = Role.Button
                contentDescription = restoreDescription
            }
            .clickable(onClick = onRestore)
            .padding(horizontal = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
    ) {
        Text(
            text = server,
            style = MaterialTheme.typography.labelLarge,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
        Text(
            text = stringResource(R.string.mcp_app_restore_hint),
            style = MaterialTheme.typography.bodySmall,
            color = colors.foregroundMuted,
        )
    }
}

@Composable
internal fun McpAppClosedBody(
    server: String,
    onRestore: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
    ) {
        Text(
            text = stringResource(R.string.mcp_app_closed, server),
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
            textAlign = TextAlign.Center,
        )
        Button(
            onClick = onRestore,
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            colors = ButtonDefaults.buttonColors(
                containerColor = colors.secondarySurface,
                contentColor = colors.onSecondarySurface,
            ),
            elevation = ButtonDefaults.buttonElevation(
                defaultElevation = 0.dp,
                pressedElevation = 0.dp,
            ),
            modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
        ) {
            Text(
                text = stringResource(R.string.mcp_app_show_app),
                style = MaterialTheme.typography.labelLarge,
                color = colors.onSecondarySurface,
            )
        }
    }
}

@Composable
internal fun McpAppConfirmDialog(
    prompt: McpAppConfirmPrompt,
    onApprove: () -> Unit,
    onDecline: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDecline,
        containerColor = colors.card,
        titleContentColor = colors.foreground,
        textContentColor = colors.foregroundMuted,
        title = {
            Text(
                text = prompt.title,
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
        },
        text = {
            Text(
                text = prompt.message,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
                modifier = Modifier.verticalScroll(rememberScrollState()),
            )
        },
        confirmButton = {
            TextButton(
                onClick = onApprove,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = prompt.action,
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                )
            }
        },
        dismissButton = {
            TextButton(
                onClick = onDecline,
                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
            ) {
                Text(
                    text = prompt.cancelLabel,
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foregroundMuted,
                )
            }
        },
    )
}

internal fun openExternalHttpLink(context: Context, url: String): Boolean {
    if (!isAllowedMcpAppExternalUrl(url)) return false
    // Android would hand a pairing or approval page of our own site back to this app.
    if (isWebLinkNeverFromAMessage(url)) return false
    return runCatching {
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        context.startActivity(intent)
        true
    }.getOrDefault(false)
}
