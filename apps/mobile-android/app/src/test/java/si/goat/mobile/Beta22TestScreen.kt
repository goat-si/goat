package si.goat.mobile

import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.TextLayoutResult
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.junit.Assert.assertNotNull
import org.robolectric.Robolectric
import org.robolectric.shadows.ShadowLooper

internal class OutputScroll(val value: Float, val max: Float, val heightDp: Float)

/** One Compose screen for a test. Owns its frame clock: Compose's shared one goes stale when many Robolectric classes run in one JVM. */
@OptIn(ExperimentalComposeUiApi::class)
internal class Beta22TestScreen(content: @Composable () -> Unit) {
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    private val activity = controller.get()
    private val frameClock = BroadcastFrameClock()
    private val job = Job()
    private val scope = CoroutineScope(job + Dispatchers.Unconfined + frameClock)
    private val recomposer = Recomposer(scope.coroutineContext)
    private var frameNanos = 0L

    init {
        scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        activity.setContentView(
            ComposeView(activity).apply {
                setParentCompositionContext(recomposer)
                setContent(content)
            },
        )
    }

    /** Whether something here asks for the next frame. After [settle] only an animation does. */
    val isAnimating: Boolean get() = frameClock.hasAwaiters

    fun settle() = repeat(8) {
        Snapshot.sendApplyNotifications()
        frameNanos += 16_000_000L
        frameClock.sendFrame(frameNanos)
        ShadowLooper.idleMainLooper()
        nodes()
    }

