package si.goat.mobile.features.voice

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.graphics.PixelFormat
import android.os.Build
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewTreeObserver
import android.view.WindowManager
import android.view.inspector.WindowInspector
import android.widget.FrameLayout
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCompositionContext
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.LocalView
import androidx.lifecycle.findViewTreeLifecycleOwner
import androidx.lifecycle.findViewTreeViewModelStoreOwner
import androidx.lifecycle.setViewTreeLifecycleOwner
import androidx.lifecycle.setViewTreeViewModelStoreOwner
import androidx.savedstate.findViewTreeSavedStateRegistryOwner
import androidx.savedstate.setViewTreeSavedStateRegistryOwner
import java.util.WeakHashMap
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * The sheets and dialogs that cover the activity. Each one is a window of its own, so nothing the activity draws shows
 * above it, and an open microphone would lose its controls. [VoicePillWindow] draws them in a window on top instead.
 *
 * Window focus moves whenever a sheet or dialog opens or closes, so the windows are looked up then and never polled.
 * Before Android 10 an app cannot list its windows. There, an activity without the focus counts as covered, and a dialog
 * opened on top of a sheet can still hide the pill.
 */
@Stable
internal class CoveringWindows(private val activityRoot: View) {
    var covered by mutableStateOf(false)
        private set

    /** Grows each time another window opens after [start]. The window added last is on top. Stays 0 before Android 10. */
    var generation by mutableIntStateOf(0)
        private set

    private val own = WeakHashMap<View, Boolean>()
    private val watched = LinkedHashMap<View, Watch>()

    /** The call's own card, which the pill of the same call must not go above. */
    fun exclude(root: View) {
        own[root] = true
    }

    fun start() {
        watch(activityRoot)
        scan(counts = false)
    }

    fun stop() {
        watched.values.toList().forEach(Watch::remove)
        watched.clear()
    }

    private fun scan(counts: Boolean = true) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            // The notification shade and the permission prompt take the focus too, so this never counts as a new window.
            covered = !activityRoot.hasWindowFocus()
            return
        }
        val covering = coveringRoots()
        val opened = covering.filter { it !in watched }
        watched.keys.filter { it !== activityRoot && it !in covering }.forEach { watched.remove(it)?.remove() }
        opened.forEach(::watch)
        covered = covering.isNotEmpty()
        if (opened.isNotEmpty() && counts) generation++
    }

    @androidx.annotation.RequiresApi(Build.VERSION_CODES.Q)
    private fun coveringRoots(): List<View> {
        val activityToken = (activityRoot.layoutParams as? WindowManager.LayoutParams)?.token
        return WindowInspector.getGlobalWindowViews().filter { root ->
            val params = root.layoutParams as? WindowManager.LayoutParams
            root !== activityRoot && root !in own && root !is PillWindowView && root.isAttachedToWindow && root.visibility == View.VISIBLE &&
                params != null &&
                // Menus and tooltips are panels of the window they open from. Sheets and dialogs are application windows.
                params.type in WindowManager.LayoutParams.TYPE_APPLICATION..WindowManager.LayoutParams.LAST_APPLICATION_WINDOW &&
                (activityToken == null || params.token == null || params.token == activityToken)
        }
    }

    private fun watch(root: View) {
        watched[root] = Watch(root)
    }

    private inner class Watch(private val root: View) :
        ViewTreeObserver.OnWindowFocusChangeListener,
        View.OnAttachStateChangeListener {
        init {
            root.viewTreeObserver.addOnWindowFocusChangeListener(this)
            root.addOnAttachStateChangeListener(this)
        }

        override fun onWindowFocusChanged(hasFocus: Boolean) = scan()

        override fun onViewAttachedToWindow(view: View) = Unit

        override fun onViewDetachedFromWindow(view: View) {
            // The window leaves the list after this call returns.
            if (view !== activityRoot) activityRoot.post { if (activityRoot in watched) scan() }
        }

        fun remove() {
            root.viewTreeObserver.takeIf { it.isAlive }?.removeOnWindowFocusChangeListener(this)
            root.removeOnAttachStateChangeListener(this)
        }
    }
}

/** Follows the windows above this activity while [active], which is while voice has something to show. */
@Composable
internal fun rememberCoveringWindows(active: Boolean): CoveringWindows? {
    if (!active) return null
    val root = LocalView.current.rootView
    val windows = remember(root) { CoveringWindows(root) }
    DisposableEffect(windows) {
        windows.start()
        onDispose(windows::stop)
    }
    return windows
}

/** Where a [VoicePillWindow] rests, in pixels inside the system bars. */
internal data class VoicePillPlacement(val gravity: Int, val y: Int = 0)

