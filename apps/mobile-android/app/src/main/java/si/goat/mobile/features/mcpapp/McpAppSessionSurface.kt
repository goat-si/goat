package si.goat.mobile.features.mcpapp

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import java.util.UUID
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.isActive
import si.goat.mobile.R
import si.goat.mobile.core.GoatRichContentHost
import si.goat.mobile.core.HostCallResult
import si.goat.mobile.core.McpAppBridge
import si.goat.mobile.core.McpAppDocument
import si.goat.mobile.core.McpAppSession
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Shared live MCP app WebView + host session surface used by both [McpAppFullscreenScreen] and
 * [ThreadMcpAppInline] (`features/threads/McpAppWebView.tsx`).
 */
@Composable
internal fun McpAppActiveSessionBody(
    environmentId: String,
    threadId: String,
    itemId: String,
    document: McpAppDocument,
    loaded: Boolean,
    displayMode: McpAppDisplayMode,
    host: GoatRichContentHost,
    context: Context,
    mainHandler: Handler,
    confirmController: McpAppConfirmController,
    isAwaitingUser: () -> Boolean,
    isFocused: () -> Boolean,
    onInlineHeightChanged: (Int) -> Unit = {},
    onEnterFullscreen: (onBeforeNavigate: () -> Unit) -> Boolean = { false },
    onExitFullscreen: () -> Unit = {},
    onClosed: () -> Unit = {},
    onPageLoaded: () -> Unit,
    onLoadError: () -> Unit,
    onRenderProcessGone: () -> Unit,
    onNavigatedAway: () -> Unit,
    onSessionFailed: () -> Unit,
) {
    val secret = remember { UUID.randomUUID().toString() }
    val webViewController = remember { McpAppWebViewController() }
    var session by remember { mutableStateOf<ManagedMcpAppSession?>(null) }

    val latestIsAwaitingUser = rememberUpdatedState(isAwaitingUser)
    val latestIsFocused = rememberUpdatedState(isFocused)
    val latestOnInlineHeightChanged = rememberUpdatedState(onInlineHeightChanged)
    val latestOnEnterFullscreen = rememberUpdatedState(onEnterFullscreen)
    val latestOnExitFullscreen = rememberUpdatedState(onExitFullscreen)
    val latestOnClosed = rememberUpdatedState(onClosed)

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
                mainHandler.post { latestOnExitFullscreen.value() }
            }
        }
    }

    LaunchedEffect(environmentId, threadId, itemId, bridge) {
        when (val opened = host.openMcpAppSession(environmentId, threadId, itemId, bridge)) {
            is HostCallResult.Success -> {
                if (isActive) {
                    session = ManagedMcpAppSession(opened.value)
                } else {
                    opened.value.close()
                }
            }
            is HostCallResult.Failure -> onSessionFailed()
        }
    }

    DisposableEffect(session) {
        val currentSession = session
        onDispose {
            confirmController.dismissAll()
            currentSession?.closeOnce()
        }
    }

    val protocolHandler = remember(session, displayMode, webViewController, confirmController) {
        session?.let { activeSession ->
            McpAppProtocolHandler(
                displayMode = displayMode,
                postToApp = { message -> webViewController.postToApp(message) },
                isAwaitingUser = { latestIsAwaitingUser.value() },
                isFocused = { latestIsFocused.value() },
                onInlineHeightChanged = { clampedDp -> latestOnInlineHeightChanged.value(clampedDp) },
                onEnterFullscreen = {
                    latestOnEnterFullscreen.value {
                        confirmController.dismissAll()
                        activeSession.closeOnce()
                    }
                },
                onExitFullscreen = {
                    confirmController.dismissAll()
                    activeSession.closeOnce()
                    latestOnExitFullscreen.value()
                },
                onRequestTeardown = {
                    confirmController.dismissAll()
                    activeSession.closeOnce()
                    if (displayMode == McpAppDisplayMode.FULLSCREEN) {
                        latestOnExitFullscreen.value()
                    } else {
                        latestOnClosed.value()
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
    return runCatching {
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url))
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        context.startActivity(intent)
        true
    }.getOrDefault(false)
}
