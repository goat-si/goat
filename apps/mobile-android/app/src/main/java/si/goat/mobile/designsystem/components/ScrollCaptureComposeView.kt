package si.goat.mobile.designsystem.components

import android.content.Context
import android.graphics.Point
import android.graphics.Rect
import android.os.Build
import android.os.CancellationSignal
import android.view.ScrollCaptureCallback
import android.view.ScrollCaptureSession
import android.view.ScrollCaptureTarget
import androidx.annotation.RequiresApi
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.toAndroidRect
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.AbstractComposeView
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.roundToIntRect
import java.util.function.Consumer

/** A second request can replace a removed request at exactly the same coordinates. */
@Composable
internal fun Modifier.endCaptureOnRemoval(identity: Any): Modifier {
    if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return this
    val owner = LocalView.current.parent as? ScrollCaptureComposeView ?: return this
    val region = remember(owner, identity) { Rect() }
    DisposableEffect(owner, identity) {
        owner.contentAdded(region)
        onDispose { owner.contentRemoved(region) }
    }
    return onGloballyPositioned { region.set(it.boundsInWindow().roundToIntRect().toAndroidRect()) }
}

/** Compose 1.7 keeps the node it found at search time. It can be gone by the time a person starts a long screenshot. */
@RequiresApi(31)
internal class ScrollCaptureComposeView(
    context: Context,
    content: @Composable () -> Unit,
) : AbstractComposeView(context) {
    var content by mutableStateOf(content)
    @Composable override fun Content() = content()

    private val regions = mutableListOf<Rect>()
    private var running: SessionTarget? = null

    fun contentAdded(region: Rect) {
        regions.add(region)
    }

    fun contentRemoved(region: Rect) {
        regions.removeAll { it === region }
        val capture = running ?: return
        if (capture.region === region) capture.onScrollCaptureEnd {}
    }

    override fun dispatchScrollCaptureSearch(localVisibleRect: Rect, windowOffset: Point, targets: Consumer<ScrollCaptureTarget>) {
        super.dispatchScrollCaptureSearch(localVisibleRect, windowOffset) { found ->
            val view = found.containingView
            // Leave embedded Android views and their callbacks alone.
            if (view.parent !== this || found.scrollBounds == null) targets.accept(found)
            else targets.accept(ScrollCaptureTarget(view, found.localVisibleRect, found.positionInWindow, SessionTarget(found)).apply {
                scrollBounds = found.scrollBounds
            })
        }
    }

    private inner class SessionTarget(private val found: ScrollCaptureTarget) : ScrollCaptureCallback by found.callback {
        var region: Rect? = null
            private set
        private var active: ScrollCaptureCallback? = null
        private var cancelTile: (() -> Unit)? = null

        private fun currentTarget(session: ScrollCaptureSession): ScrollCaptureCallback? {
            val view = found.containingView
            if (!view.isShown) return null
            var result: ScrollCaptureCallback? = null
            view.onScrollCaptureSearch(Rect(found.localVisibleRect), Point(found.positionInWindow)) { current ->
                if (current.scrollBounds == session.scrollBounds) result = current.callback
            }
            return result
        }

        override fun onScrollCaptureStart(session: ScrollCaptureSession, signal: CancellationSignal, onReady: Runnable) {
            active = if (signal.isCanceled) null else currentTarget(session)
            if (active != null) {
                region = regions.lastOrNull { it == session.scrollBounds }
                running = this
            }
            active?.onScrollCaptureStart(session, signal, onReady) ?: onReady.run()
        }

        override fun onScrollCaptureImageRequest(
            session: ScrollCaptureSession,
            signal: CancellationSignal,
            captureArea: Rect,
            onComplete: Consumer<Rect>,
        ) {
            val capture = active ?: return onComplete.accept(Rect())
            // A new search may prefer a nested log that just scrolled into view. Keep the original
            // container while it is mounted and still covers the requested scroll bounds.
            val valid = region?.let { it == session.scrollBounds } ?: (currentTarget(session) != null)
            if (!found.containingView.isShown || !valid) return onScrollCaptureEnd { onComplete.accept(Rect()) }
            // Compose waits a frame after scrolling. The request can disappear during that frame.
            val draw = CancellationSignal()
            signal.setOnCancelListener { draw.cancel() }
            cancelTile = {
                draw.cancel()
                if (!signal.isCanceled) onComplete.accept(Rect())
            }
            capture.onScrollCaptureImageRequest(session, draw, captureArea) {
                cancelTile = null
                onComplete.accept(it)
            }
        }

        override fun onScrollCaptureEnd(onReady: Runnable) {
            val capture = active
            active = null
            region = null
            if (running === this) running = null
            val cancel = cancelTile
            cancelTile = null
            cancel?.invoke()
            capture?.onScrollCaptureEnd(onReady) ?: onReady.run()
        }
    }
}
