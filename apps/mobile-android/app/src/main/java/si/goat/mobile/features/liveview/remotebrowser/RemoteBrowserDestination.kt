package si.goat.mobile.features.liveview.remotebrowser

import androidx.compose.runtime.Composable
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.viewmodel.compose.viewModel

/**
 * A host connection that carries a thread's browser: control, input, address and Stop calls through [client], and
 * frames, tabs, control state and capabilities pushed into the view model by [connect]. The workspace registers
 * `ThreadBrowserPreview` only when it has one; the Android core client carries no live-view transport yet.
 */
interface RemoteBrowserSource {
    val client: RemoteBrowserClient

    /** Starts feeding [viewModel] for [threadId]; closing the handle stops the feed. */
    fun connect(threadId: String, viewModel: RemoteBrowserViewModel): AutoCloseable
}

/**
 * RN `ThreadBrowserPreview` (`BrowserPreviewRouteScreen.tsx`). The view model lives in the stack entry's store, so
 * popping the route clears it and releases any held lease through the control queue.
 */
@Composable
fun RemoteBrowserDestination(
    threadId: String,
    source: RemoteBrowserSource,
    tabId: String? = null,
    surface: RemoteBrowserSurface = RemoteBrowserSurface.BROWSER,
    onBack: () -> Unit,
) {
    // RN BrowserPreviewRouteScreen.tsx:180-185: desktop live view carries no browser tab target.
    val initialTabId = if (surface == RemoteBrowserSurface.BROWSER) tabId?.ifEmpty { null } else null
    val viewModel: RemoteBrowserViewModel = viewModel(
        key = "remote-browser:$threadId:${surface.name}:${initialTabId.orEmpty()}",
    ) {
        RemoteBrowserViewModel(
            client = source.client,
            initialControl = RemoteBrowserControlState(
                threadId = threadId,
                surface = surface,
                tabId = initialTabId,
            ),
        )
    }
    // Frames arrive only while the app is on screen: in the background they would cost the machine and the phone work
    // nobody sees. Coming back connects again, and the last frame stays until a new one arrives.
    LifecycleStartEffect(source, threadId, viewModel) {
        val feed = source.connect(threadId, viewModel)
        onStopOrDispose { feed.close() }
    }
    RemoteBrowserScreen(viewModel = viewModel, onBack = onBack)
}
