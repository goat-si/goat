package si.goat.mobile.testsupport

import android.os.Handler
import android.os.Looper
import android.view.inspector.WindowInspector
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.*
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.AnnotatedString
import java.time.Duration
import kotlinx.coroutines.android.asCoroutineDispatcher
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import kotlinx.coroutines.*
import org.junit.Assert.assertNotNull
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowDialog

internal fun findComposeRoots(view: View): List<ViewRootForTest> = when (view) {
    is ViewRootForTest -> listOf(view)
    is ViewGroup -> (0 until view.childCount).flatMap { findComposeRoots(view.getChildAt(it)) }
    else -> emptyList()
}

internal open class IsolatedComposeHost(val activity: ComponentActivity, dispatcher: CoroutineDispatcher = Dispatchers.Unconfined) {
    private val clock = BroadcastFrameClock()
    private val job = Job()
    private val scope = CoroutineScope(job + dispatcher + clock)
    private val recomposer = Recomposer(scope.coroutineContext)
    private var frameNs = 0L
    init { scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() } }
    fun setContent(content: @Composable () -> Unit) {
        activity.setContentView(ComposeView(activity).apply { setParentCompositionContext(recomposer); setContent(content) })
        pumpFrames()
    }
    fun pumpFrames(count: Int = 6) = repeat(count) {
        Snapshot.sendApplyNotifications(); frameNs += 16_000_000L; clock.sendFrame(frameNs); shadowOf(Looper.getMainLooper()).idle()
    }
    @OptIn(ExperimentalComposeUiApi::class)
    fun allNodes(mergingEnabled: Boolean = false): List<SemanticsNode> = buildSet {
        addAll(findComposeRoots(activity.window.decorView))
        ShadowDialog.getShownDialogs().mapNotNull { it.window?.decorView }.forEach { addAll(findComposeRoots(it)) }
        runCatching { rootViews() }.getOrDefault(emptyList()).forEach { addAll(findComposeRoots(it)) }
    }.flatMap { it.measureAndLayoutForTest(); it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = mergingEnabled) }
    fun nodes(mergingEnabled: Boolean = true): List<SemanticsNode> = also { pumpFrames() }.allNodes(mergingEnabled)
    fun texts(): List<String> = allNodes(false).flatMap { n ->
        n.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            n.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
            listOfNotNull(n.config.getOrNull(SemanticsProperties.EditableText)?.text)
    }
    fun clickByDescription(desc: String, mergingEnabled: Boolean = true) = clickFirst(mergingEnabled, desc) {
        it.config.getOrNull(SemanticsProperties.ContentDescription)?.contains(desc) == true
    }
    fun clickByText(label: String) = clickFirst(true, label) {
        it.config.getOrNull(SemanticsProperties.Text)?.any { t -> t.text == label } == true
    }
    private fun clickFirst(merging: Boolean, label: String, match: (SemanticsNode) -> Boolean) {
        val node = allNodes(merging).firstOrNull { match(it) && it.config.getOrNull(SemanticsActions.OnClick) != null }
        assertNotNull("Missing clickable node '$label'", node); node!!.config[SemanticsActions.OnClick].action?.invoke()
    }
    fun close() { recomposer.cancel(); job.cancel() }
}

internal fun withIsolatedComposeHost(dispatcher: CoroutineDispatcher = Dispatchers.Unconfined, block: (IsolatedComposeHost) -> Unit) {
    val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val host = IsolatedComposeHost(controller.get(), dispatcher)
    try { block(host) } finally { host.close(); controller.pause().stop().destroy(); shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16)) }
}

/** Themed pages use merged semantics and their own clock because the shared recomposer can outlive its test looper. */
@OptIn(ExperimentalComposeUiApi::class)
internal open class ThemedScreen(content: @Composable () -> Unit, private val singleWindow: Boolean = false) {
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
    private val frameClock = BroadcastFrameClock()
    private val uiContext = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frameClock
    private val recomposer = Recomposer(uiContext)
    private val recomposeJob = CoroutineScope(uiContext).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
    private var frameNanos = 0L
    protected val view = ComposeView(controller.get())

