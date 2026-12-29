package si.goat.mobile.testsupport

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.*
import java.time.Duration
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
