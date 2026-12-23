package si.goat.mobile.gallery

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.runtime.Composable
import androidx.compose.runtime.key
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import java.io.File
import java.time.Duration
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Hosts one composable at a time inside a Robolectric [ComponentActivity] (native graphics) so the
 * component gallery can render PNGs and the semantics tests can read the merged semantics tree
 * without the Compose UI test artifacts (the app adds no test dependency).
 */
internal class ComponentHost : AutoCloseable {
    init {
        // One frame per 16 ms. Without it an endless animation asks for the next frame at once, and idle() never returns.
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(FRAME_MS))
    }


    private val controller: ActivityController<ComponentActivity> =
        Robolectric.buildActivity(ComponentActivity::class.java).setup()
    val activity: ComponentActivity get() = controller.get()

    private var contentHeightPx = 0
    private var generation = 0

    /**
     * Shows [content] in [GoatNativeTheme] on the theme's screen colour and lets frames settle.
     * Each call gets fresh nodes (keyed by a generation), so the size callback fires even when the
     * new content measures the same as the last one (the same screen in the other theme).
     */
    fun show(darkTheme: Boolean, content: @Composable () -> Unit) {
        contentHeightPx = 0
        val showGeneration = ++generation
        activity.setContent {
            key(showGeneration) {
                GoatNativeTheme(darkTheme = darkTheme) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .wrapContentHeight()
                        .background(GoatTheme.colors.screen)
                        .onGloballyPositioned { contentHeightPx = it.size.height },
                ) {
                    content()
                }
                }
            }
        }
        settle()
    }

    fun settle(millis: Long = 800) {
        val looper = shadowOf(Looper.getMainLooper())
        repeat((millis / FRAME_MS).toInt()) { looper.idleFor(Duration.ofMillis(FRAME_MS)) }
        looper.idle()
    }

    /** Renders the activity window, cropped to the height the shown content measured. */
    fun renderContent(): Bitmap {
        val root = activity.window.decorView
        val full = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888)
        root.draw(Canvas(full))
        val location = IntArray(2)
        composeView().getLocationInWindow(location)
        val top = location[1].coerceIn(0, full.height - 1)
        val height = contentHeightPx.coerceIn(1, full.height - top)
        return Bitmap.createBitmap(full, 0, top, full.width, height)
    }

    private fun composeView(): View = composeRoots(activity.window.decorView).first() as View

    private fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    /** All semantics nodes of the shown content, merged the way TalkBack reads them by default. */
    @OptIn(ExperimentalComposeUiApi::class)
    fun nodes(merged: Boolean = true): List<SemanticsNode> =
        composeRoots(activity.window.decorView).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = merged)
        }

    val density: Float get() = activity.resources.displayMetrics.density

    /** Delivers window insets to the Compose view the way the system does, then lets frames settle. */
    fun dispatchInsets(insets: WindowInsetsCompat) {
        ViewCompat.dispatchApplyWindowInsets(composeView(), insets)
        settle(200)
    }

    /** The EditorInfo the focused text field hands the keyboard, or null without an input session. */
    fun focusedEditorInfo(): EditorInfo? {
        val info = EditorInfo()
        return composeView().onCreateInputConnection(info)?.let { info }
    }

    /** Merged semantics nodes of every window the app shows (the activity plus popups and dialogs). */
    @OptIn(ExperimentalComposeUiApi::class)
    fun windowNodes(): List<SemanticsNode> {
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        val views = global.getDeclaredField("mViews").apply { isAccessible = true }
        @Suppress("UNCHECKED_CAST")
        val roots = (views.get(instance) as List<View>).toList()
            .filter { it.isAttachedToWindow && it.visibility == View.VISIBLE && it.width > 0 }
        return roots.flatMap { composeRoots(it) }.flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    /** Height of the last shown content in dp, as its wrapping box measured it. */
    val contentHeightDp: Float get() = contentHeightPx / density

    override fun close() {
        controller.pause().stop().destroy()
    }

    companion object {
        private const val FRAME_MS = 16L

        fun writePng(bitmap: Bitmap, file: File) {
            file.parentFile?.mkdirs()
            file.outputStream().use { out ->
                check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, out)) { "PNG encode failed: $file" }
            }
        }
    }
}
