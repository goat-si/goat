package si.goat.mobile.features.remotebrowser

import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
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
    onBack: () -> Unit,
) {
    val viewModel: RemoteBrowserViewModel = viewModel(key = "remote-browser:$threadId") {
        RemoteBrowserViewModel(
            client = source.client,
            initialControl = RemoteBrowserControlState(threadId = threadId, surface = RemoteBrowserSurface.BROWSER),
        )
    }
    DisposableEffect(source, threadId, viewModel) {
        val feed = source.connect(threadId, viewModel)
        onDispose { feed.close() }
    }
    RemoteBrowserScreen(viewModel = viewModel, onBack = onBack)
}
