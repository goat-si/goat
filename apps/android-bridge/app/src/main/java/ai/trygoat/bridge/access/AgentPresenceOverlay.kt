package ai.trygoat.bridge.access

import android.accessibilityservice.AccessibilityService
import android.animation.ValueAnimator
import android.content.Context
import android.graphics.Color
import android.graphics.PixelFormat
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.os.SystemClock
import android.util.TypedValue
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.widget.LinearLayout
import android.widget.TextView
import ai.trygoat.bridge.R
import ai.trygoat.bridge.control.BridgeControlState
import ai.trygoat.bridge.control.Origin
import ai.trygoat.bridge.control.PausedBy
import ai.trygoat.bridge.rpc.BridgeException
import ai.trygoat.bridge.rpc.ErrorCode
import ai.trygoat.bridge.rpc.PresencePort
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Shows on every screen that a computer is connected, and lets the person stop it. The windows belong to the accessibility
 * service, so the app does not need the permission to draw over other apps. All state is used on the main thread.
 */
class AgentPresenceOverlay(
    private val service: AccessibilityService,
    private val control: BridgeControlState,
    private val scope: CoroutineScope,
    covered: Boolean = false,
    private val onCovered: (Boolean) -> Unit = {},
    held: Boolean = false,
    private val onHeld: (Boolean) -> Unit = {},
    private val screenSize: () -> ScreenSize,
) : PresencePort {
    private val windows = service.getSystemService(Context.WINDOW_SERVICE) as WindowManager
    private val density = service.resources.displayMetrics.density
    private val glow = EdgeGlowView(service)
    private val cover = View(service).apply { setBackgroundColor(Color.BLACK) }
    private val status = label(R.color.overlay_line)
    private val show = button()
    private val pause = button()
    private val revoke = button()
    private val pill = LinearLayout(service).apply {
        orientation = LinearLayout.HORIZONTAL
        gravity = Gravity.CENTER_VERTICAL
        background = GradientDrawable().apply {
            cornerRadius = dp(PILL_HEIGHT_DP) / 2f
            setColor(service.getColor(R.color.overlay_ink))
            setStroke(dp(1).coerceAtLeast(1), service.getColor(R.color.overlay_border))
        }
        setPadding(dp(18), 0, dp(6), 0)
        addView(status)
        addView(show)
        addView(pause)
        addView(revoke)
    }
    private val pillParams = params(WindowManager.LayoutParams.WRAP_CONTENT, dp(PILL_HEIGHT_DP), touchable = true)
    private var attached = false
    private var coverWanted = covered && COVER_SUPPORTED

    /** The cover of a return to the home screen, beside the one the person may want. Works on every version: nothing is touched below it. */
    private var held = held
    private val coverNeeded: Boolean get() = coverWanted || held

    @Volatile
    private var coverAttached = false
    private var connected = false
    private var suppressed = false
    private var ownScreenVisible = false
    private var glowUntil: Job? = null
    private var edge = PillEdge.TOP
    private val listener = BridgeControlState.Listener { before, after, origin ->
        val personPaused = origin == Origin.PERSON && after.pausedBy == PausedBy.PERSON && before.pausedBy != PausedBy.PERSON
        scope.launch(Dispatchers.Main.immediate) { if (personPaused) setCovered(false) else render() }
    }

    override val isScreenCovered: Boolean get() = coverAttached

    init {
        show.setText(R.string.show_screen)
        show.setOnClickListener { setCovered(false) }
        pause.setOnClickListener {
            if (control.snapshot().paused) control.resume(Origin.PERSON) else control.pause(Origin.PERSON)
        }
        revoke.setText(R.string.revoke_all)
        revoke.setOnClickListener { control.revoke(Origin.PERSON) }
        pill.setOnTouchListener { _, event ->
            // Android tells this window about every touch elsewhere, without saying where it was.
            if (event.actionMasked == MotionEvent.ACTION_OUTSIDE || event.actionMasked == MotionEvent.ACTION_DOWN) {
                val ageMs = SystemClock.uptimeMillis() - event.eventTime
                control.use.personTouched(SystemClock.elapsedRealtime() - ageMs)
            }
            false
        }
        control.addListener(listener)
        // After a restart of the service the cover is back before the host can do anything here.
        if (coverNeeded) render()
    }

    /**
     * Turns the display black for people nearby. Only the person calls this. A lost connection, a revoke or this app in front leave
     * the cover where it is, because each of them could show the screen without the person knowing. Lifting it also lifts the cover of a
     * return to the home screen, and ends that return.
     */
    fun setCovered(value: Boolean) {
        val wanted = value && COVER_SUPPORTED
        if (wanted != coverWanted) {
            coverWanted = wanted
            onCovered(wanted)
        }
        if (!value) {
            control.use.cancelReturn()
            setHeld(false)
        }
        render()
    }

    private fun setHeld(value: Boolean) {
        if (held == value) return
        held = value
        onHeld(value)
    }

    fun setConnected(value: Boolean) {
        connected = value
        render()
    }

    override suspend fun holdCover(held: Boolean) = withContext(Dispatchers.Main.immediate) {
        setHeld(held)
        render()
        !held || withTimeoutOrNull(FRAME_TIMEOUT_MS) { nextFrame(cover).await() } != null
    }

    /** The app has its own Pause and Revoke all buttons, and a host cannot use its screens. The bar would only cover them. */
    fun setOwnScreenVisible(value: Boolean) {
        ownScreenVisible = value
        if (value) control.use.personActs()
        render()
    }

    fun showActivity() {
        glowUntil?.cancel()
        glow.glowing = true
        glowUntil = scope.launch(Dispatchers.Main) {
            delay(GLOW_MS)
            glow.glowing = false
            glow.cursor = null
        }
    }

    fun detach() {
        control.removeListener(listener)
        glowUntil?.cancel()
        connected = false
        // The windows end with the service. The choice stays, for the next start of it.
        coverWanted = false
        held = false
        render()
    }

    private fun render() {
        val state = control.snapshot()
        val wanted = coverNeeded || (connected && !state.revoked && !ownScreenVisible)
        // Windows of one kind lie in the order they were added, so the bar goes on again above a new cover.
        if (attached && coverNeeded != coverAttached) removeWindows()
        if (wanted && !attached) {
            if (coverNeeded) {
                windows.addView(cover, coverParams())
                coverAttached = true
            }
            windows.addView(glow, params(WindowManager.LayoutParams.MATCH_PARENT, WindowManager.LayoutParams.MATCH_PARENT, false))
            windows.addView(pill, pillParams.apply { place(this) })
            attached = true
        } else if (!wanted && attached) {
            removeWindows()
        }
        if (state.paused) {
            glow.glowing = false
            glow.cursor = null
        }
        status.setText(if (state.paused) R.string.pill_paused else R.string.pill_connected)
        status.visibility = if (coverAttached) View.GONE else View.VISIBLE
        show.visibility = if (coverAttached) View.VISIBLE else View.GONE
        pause.setText(if (state.paused) R.string.resume else R.string.pause)
        pause.visibility = if (state.revoked) View.GONE else View.VISIBLE
        revoke.visibility = pause.visibility
        val alpha = if (suppressed) 0f else 1f
        // The cover is never made transparent. A picture is put together from the windows below it instead.
        glow.alpha = alpha
        pill.alpha = alpha
    }

    private fun removeWindows() {
        windows.removeViewImmediate(glow)
        windows.removeViewImmediate(pill)
        if (coverAttached) windows.removeViewImmediate(cover)
        coverAttached = false
        attached = false
    }

    /** Larger than the display in both directions, so a rotation shows no edge. Touches go to the app below, for the host. */
    private fun coverParams(): WindowManager.LayoutParams {
        val screen = screenSize()
        val side = maxOf(screen.width, screen.height) + 2 * dp(COVER_MARGIN_DP)
        return params(side, side, touchable = false).apply {
            gravity = Gravity.CENTER
            format = PixelFormat.OPAQUE
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) fitInsetsTypes = 0
        }
    }

    /**
     * Returns once the empty overlay was handed to the display. A fixed wait alone is not enough on a busy phone. The windows stay
     * where they are, so Pause and Revoke all keep working in that moment.
     */
    override suspend fun suppressForScreenshot(suppressed: Boolean) = withContext(Dispatchers.Main.immediate) {
        this@AgentPresenceOverlay.suppressed = suppressed
        val drawn = if (suppressed && attached) listOf(glow, pill).map(::nextFrame) else emptyList()
        render()
        withTimeoutOrNull(FRAME_TIMEOUT_MS) { drawn.forEach { it.await() } }
        Unit
    }

    private fun nextFrame(view: View): CompletableDeferred<Unit> {
        val drawn = CompletableDeferred<Unit>()
        view.viewTreeObserver.registerFrameCommitCallback { drawn.complete(Unit) }
        view.invalidate()
        return drawn
    }

    override suspend fun glideTo(x: Int, y: Int) = withContext(Dispatchers.Main.immediate) {
        if (!attached) return@withContext
        showActivity()
        val target = x.toFloat() to y.toFloat()
        val from = glow.cursor ?: (glow.width / 2f to glow.height / 2f)
        if (ValueAnimator.areAnimatorsEnabled()) {
            for (step in 1 until GLIDE_STEPS) {
                val t = step / GLIDE_STEPS.toFloat()
                val eased = 1 - (1 - t) * (1 - t) * (1 - t)
                glow.cursor = from.first + (target.first - from.first) * eased to from.second + (target.second - from.second) * eased
                delay(FRAME_MS)
            }
        }
        glow.cursor = target
    }

    override suspend fun showTouch(x: Int, y: Int) {
        if (!ValueAnimator.areAnimatorsEnabled()) return
        scope.launch(Dispatchers.Main) {
            for (step in 1..RIPPLE_STEPS) {
                glow.ripple = step / RIPPLE_STEPS.toFloat()
                delay(FRAME_MS)
            }
            glow.ripple = null
        }
    }

    /** The pill always takes touches, so the person can stop the host at any moment. It moves, or the touch is refused. */
    override suspend fun keepClear(path: TouchPath) = keepClear(listOf(path))

    override suspend fun keepClear(paths: List<TouchPath>) = withContext(Dispatchers.Main.immediate) {
        if (!attached || paths.isEmpty()) return@withContext
        val screen = screenSize()
        val width = if (pill.width > 0) pill.width else screen.width
        val next = PillPlacement(screen, width, dp(PILL_HEIGHT_DP), dp(INSET_DP), dp(8)).edgeFor(edge, paths)
            ?: throw BridgeException(ErrorCode.INVALID_PARAMS, "The gesture runs over the control bar at both edges. Make it shorter.")
        if (next == edge) return@withContext
        edge = next
        windows.updateViewLayout(pill, pillParams.apply { place(this) })
        delay(MOVE_MS)
    }

    private fun place(params: WindowManager.LayoutParams) {
        params.gravity = Gravity.CENTER_HORIZONTAL or if (edge == PillEdge.TOP) Gravity.TOP else Gravity.BOTTOM
        params.y = dp(INSET_DP)
    }

    private fun params(width: Int, height: Int, touchable: Boolean) = WindowManager.LayoutParams(
        width,
        height,
        WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
        WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
            WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS or
            // Windows of a service are drawn in software without this, and then neither the shader nor frame callbacks work.
            WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED or
            if (touchable) WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH else WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE,
        PixelFormat.TRANSLUCENT,
    ).apply {
        layoutInDisplayCutoutMode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
        } else {
            WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
        }
        title = service.getString(R.string.app_name)
    }

    private fun label(color: Int) = TextView(service).apply {
        setTextColor(service.getColor(color))
        setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
        maxLines = 1
        gravity = Gravity.CENTER_VERTICAL
    }

    private fun button() = label(R.color.overlay_line).apply {
        gravity = Gravity.CENTER
        minWidth = dp(48)
        minHeight = dp(48)
        setPadding(dp(14), 0, dp(14), 0)
        setTypeface(typeface, android.graphics.Typeface.BOLD)
        isClickable = true
        accessibilityDelegate = object : View.AccessibilityDelegate() {
            override fun onInitializeAccessibilityNodeInfo(host: View, info: android.view.accessibility.AccessibilityNodeInfo) {
                super.onInitializeAccessibilityNodeInfo(host, info)
                info.className = android.widget.Button::class.java.name
            }
        }
    }

    private fun dp(value: Int): Int = (value * density).toInt()

    companion object {
        /** Before Android 13 the system does not promise that gestures pass a window that hides everything. */
        val COVER_SUPPORTED: Boolean get() = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
        private const val COVER_MARGIN_DP = 64
        private const val PILL_HEIGHT_DP = 52
        private const val INSET_DP = 48
        private const val GLOW_MS = 4000L
        private const val FRAME_MS = 16L
        private const val GLIDE_STEPS = 12
        private const val RIPPLE_STEPS = 16
        private const val MOVE_MS = 50L
        private const val FRAME_TIMEOUT_MS = 500L
    }
}