    init {
        view.setParentCompositionContext(recomposer)
        view.setContent { GoatNativeTheme { content() } }
        controller.get().setContentView(view)
        settle()
    }

    fun pause() { controller.pause(); settle() }
    fun resume() { controller.resume(); settle() }

    fun settle() = repeat(8) {
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(50))
        frameNanos += 50_000_000L
        frameClock.sendFrame(frameNanos)
        roots().forEach { it.measureAndLayoutForTest() }
        shadowOf(Looper.getMainLooper()).idle()
    }

    protected open fun timeoutTexts() = texts()

    fun await(what: String, ready: () -> Boolean) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!ready()) {
            if (System.nanoTime() > deadline) throw AssertionError("Timed out waiting for $what in ${timeoutTexts()}")
            Thread.sleep(20) // discipline-allow: test-fixed-sleep one tick of a bounded 10 s poll
            settle()
        }
    }

    // Dialogs have their own windows. A Compose root can itself contain another root.
    private fun roots(): List<ViewRootForTest> = buildList {
        fun walk(v: View) {
            if (v is ViewRootForTest) add(v)
            if (v is ViewGroup) for (i in 0 until v.childCount) walk(v.getChildAt(i))
        }
        if (singleWindow) walk(view) else WindowInspector.getGlobalWindowViews().forEach(::walk)
    }

    protected fun nodes(): List<SemanticsNode> = roots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true) }

    protected open fun textsOf(node: SemanticsNode): List<String> =
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    protected fun clickable(label: String) =
        nodes().filter { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsActions.OnClick) != null }

    fun texts(): List<String> = nodes().flatMap(::textsOf)
    fun has(text: String): Boolean = texts().any { it.contains(text) }
    open fun canClick(label: String): Boolean = clickable(label).isNotEmpty()
    fun switchState(label: String): Boolean? = nodes().lastOrNull { node ->
        textsOf(node).any { it == label } && node.config.getOrNull(SemanticsProperties.ToggleableState) != null
    }?.config?.getOrNull(SemanticsProperties.ToggleableState)?.let { it == ToggleableState.On }

    fun type(fieldLabel: String, text: String) {
        val field = nodes().lastOrNull { node -> textsOf(node).any { it == fieldLabel } && node.config.getOrNull(SemanticsActions.SetText) != null }
            ?: throw AssertionError("No '$fieldLabel' field in ${texts()}")
        field.config[SemanticsActions.SetText].action?.invoke(AnnotatedString(text))
        settle()
    }

    open fun click(label: String) {
        val target = clickable(label).lastOrNull() ?: throw AssertionError("No clickable '$label' in ${texts()}")
        target.config[SemanticsActions.OnClick].action?.invoke()
        settle()
    }

    fun close() {
        view.disposeComposition()
        shadowOf(Looper.getMainLooper()).idle()
        recomposer.cancel()
        recomposeJob.cancel()
        controller.pause().stop().destroy()
    }
}

internal open class EnabledControlScreen(content: @Composable () -> Unit) : ThemedScreen(content) {
    private fun SemanticsNode.enabled() = config.getOrNull(SemanticsProperties.Disabled) == null
    fun isEnabled(label: String): Boolean = clickable(label).any { it.enabled() }
    fun enabledCount(label: String): Int = clickable(label).count { it.enabled() }
    fun isSelected(label: String): Boolean = nodes().any { node -> textsOf(node).any { it == label } && node.config.getOrNull(SemanticsProperties.Selected) == true }

    override fun click(label: String) = clickEnabled(label)

    fun clickEnabled(label: String, index: Int = 0) {
        val target = clickable(label).filter { it.enabled() }.getOrNull(index) ?: throw AssertionError("No enabled '$label' in ${texts()}")
        target.config[SemanticsActions.OnClick].action?.invoke()
        settle()
    }
}
