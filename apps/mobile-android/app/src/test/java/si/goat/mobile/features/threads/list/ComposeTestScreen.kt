package si.goat.mobile.features.threads.list

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.AccessibilityAction
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.SemanticsPropertyKey
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import org.junit.Assert.assertTrue
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import si.goat.mobile.designsystem.theme.GoatNativeTheme

/** Finds nodes in every open window, so dialogs and menus can be tapped like the screen itself. */
@OptIn(androidx.compose.ui.ExperimentalComposeUiApi::class)
internal class ComposeTestScreen(content: @Composable () -> Unit) : AutoCloseable {
    private val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()

    // Compose's shared frame clock stops after the first test in a class, so each screen drives its own.
    private val frameClock = BroadcastFrameClock()
    private val job = Job()
    private val scope = CoroutineScope(job + Dispatchers.Unconfined + frameClock)
    private val recomposer = Recomposer(scope.coroutineContext)
    private var frameNanos = 0L

    init {
        scope.launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        val activity = controller.get()
        activity.setContentView(
            ComposeView(activity).apply {
                setParentCompositionContext(recomposer)
                setContent { GoatNativeTheme { content() } }
            },
        )
        settle()
    }

    fun settle() {
        repeat(60) {
            Snapshot.sendApplyNotifications()
            frameNanos += 16_000_000L
            frameClock.sendFrame(frameNanos)
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
    }

    private fun nodes(): List<SemanticsNode> {
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        @Suppress("UNCHECKED_CAST")
        val roots = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<android.view.View>
        val found = mutableListOf<SemanticsNode>()
        fun visit(node: SemanticsNode) {
            found += node
            node.children.forEach(::visit)
        }
        fun walk(view: android.view.View) {
            if (view is ViewRootForTest) {
                view.measureAndLayoutForTest()
                visit(view.semanticsOwner.rootSemanticsNode)
            }
            if (view is android.view.ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        roots.toList().filter { it.isAttachedToWindow }.forEach(::walk)
        return found.asReversed()
    }

    private fun labels(node: SemanticsNode): List<String> =
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    fun texts(): List<String> = nodes().flatMap(::labels)

    /** Where the element with [label] is on the screen, in pixels. */
    fun boundsOf(label: String): Rect =
        nodes().firstOrNull { node -> labels(node).any { it.contains(label) } }?.boundsInRoot
            ?: throw AssertionError("No '$label' in ${texts()}")

    /** What the activity's window draws. Needs native graphics. */
    fun capture(): Bitmap {
        val view = controller.get().window.decorView
        return Bitmap.createBitmap(view.width, view.height, Bitmap.Config.ARGB_8888).also { view.draw(Canvas(it)) }
    }

    fun awaitText(label: String) {
        repeat(50) {
            if (texts().any { it.contains(label) }) return
            // discipline-allow: test-fixed-sleep bounded polling that ends as soon as the text appears
            Thread.sleep(50)
            settle()
        }
        throw AssertionError("No '$label' in ${texts()}")
    }

    fun tap(label: String) = act(label, SemanticsActions.OnClick)

    fun longPress(label: String) = act(label, SemanticsActions.OnLongClick)

    private fun act(label: String, key: SemanticsPropertyKey<AccessibilityAction<() -> Boolean>>) {
        val node = nodes().firstOrNull { node ->
            node.config.getOrNull(key)?.action != null && labels(node).any { it.contains(label) }
        } ?: throw AssertionError("Nothing to press for '$label' in ${texts()}")
        assertTrue("Press on '$label' was not handled", node.config[key].action!!.invoke())
        settle()
    }

    fun type(text: String) {
        val field = nodes().first { it.config.getOrNull(SemanticsActions.SetText)?.action != null }
        field.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text))
        settle()
    }

    override fun close() {
        recomposer.cancel()
        job.cancel()
        controller.pause().stop().destroy()
    }
}