/**
 * Draws [content] in a small window above every sheet and dialog of the activity. It is only as large as the pill and
 * never takes the focus, so the sheet below keeps its touches, its keyboard and Back. [onDrag] gets vertical finger
 * movement on the screen, because the window moves along with the finger.
 */
@Composable
internal fun VoicePillWindow(
    windows: CoveringWindows,
    placement: VoicePillPlacement,
    title: String,
    onDrag: ((Float) -> Unit)? = null,
    onDragEnd: () -> Unit = {},
    content: @Composable () -> Unit,
) {
    val owner = LocalView.current
    val parent = rememberCompositionContext()
    val currentContent by rememberUpdatedState(content)
    val currentDrag by rememberUpdatedState(onDrag)
    val currentDragEnd by rememberUpdatedState(onDragEnd)
    val holder = remember { arrayOfNulls<PillWindowView>(1) }
    // Android puts a new window above the ones already there, so each new sheet needs the pill to be added again.
    DisposableEffect(owner, windows.generation) {
        val view = PillWindowView(owner.context, { currentDrag }, { currentDragEnd() })
        view.setViewTreeLifecycleOwner(owner.findViewTreeLifecycleOwner())
        view.setViewTreeViewModelStoreOwner(owner.findViewTreeViewModelStoreOwner())
        view.setViewTreeSavedStateRegistryOwner(owner.findViewTreeSavedStateRegistryOwner())
        val compose = ComposeView(owner.context).apply {
            setParentCompositionContext(parent)
            setContent { currentContent() }
        }
        view.addView(compose)
        // Android refuses a window while the activity is closing. The controls come back with the next window.
        val manager = owner.context.findActivity()?.takeUnless { it.isFinishing || it.isDestroyed }?.windowManager
        val isShown = manager != null && runCatching { manager.addView(view, pillWindowParams(placement, title)) }.isSuccess
        if (isShown) holder[0] = view
        onDispose {
            holder[0] = null
            compose.disposeComposition()
            // Android takes the window away with the activity, and then no longer knows it.
            if (isShown) runCatching { manager?.removeViewImmediate(view) }
        }
    }
    SideEffect {
        val view = holder[0] ?: return@SideEffect
        val params = view.layoutParams as WindowManager.LayoutParams
        if (params.gravity != placement.gravity || params.y != placement.y) {
            params.gravity = placement.gravity
            params.y = placement.y
            runCatching { owner.context.findActivity()?.windowManager?.updateViewLayout(view, params) }
        }
    }
}

private fun pillWindowParams(placement: VoicePillPlacement, title: String) = WindowManager.LayoutParams(
    WindowManager.LayoutParams.WRAP_CONTENT,
    WindowManager.LayoutParams.WRAP_CONTENT,
    WindowManager.LayoutParams.TYPE_APPLICATION,
    WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,
    PixelFormat.TRANSLUCENT,
).apply {
    gravity = placement.gravity
    y = placement.y
    softInputMode = WindowManager.LayoutParams.SOFT_INPUT_ADJUST_NOTHING
    this.title = title
}

/** Taps go to the pill. A vertical drag moves the window, measured on the screen since the window follows the finger. */
private class PillWindowView(
    context: Context,
    private val drag: () -> ((Float) -> Unit)?,
    private val dragEnd: () -> Unit,
) : FrameLayout(context) {
    private val slop = ViewConfiguration.get(context).scaledTouchSlop
    private var lastY = 0f
    private var dragging = false

    override fun onInterceptTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                lastY = event.rawY
                dragging = false
            }
            MotionEvent.ACTION_MOVE -> if (!dragging && drag() != null && abs(event.rawY - lastY) > slop) {
                lastY = event.rawY
                dragging = true
            }
        }
        return dragging
    }

    @Suppress("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (!dragging) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_MOVE -> {
                drag()?.invoke(event.rawY - lastY)
                lastY = event.rawY
            }
            MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                dragging = false
                dragEnd()
            }
        }
        return true
    }
}

/** The dictation pill above a sheet rests at mid-height on the trailing edge, clear of the sheet's buttons and keyboard. */
internal val EdgePillAboveSheet = VoicePillPlacement(Gravity.END or Gravity.CENTER_VERTICAL)

/** The call pill above a sheet rests where it does in the activity. */
internal fun callPillAboveSheet(y: Float) = VoicePillPlacement(Gravity.TOP or Gravity.CENTER_HORIZONTAL, y.roundToInt())

internal tailrec fun Context.findActivity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.findActivity()
    else -> null
}
