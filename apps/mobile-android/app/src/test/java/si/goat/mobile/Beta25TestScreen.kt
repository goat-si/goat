package si.goat.mobile

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Handler
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.launch
import org.robolectric.Robolectric
import org.robolectric.shadows.ShadowLooper
import java.util.concurrent.TimeUnit

/** A mounted Compose screen with its own frame clock (as [Beta22TestScreen]) that also types and reads whether a control is on. */
@OptIn(ExperimentalComposeUiApi::class)
internal class Beta25TestScreen(content: @Composable () -> Unit) {
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val activity: ComponentActivity = controller.get()
    private val clock = BroadcastFrameClock()
    private val job = Job()
    private val scope = CoroutineScope(job + Handler(Looper.getMainLooper()).asCoroutineDispatcher() + clock)
    private val recomposer = Recomposer(scope.coroutineContext)
    private var nanos = 0L

    init {
        scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        activity.setContentView(ComposeView(activity).apply { setParentCompositionContext(recomposer); setContent(content) })
        settle()
    }

    fun settle() = repeat(8) {
        Snapshot.sendApplyNotifications()
        nanos += 16_000_000L
        clock.sendFrame(nanos)
        ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS)
        nodes()
    }

    /** Bounded: a debounce and work on a background dispatcher finish between frames. */
    fun settleUntil(done: () -> Boolean): Boolean {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!done() && System.nanoTime() < deadline) { settle(); Thread.yield() }
        settle()
        return done()
    }

    /** Writes what is on screen to [name].png, only while AND_B31_RENDER_DIR names a folder. Needs native graphics. */
    fun save(name: String) {
        val folder = System.getenv("AND_B31_RENDER_DIR")?.takeIf { it.isNotBlank() } ?: return
        val root = activity.window.decorView
        val bitmap = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888)
        // A sheet has a window of its own above the page.
        val canvas = Canvas(bitmap)
        windows().filter { it.width > 0 && it.isShown }.forEach { it.draw(canvas) }
        File(folder).mkdirs()
        File(folder, "$name.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
    }

    fun close() {
        recomposer.cancel()
        job.cancel()
        controller.pause().stop().destroy()
    }

    private fun nodes(): List<SemanticsNode> {
        val owners = mutableListOf<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) owners += view
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        windows().forEach(::walk)
        return owners.flatMap { it.measureAndLayoutForTest(); it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    }

    /** The page and what opens over it, from back to front. */
    @Suppress("UNCHECKED_CAST")
    private fun windows(): List<View> {
        val global = Class.forName("android.view.WindowManagerGlobal")
        val field = global.getDeclaredField("mViews").apply { isAccessible = true }
        return (field.get(global.getMethod("getInstance").invoke(null)) as List<View>).toList()
    }

    private fun SemanticsNode.shows(label: String) = config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } ||
        config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == label }

    fun texts(): List<String> = nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }

    /** The size of the control named [label], in dp. */
    fun sizeOf(label: String): Pair<Float, Float> = control(label).size.let { it.width / activity.resources.displayMetrics.density to it.height / activity.resources.displayMetrics.density }

    /** Where [label] is in the window, in dp. */
    fun boundsOf(label: String): Rect = nodes().first { it.shows(label) }.boundsInWindow.let {
        val density = activity.resources.displayMetrics.density
        Rect(it.left / density, it.top / density, it.right / density, it.bottom / density)
    }

    /** How many controls have [label]. */
    fun countOf(label: String): Int = nodes().count { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { said -> said == label } }

    /** True for a text that did not fit and ends early. */
    fun isCut(label: String): Boolean {
        val layouts = mutableListOf<TextLayoutResult>()
        nodes().first { it.shows(label) && it.config.getOrNull(SemanticsActions.GetTextLayoutResult) != null }.config[SemanticsActions.GetTextLayoutResult].action!!.invoke(layouts)
        return layouts.single().let { it.isLineEllipsized(0) || it.getLineRight(0) > it.size.width + 1f }
    }

    /** Every line of the text is there, however many it takes. */
    fun isWhole(label: String): Boolean {
        val layouts = mutableListOf<TextLayoutResult>()
        nodes().first { it.shows(label) && it.config.getOrNull(SemanticsActions.GetTextLayoutResult) != null }.config[SemanticsActions.GetTextLayoutResult].action!!.invoke(layouts)
        return layouts.single().let { !it.multiParagraph.didExceedMaxLines && it.getLineEnd(it.lineCount - 1) == it.layoutInput.text.length }
    }

    /** False for a text that its layout left out. */
    fun isDrawn(label: String) = nodes().any { it.shows(label) && it.layoutInfo.isPlaced }

    /** Moves the first list that scrolls by [pixels]. */
    fun scrollBy(pixels: Float) {
        nodes().first { it.config.getOrNull(SemanticsActions.ScrollBy) != null }.config[SemanticsActions.ScrollBy].action!!.invoke(0f, pixels)
        settle()
    }

    fun has(label: String) = nodes().any { it.shows(label) }

    fun stateDescriptionOf(label: String): String? =
        nodes().firstOrNull { it.shows(label) }?.config?.getOrNull(SemanticsProperties.StateDescription)

    fun progressOf(label: String): Float? =
        nodes().firstOrNull { it.shows(label) }?.config?.getOrNull(SemanticsProperties.ProgressBarRangeInfo)?.current

    fun setProgress(label: String, value: Float): Boolean {
        val ok = nodes().first { it.shows(label) }.config[SemanticsActions.SetProgress].action!!.invoke(value)
        settle()
        return ok
    }

    private fun control(label: String): SemanticsNode = nodes().filter { it.shows(label) }.firstNotNullOfOrNull { node ->
        generateSequence(node) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
    } ?: error("nothing to tap for $label in ${texts()}")

    /** Every text in the rows that say they are chosen. */
    fun chosenRows(): List<String> = nodes().filter { it.config.getOrNull(SemanticsProperties.Selected) == true }.flatMap { row ->
        generateSequence(listOf(row)) { level -> level.flatMap { it.children }.ifEmpty { null } }.flatten()
            .flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }.toList()
    }

    /** What the chosen controls are called. */
    fun chosenLabels(): List<String> = nodes().filter { it.config.getOrNull(SemanticsProperties.Selected) == true }
        .flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }

    fun isEnabled(label: String) = control(label).config.getOrNull(SemanticsProperties.Disabled) == null

    fun click(label: String) {
        check(isEnabled(label)) { "$label is off in ${texts()}" }
        control(label).config[SemanticsActions.OnClick].action!!.invoke()
        settle()
    }

    private fun field(): SemanticsNode = nodes().single { it.config.getOrNull(SemanticsActions.InsertTextAtCursor) != null }

    fun moveCaret(to: Int) {
        field().config[SemanticsActions.SetSelection].action!!.invoke(to, to, false)
        settle()
    }

    /** Types at the caret, as a keyboard does. */
    fun typeAtCaret(text: String) {
        field().config[SemanticsActions.InsertTextAtCursor].action!!.invoke(AnnotatedString(text))
        settle()
    }

    /** What stands in the only field. */
    fun fieldText(): String = nodes().single { it.config.getOrNull(SemanticsActions.SetText) != null }.config.getOrNull(SemanticsProperties.EditableText)?.text.orEmpty()

    /** Types into the field labelled [field], or into the only one. */
    fun type(text: String, field: String? = null) {
        val fields = nodes().filter { it.config.getOrNull(SemanticsActions.SetText) != null }
        val target = if (field == null) fields.single() else fields.first { node -> node.shows(field) || node.children.any { it.shows(field) } }
        target.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text))
        settle()
    }
}
