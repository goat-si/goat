package si.goat.mobile.contactsheet

import android.content.Intent
import android.graphics.RectF
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.core.app.ApplicationProvider
import org.robolectric.Robolectric
import org.robolectric.RuntimeEnvironment
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity

/** Launching, keys, insets and node bounds for the adaptive workspace's app-level Robolectric tests. */
internal class AdaptiveTestSupport(val ui: ComposeWindowDriver = ComposeWindowDriver()) {
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { view -> if (view.isAttachedToWindow) runCatching { remove.invoke(global, view, true) } }
    }

    fun launch(harness: AdaptiveWorkspaceHarness): MainActivity {
        closeWindows()
        RuntimeEnvironment.setQualifiers("w" + harness.size.width.value.toInt() + "dp-h" + harness.size.height.value.toInt() + "dp-hdpi")
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val activity = Robolectric.buildActivity(MainActivity::class.java, intent).setup().get()
        activity.setContent { harness.Content() }
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        ui.settle()
        return activity
    }

    /** A hardware chord the way a real key arrives: the decor view hands it to the window callback. */
    fun chord(activity: MainActivity, keyCode: Int, shift: Boolean = false) {
        var meta = KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON
        if (shift) meta = meta or KeyEvent.META_SHIFT_ON or KeyEvent.META_SHIFT_LEFT_ON
        val decor = activity.window.decorView
        decor.dispatchKeyEvent(KeyEvent(0L, 0L, KeyEvent.ACTION_DOWN, keyCode, 0, meta))
        decor.dispatchKeyEvent(KeyEvent(0L, 0L, KeyEvent.ACTION_UP, keyCode, 0, meta))
        ui.settle()
    }

    /** System bar insets in dp, as an edge-to-edge window receives them. */
    fun applySystemBars(activity: MainActivity, topDp: Int, bottomDp: Int) {
        val density = activity.resources.displayMetrics.density
        val insets = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, (topDp * density).toInt(), 0, 0))
            .setInsets(WindowInsetsCompat.Type.navigationBars(), Insets.of(0, 0, 0, (bottomDp * density).toInt()))
            .build()
        ViewCompat.dispatchApplyWindowInsets(activity.window.decorView, insets)
        ui.settle()
    }

    private fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun nodes(): List<SemanticsNode> = ui.rootViews().flatMap { root ->
        composeRoots(root).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    private fun labels(node: SemanticsNode): List<String> =
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    /** Window bounds, in dp, of the first node whose label equals [label]. */
    fun boundsDp(label: String): RectF {
        val node = nodes().firstOrNull { label in labels(it) } ?: throw AssertionError("No node labelled '$label'")
        val density = node.layoutInfo.density.density
        val r = node.boundsInWindow
        return RectF(r.left / density, r.top / density, r.right / density, r.bottom / density)
    }

    /** Gives the first node labelled [label] input focus, as a tap on a text field would. */
    fun focus(label: String) {
        val node = nodes().firstOrNull { label in labels(it) && it.config.getOrNull(SemanticsActions.RequestFocus) != null }
            ?: throw AssertionError("No focusable node labelled '$label'")
        node.config[SemanticsActions.RequestFocus].action!!.invoke()
        ui.settle()
    }
}
