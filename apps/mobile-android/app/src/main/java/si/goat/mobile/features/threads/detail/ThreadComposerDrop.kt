package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.CoroutineStart
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import si.goat.mobile.features.adaptive.LocalAdaptiveWorkspace

/** Takes what was dropped on the thread's pane of a tablet. It waits until the thread can take attachments. */
@Composable
internal fun ThreadComposerDropEffect(isReady: Boolean, scope: CoroutineScope, paste: ThreadComposerPasteController, maxFileBytes: suspend () -> Long?) {
    val channel = LocalAdaptiveWorkspace.current?.dragDropHandoff ?: return
    val pending = channel.pendingDrop
    LaunchedEffect(channel, pending, isReady) {
        if (pending == null || !isReady) return@LaunchedEffect
        val drop = channel.consumeDropWithRelease() ?: return@LaunchedEffect
        // Taking the drop ends this effect, so the copying runs outside of it.
        scope.launch(start = CoroutineStart.UNDISPATCHED) {
            try {
                paste.attachDropped(drop, maxFileBytes())
            } finally {
                drop.release()
            }
        }.invokeOnCompletion { drop.release() }
    }
}
