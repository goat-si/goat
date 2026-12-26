package si.goat.mobile.features.library.memory

import android.app.Dialog
import android.graphics.Bitmap
import android.os.Looper
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import java.io.ByteArrayOutputStream
import java.time.Duration
import org.junit.After
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowDialog
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.BotLibraryContent
import si.goat.mobile.features.bots.BotLibraryFile
import si.goat.mobile.features.bots.BotLibraryListing
import si.goat.mobile.features.bots.GoatBotLibraryClient

/** P0-10: a picture in GOAT Bot's library opens in the zoomable full-screen viewer, where it can also be shared. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w400dp-h800dp-mdpi")
class BotLibraryImageViewerTest {
    private var controller: ActivityController<ComponentActivity>? = null

    @After
    fun tearDown() {
        ShadowDialog.getLatestDialog()?.dismiss()
        controller?.pause()?.stop()?.destroy()
        shadowOf(Looper.getMainLooper()).idle()
    }

    @Test
    fun tappingAPictureOpensTheZoomableViewer() {
        val png = ByteArrayOutputStream().also { out ->
            Bitmap.createBitmap(48, 32, Bitmap.Config.ARGB_8888).apply { eraseColor(0xFF336699.toInt()) }
                .compress(Bitmap.CompressFormat.PNG, 100, out)
        }.toByteArray()
        val client = object : GoatBotLibraryClient {
            override suspend fun listBotLibraryFiles(environmentId: String) =
                BotLibraryListing(listOf(BotLibraryFile("media/photo.png", png.size.toLong(), System.currentTimeMillis())))

            override suspend fun readBotLibraryFile(environmentId: String, relativePath: String) = BotLibraryContent("image/png", png)
        }
        controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller!!.get()
        activity.setContent { GoatNativeTheme(darkTheme = false) { BotLibrary(client, "env-1", connected = true) } }
        settle()

        val row = awaitUntil("the library lists the picture") {
            nodes(activity.window.decorView).firstOrNull { node ->
                node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty().any { it == "Open photo.png" }
            }
        }
        tap(activity.window.decorView, row.boundsInWindow.center.x, row.boundsInWindow.center.y)
        settle()

        // The picture decodes off the main thread before the viewer opens.
        var labels: List<String> = emptyList()
        val dialog: Dialog = awaitUntil("the zoomable viewer opens") {
            ShadowDialog.getLatestDialog()?.takeIf { dialog ->
                labels = nodes(dialog.window!!.decorView).flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
                labels.contains("Image viewer")
            }
        }
        assertNotNull(dialog)
        assertTrue("the viewer offers sharing: $labels", labels.any { it.contains("Share", ignoreCase = true) })
    }

    /**
     * Bounded wait (10 s) for work that finishes off the main thread. The looper's clock moves one 16 ms frame per 16 ms of real
     * time, so a fast machine cannot run the screen's own timers past that work.
     */
    private fun <T : Any> awaitUntil(what: String, probe: () -> T?): T {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (true) {
            probe()?.let { return it }
            if (System.nanoTime() > deadline) throw AssertionError("$what: never happened")
            val nextFrame = System.nanoTime() + 16_000_000L
            while (System.nanoTime() < nextFrame) Unit
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
    }

    private fun settle() = repeat(8) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(200)) }

    private fun tap(root: View, x: Float, y: Float) {
        val down = SystemClock.uptimeMillis()
        for ((action, at) in listOf(MotionEvent.ACTION_DOWN to down, MotionEvent.ACTION_UP to down + 40)) {
            val event = MotionEvent.obtain(down, at, action, x, y, 0).apply { source = InputDevice.SOURCE_TOUCHSCREEN }
            root.dispatchTouchEvent(event)
            event.recycle()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(16))
        }
    }

    private fun nodes(root: View): List<SemanticsNode> {
        val owners = mutableListOf<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) owners += view
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        walk(root)
        return owners.flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    }
}