    /** Bounded: work on a background dispatcher finishes between frames. */
    fun settleUntil(done: () -> Boolean) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!done() && System.nanoTime() < deadline) {
            settle()
            Thread.yield()
        }
        settle()
    }

    fun close() {
        recomposer.cancel()
        job.cancel()
        controller.pause().stop().destroy()
    }

    private fun owners(): List<ViewRootForTest> {
        val owners = mutableListOf<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) owners += view
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        walk(activity.window.decorView)
        // A menu or a dialog has a window of its own.
        WindowInspector.getGlobalWindowViews().filter { it !== activity.window.decorView }.forEach(::walk)
        return owners
    }

    private fun nodes(): List<SemanticsNode> = owners().flatMap { owner ->
        owner.measureAndLayoutForTest()
        owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false)
    }

    /** A status bar of [height] pixels over every window, or a keyboard of [keyboard] pixels. */
    fun showStatusBar(height: Int, keyboard: Int = 0) {
        val insets = WindowInsetsCompat.Builder().setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, height, 0, 0))
            .setInsets(WindowInsetsCompat.Type.ime(), Insets.of(0, 0, 0, keyboard)).build()
        owners().forEach { ViewCompat.dispatchApplyWindowInsets(it.view, insets) }
        settle()
    }

    /** What TalkBack offers for a row under this name. */
    fun accessibilityAction(label: String) {
        val offered = nodes().flatMap { it.config.getOrNull(SemanticsActions.CustomActions).orEmpty() }
        val action = offered.firstOrNull { it.label == label }
        assertNotNull("No action $label in ${offered.map { it.label }}", action)
        action!!.action()
        settle()
    }

    private fun SemanticsNode.shows(label: String) =
        config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } ||
            config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == label }

    private fun find(label: String) = nodes().firstOrNull { it.shows(label) }

    fun has(label: String) = find(label) != null

    /** In pixels of the window. */
    fun boundsOf(label: String) = find(label)!!.boundsInRoot

    val windowHeight: Float get() = activity.window.decorView.height.toFloat()

    /** Where a finger hits the control that shows [label], in pixels of the window. */
    fun touchAreaOf(label: String) =
        generateSequence(find(label)!!) { it.parent }.first { it.config.getOrNull(SemanticsActions.OnClick) != null }.touchBoundsInRoot

    /** Of the only progress indicator here. */
    fun spinnerSize() = nodes().single { it.config.getOrNull(SemanticsProperties.ProgressBarRangeInfo) != null }.size

    fun count(label: String) = nodes().count { it.shows(label) }

    fun aspectOf(label: String): Float = find(label)!!.boundsInRoot.let { it.width / it.height }

    fun texts(): List<String> = nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }

    fun fontSize(label: String): Float = textLayout(label).layoutInput.style.fontSize.value

    fun textLayout(label: String): TextLayoutResult {
        val node = nodes().firstOrNull { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } }
        assertNotNull("No text $label in ${texts()}", node)
        val results = mutableListOf<TextLayoutResult>()
        node!!.config[SemanticsActions.GetTextLayoutResult].action!!.invoke(results)
        return results.single()
    }

    fun heightOf(tex: String): Float = nodes().single { node ->
        node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { tex in it }
    }.boundsInRoot.height

    /** Drags the command output by [dy] dp with a finger; [held] runs while the finger is down. */
    fun dragOutput(dy: Float, held: () -> Unit) {
        val (view, area) = outputArea()
        val density = activity.resources.displayMetrics.density
        val center = area.boundsInRoot.center
        fun touch(action: Int, step: Int) {
            val event = MotionEvent.obtain(0L, step * 16L, action, center.x, center.y + dy * density * step / 4f, 0)
            view.dispatchTouchEvent(event)
            event.recycle()
            settle()
        }
        touch(MotionEvent.ACTION_DOWN, 0)
        for (step in 1..4) touch(MotionEvent.ACTION_MOVE, step)
        held()
        // Resting before the finger lifts leaves no fling.
        for (step in 0..3) view.dispatchTouchEvent(MotionEvent.obtain(0L, 500L + step * 100L, MotionEvent.ACTION_MOVE, center.x, center.y + dy * density, 0))
        view.dispatchTouchEvent(MotionEvent.obtain(0L, 900L, MotionEvent.ACTION_UP, center.x, center.y + dy * density, 0))
        settle()
    }

    /** One quick swipe of [dy] dp; every touch arrives before the next frame. */
    fun flickOutput(dy: Float) {
        val (view, area) = outputArea()
        val center = area.boundsInRoot.center
        val distance = dy * activity.resources.displayMetrics.density
        fun touch(action: Int, step: Int) {
            view.dispatchTouchEvent(MotionEvent.obtain(0L, step * 5L, action, center.x, center.y + distance * step / 4f, 0))
        }
        touch(MotionEvent.ACTION_DOWN, 0)
        for (step in 1..4) touch(MotionEvent.ACTION_MOVE, step)
        touch(MotionEvent.ACTION_UP, 4)
        repeat(10) { settle() }
    }

    /** The scroll area around the command output, not the feed's own list. */
    fun outputScroll(): OutputScroll {
        val area = outputArea().second
        val range = area.config[SemanticsProperties.VerticalScrollAxisRange]
        return OutputScroll(range.value(), range.maxValue(), area.boundsInRoot.height / activity.resources.displayMetrics.density)
    }

    private fun outputArea(): Pair<View, SemanticsNode> {
        val node = nodes().first { it.config.getOrNull(SemanticsProperties.Text).orEmpty().any { text -> "line 199" in text.text } }
        val area = generateSequence(node) { it.parent }.first { it.config.getOrNull(SemanticsProperties.VerticalScrollAxisRange) != null }
        return (area.root as ViewRootForTest).view to area
    }

    private fun tagged(tag: String) = nodes().filter { it.config.getOrNull(SemanticsProperties.TestTag) == tag }

    fun isOff(label: String) = generateSequence(find(label)!!) { it.parent }.any { SemanticsProperties.Disabled in it.config }

    fun hasTag(tag: String) = tagged(tag).isNotEmpty()

    /** Where the first node with [tag] is, in dp of the window. */
    fun boundsOfTag(tag: String): androidx.compose.ui.geometry.Rect = tagged(tag).first().boundsInRoot.let { box ->
        val density = activity.resources.displayMetrics.density
        androidx.compose.ui.geometry.Rect(box.left / density, box.top / density, box.right / density, box.bottom / density)
    }

    /** A finger drawn [dx] dp to the right across the middle of the node with [tag], then lifted. */
    fun dragAcrossTag(tag: String, dx: Float) {
        val node = tagged(tag).first()
        val view = (node.root as ViewRootForTest).view
        val start = node.boundsInRoot.center
        val distance = dx * activity.resources.displayMetrics.density
        fun touch(action: Int, step: Int) {
            val event = MotionEvent.obtain(0L, step * 16L, action, start.x + distance * step / 4f, start.y, 0)
            view.dispatchTouchEvent(event)
            event.recycle()
            settle()
        }
        touch(MotionEvent.ACTION_DOWN, 0)
        for (step in 1..4) touch(MotionEvent.ACTION_MOVE, step)
        touch(MotionEvent.ACTION_UP, 4)
    }

    /** Width and height in dp of every node with [tag]. */
    fun sizesOf(tag: String): List<Pair<Float, Float>> = tagged(tag).map { it.boundsInRoot }.map { box ->
        activity.resources.displayMetrics.density.let { box.width / it to box.height / it }
    }

    /** What a finger can hit around [tag], in dp. */
    fun touchSizeAround(tag: String): Pair<Float, Float> {
        val target = generateSequence(tagged(tag).first()) { it.parent }.first { it.config.getOrNull(SemanticsActions.OnClick) != null }
        return target.boundsInRoot.let { box -> activity.resources.displayMetrics.density.let { box.width / it to box.height / it } }
    }

    fun clickTag(tag: String) {
        checkNotNull(tagged(tag).first().config[SemanticsActions.OnClick].action).invoke()
        settle()
    }

    fun longClickTag(tag: String) {
        checkNotNull(tagged(tag).first().config[SemanticsActions.OnLongClick].action).invoke()
        settle()
    }

    fun isSelected(label: String): Boolean =
        generateSequence(find(label)) { it.parent }.firstNotNullOfOrNull { it.config.getOrNull(SemanticsProperties.Selected) } == true

    fun click(label: String) = click(label, find(label))

    /** For a dialog over a screen that shows the same label: its window is the newest. */
    fun clickNewest(label: String) = click(label, nodes().last { it.shows(label) })

    private fun click(label: String, node: SemanticsNode?) {
        assertNotNull("No node labelled $label in ${texts()}", node)
        val target = generateSequence(node) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
        assertNotNull("$label is not clickable", target)
        target!!.config[SemanticsActions.OnClick].action?.invoke()
        settle()
    }

    /** dp to pixels of this window. */
    val density: Float get() = activity.resources.displayMetrics.density

    /** Where [label] is drawn, in pixels of the window. */
    fun windowBoundsOf(label: String) = find(label)!!.boundsInWindow

    /** Where a finger hits the control that shows [label], in pixels of the window, minimum touch size included. */
    fun touchBoundsOf(label: String) = find(label)!!.let { node ->
        val box = node.touchBoundsInRoot
        val offset = node.boundsInWindow.topLeft - node.boundsInRoot.topLeft
        box.translate(offset)
    }

    /** A real finger tap at a point of the window, in pixels: hit testing decides what takes it. */
    fun tapAt(x: Float, y: Float) {
        val down = android.os.SystemClock.uptimeMillis()
        fun send(action: Int, at: Long) {
            val event = MotionEvent.obtain(down, at, action, x, y, 0).apply { source = android.view.InputDevice.SOURCE_TOUCHSCREEN }
            activity.window.decorView.dispatchTouchEvent(event)
            event.recycle()
        }
        send(MotionEvent.ACTION_DOWN, down)
        ShadowLooper.idleMainLooper()
        send(MotionEvent.ACTION_UP, down + 40)
        settle()
    }
}
