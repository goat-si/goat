package si.goat.mobile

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
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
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
        val global = Class.forName("android.view.WindowManagerGlobal")
        val field = global.getDeclaredField("mViews").apply { isAccessible = true }
        @Suppress("UNCHECKED_CAST")
        (field.get(global.getMethod("getInstance").invoke(null)) as List<View>).toList().forEach(::walk)
        return owners.flatMap { it.measureAndLayoutForTest(); it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    }

    private fun SemanticsNode.shows(label: String) = config.getOrNull(SemanticsProperties.Text).orEmpty().any { it.text == label } ||
        config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == label }

    fun texts(): List<String> = nodes().flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }

    fun has(label: String) = nodes().any { it.shows(label) }

    private fun control(label: String): SemanticsNode = nodes().filter { it.shows(label) }.firstNotNullOfOrNull { node ->
        generateSequence(node) { it.parent }.firstOrNull { it.config.getOrNull(SemanticsActions.OnClick) != null }
    } ?: error("nothing to tap for $label in ${texts()}")

    /** Every text in the rows that say they are chosen. */
    fun chosenRows(): List<String> = nodes().filter { it.config.getOrNull(SemanticsProperties.Selected) == true }.flatMap { row ->
        generateSequence(listOf(row)) { level -> level.flatMap { it.children }.ifEmpty { null } }.flatten()
            .flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty() }.map { it.text }.toList()
    }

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

    /** Types into the field labelled [field], or into the only one. */
    fun type(text: String, field: String? = null) {
        val fields = nodes().filter { it.config.getOrNull(SemanticsActions.SetText) != null }
        val target = if (field == null) fields.single() else fields.first { node -> node.shows(field) || node.children.any { it.shows(field) } }
        target.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text))
        settle()
    }
}
