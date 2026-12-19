package si.goat.mobile.contactsheet

import androidx.compose.ui.text.AnnotatedString
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.io.File
import java.time.Duration
import org.robolectric.Shadows.shadowOf

/**
 * Drives a Compose app inside Robolectric without the Compose UI test artifacts: it finds every
 * window the app has open (activity, dialogs, bottom sheets, popups), clicks merged semantics
 * nodes by their visible label the way an accessibility service would, and renders all windows
 * into one bitmap in z-order. Used for headless contact sheets on machines without an emulator.
 */
internal class ComposeWindowDriver {

    fun rootViews(): List<View> {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val viewsField = globalClass.getDeclaredField("mViews").apply { isAccessible = true }
        @Suppress("UNCHECKED_CAST")
        val views = (viewsField.get(global) as List<View>).toList()
        return views.filter { it.isAttachedToWindow && it.visibility == View.VISIBLE && it.width > 0 }
    }

    private fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    /**
     * Merged semantics nodes per window, topmost window last. Runs any pending measure pass first:
     * Scaffold and other subcomposing layouts only create their content while measuring, so without
     * it a freshly switched screen has no nodes yet (the same step the Compose test rule takes).
     */
    @OptIn(ExperimentalComposeUiApi::class)
    private fun nodesByWindow(): List<List<SemanticsNode>> = rootViews().map { root ->
        composeRoots(root).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    fun labelsOf(node: SemanticsNode): List<String> {
        val text = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        val description = node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        return text + description
    }

    private fun isClickable(node: SemanticsNode): Boolean =
        node.config.getOrNull(SemanticsActions.OnClick)?.action != null

    /** Clicks the clickable node whose labels contain [label], searching the topmost window first. */
    fun click(label: String, occurrence: Int = 0, settleMillis: Long = 1_500) {
        val matches = nodesByWindow().asReversed().asSequence()
            .map { window -> window.filter { isClickable(it) && label in labelsOf(it) } }
            .firstOrNull { it.isNotEmpty() }
            ?: throw AssertionError("No clickable node labelled '$label'. Clickable now:\n" + describeClickables())
        val node = matches.sortedWith(compareBy({ it.boundsInRoot.top }, { it.boundsInRoot.left }))
            .getOrNull(occurrence)
            ?: throw AssertionError("Only ${matches.size} nodes labelled '$label', wanted #$occurrence")
        val clicked = node.config[SemanticsActions.OnClick].action!!.invoke()
        if (!clicked) throw AssertionError("Click on '$label' was not handled")
        if (settleMillis > 0) settle(settleMillis)
    }

    private fun editableNode(label: String): SemanticsNode =
        nodesByWindow().asReversed().asSequence()
            .flatMap { it.asSequence() }
            .firstOrNull { node ->
                node.config.getOrNull(SemanticsActions.SetText) != null &&
                    (label in labelsOf(node) || node.config.getOrNull(SemanticsProperties.EditableText)?.text == label)
            }
            ?: throw AssertionError("No text field labelled '$label'. Clickable now:\n" + describeClickables())

    /** Replaces the text of the topmost text field whose labels or current text match [label], as typing would. */
    fun typeInto(label: String, text: String) {
        val node = editableNode(label)
        val set = node.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text))
        if (!set) throw AssertionError("Text field '$label' refused the text")
        settle()
    }

    /** The text in the topmost text field whose labels or current text match [label]. */
    fun editableText(label: String): String =
        editableNode(label).config.getOrNull(SemanticsProperties.EditableText)?.text.orEmpty()

    /** The text in the topmost text field on screen. */
    fun editableText(): String {
        val field = nodesByWindow().asReversed().asSequence()
            .flatMap { it.asSequence() }
            .firstOrNull { it.config.getOrNull(SemanticsProperties.EditableText) != null }
            ?: throw AssertionError("No text field on screen. Clickable now:\n" + describeClickables())
        return field.config.getOrNull(SemanticsProperties.EditableText)?.text.orEmpty()
    }

    /** Dismisses the topmost window that exposes a semantics Dismiss action (sheets, dialogs). */
    fun dismissTopmost() {
        val node = nodesByWindow().asReversed().asSequence()
            .flatMap { it.asSequence() }
            .firstOrNull { it.config.getOrNull(SemanticsActions.Dismiss)?.action != null }
            ?: throw AssertionError("Nothing on screen can be dismissed. Clickable now:\n" + describeClickables())
        node.config[SemanticsActions.Dismiss].action!!.invoke()
        settle()
    }

    /** Waits up to two seconds of frames for [label] to appear anywhere on screen. */
    fun assertShows(label: String) {
        repeat(SHOW_ATTEMPTS) {
            val found = nodesByWindow().flatten().any { node -> labelsOf(node).any { it.contains(label) } }
            if (found) return
            settle(millis = 400)
        }
        throw AssertionError("'$label' is not on screen. Clickable now:\n" + describeClickables())
    }

    /** Bottom edge, in window pixels, of the first node labelled exactly [label]. */
    fun bottomOf(label: String): Float = nodesByWindow().flatten().firstOrNull { node -> labelsOf(node).any { it == label } }
        ?.boundsInRoot?.bottom
        ?: throw AssertionError("'$label' is not on screen. Clickable now: " + describeClickables())

    /** A real finger tap at the centre of the first node labelled exactly [label], in its window. */
    @OptIn(ExperimentalComposeUiApi::class)
    fun tapAt(label: String) {
        val (root, node) = rootViews().asReversed().firstNotNullOfOrNull { root ->
            composeRoots(root).flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
            }.firstOrNull { node -> labelsOf(node).any { it == label } }?.let { root to it }
        } ?: throw AssertionError("'$label' is not on screen. Clickable now: " + describeClickables())
        val x = node.boundsInRoot.center.x
        val y = node.boundsInRoot.center.y
        val time = android.os.SystemClock.uptimeMillis()
        listOf(android.view.MotionEvent.ACTION_DOWN, android.view.MotionEvent.ACTION_UP).forEach { action ->
            val event = android.view.MotionEvent.obtain(time, time + 50, action, x, y, 0)
            root.dispatchTouchEvent(event)
            event.recycle()
        }
        settle()
    }

    /** Whether [label] is anywhere on screen now (no waiting). */
    fun isShowing(label: String): Boolean = nodesByWindow().flatten().any { node -> labelsOf(node).any { it.contains(label) } }

    /** Top edge, in window pixels, of the first node labelled [label]. */
    fun topOf(label: String): Float = nodesByWindow().flatten().firstOrNull { node -> labelsOf(node).any { it == label } }
        ?.boundsInRoot?.top
        ?: throw AssertionError("'$label' is not on screen. Clickable now: " + describeClickables())

    fun describeClickables(): String = nodesByWindow().withIndex().joinToString("\n") { (index, window) ->
        "window $index: " + window.filter(::isClickable).joinToString(" | ") { labelsOf(it).joinToString("/") }
    }

    /** Whether each node labelled exactly [label] is enabled (no Disabled semantics); empty when none is on screen. */
    fun enabledStates(label: String): List<Boolean> =
        nodesByWindow().flatten().filter { label in labelsOf(it) }.map { it.config.getOrNull(SemanticsProperties.Disabled) == null }

    /** Whether each clickable node labelled exactly [label] is enabled; empty when none is on screen. */
    fun clickableEnabledStates(label: String): List<Boolean> =
        nodesByWindow().flatten().filter { isClickable(it) && label in labelsOf(it) }.map { it.config.getOrNull(SemanticsProperties.Disabled) == null }

    /** The first clickable label starting with [prefix], for controls whose label carries live state. */
    fun labelStartingWith(prefix: String): String =
        nodesByWindow().flatten().filter(::isClickable).flatMap(::labelsOf).firstOrNull { it.startsWith(prefix) }
            ?: throw AssertionError("No clickable label starts with '$prefix'. Clickable now:\n" + describeClickables())

    /** Whether the first text field on screen takes typing. */
    fun textFieldEnabled(): Boolean {
        val field = nodesByWindow().flatten().firstOrNull { it.config.getOrNull(SemanticsProperties.EditableText) != null }
            ?: throw AssertionError("No text field on screen. Clickable now:\n" + describeClickables())
        return field.config.getOrNull(SemanticsProperties.Disabled) == null
    }

    /** Runs frames for [millis] of virtual time so navigation and sheet animations finish. */
    fun settle(millis: Long = 1_500) {
        val looper = shadowOf(Looper.getMainLooper())
        repeat((millis / FRAME_MS).toInt()) { looper.idleFor(Duration.ofMillis(FRAME_MS)) }
        looper.idle()
    }

    /** Advances [frames] Choreographer ticks without draining infinite Robolectric animations via idle(). */
    fun stepFrames(frames: Int = 5) {
        val looper = shadowOf(Looper.getMainLooper())
        repeat(frames) { looper.idleFor(Duration.ofMillis(FRAME_MS)) }
    }

    fun render(width: Int, height: Int): Bitmap {
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.drawColor(Color.BLACK)
        val location = IntArray(2)
        rootViews().forEach { root ->
            val params = root.layoutParams as? WindowManager.LayoutParams
            if (params != null && params.flags and WindowManager.LayoutParams.FLAG_DIM_BEHIND != 0) {
                canvas.drawColor(Color.argb((params.dimAmount * 255).toInt(), 0, 0, 0))
            }
            root.getLocationOnScreen(location)
            canvas.save()
            canvas.translate(location[0].toFloat(), location[1].toFloat())
            root.draw(canvas)
            canvas.restore()
        }
        return bitmap
    }

    fun writePng(bitmap: Bitmap, file: File) {
        file.parentFile?.mkdirs()
        file.outputStream().use { out ->
            if (!bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)) throw AssertionError("PNG encode failed: $file")
        }
    }

    private companion object {
        const val FRAME_MS = 16L
        const val SHOW_ATTEMPTS = 5
    }
}
