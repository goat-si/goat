package si.goat.mobile.contactsheet

import android.content.Context
import android.content.res.Resources
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.os.SystemClock
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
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
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowTrace
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.features.threads.list.ProcessThreadsTabFilter
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.GoatWorkspaceApp

/**
 * Headless Robolectric interaction verification and Light/Dark in-shell PNG captures for Threads
 * Part B2: revealed left-swipe tray (and right-swipe no-op), long-press menu with submenus,
 * prefilled Rename dialog with empty-title rejection, destructive Delete confirmation, Android
 * Custom snooze dialog, and floating Undo notice with live restore.
 * Captures land in build/outputs/a2-threads/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadsListB2RenderTest {
    private val ui = ComposeWindowDriver()
    private val outputDir = File("build/outputs/a2-threads")

    private fun removeWindowsExcept(keep: View?) {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().filter { it !== keep }.forEach { runCatching { remove.invoke(global, it, true) } }
    }

    private fun clearPersistedFilters() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        context.getSharedPreferences("goat.fleet.ui", Context.MODE_PRIVATE).edit().clear().commit()
        context.getSharedPreferences(ThreadsFilterStore.PREFS_NAME, Context.MODE_PRIVATE).edit().clear().commit()
        ProcessThreadsTabFilter.resetForTests()
    }

    @After
    fun tearDown() {
        removeWindowsExcept(keep = null)
        clearPersistedFilters()
        ShadowTrace.reset()
    }

    @Test
    fun threadsListB2InteractionsAndLightDarkCaptures() {
        outputDir.mkdirs()
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            captureAndVerifyTheme(theme)
        }
        val expected = listOf(
            "17-b2-revealed-swipe-light.png",
            "17-b2-revealed-swipe-dark.png",
            "18-b2-long-press-menu-light.png",
            "18-b2-long-press-menu-dark.png",
            "19-b2-rename-dialog-light.png",
            "19-b2-rename-dialog-dark.png",
            "20-b2-delete-confirm-light.png",
            "20-b2-delete-confirm-dark.png",
            "21-b2-custom-snooze-light.png",
            "21-b2-custom-snooze-dark.png",
            "22-b2-undo-notice-light.png",
            "22-b2-undo-notice-dark.png",
        )
        expected.forEach { name ->
            val file = File(outputDir, name)
            assertTrue("Expected capture ${file.path} to exist and be non-empty", file.isFile && file.length() > 0)
        }
    }

    private fun captureAndVerifyTheme(theme: AppThemeMode) {
        clearPersistedFilters()
        val client = PreviewGoatCoreClient()
        runBlocking { client.updateAppTheme(theme) }
        val targetTitle = client.workspace.value.threads.first { it.id == "thread-pen-relay" }.title

        val host = mountDeterministic {
            GoatNativeTheme(darkTheme = theme == AppThemeMode.DARK, dynamicColor = false) {
                GoatWorkspaceApp(coreClient = client, isPreviewDemoActive = true)
            }
        }
        host.pump(30)
        host.click("Threads")
        ui.assertShows(targetTitle)

        // 1. Right swipe does nothing; partial left swipe reveals Settle + Snooze.
        val rowBounds = findRowBounds(targetTitle)
        host.horizontalDrag(
            y = (rowBounds.top + rowBounds.bottom) * 0.5f,
            startX = rowBounds.left + rowBounds.width * 0.15f,
            endX = rowBounds.left + rowBounds.width * 0.65f,
        )
        assertFalse(
            "Right swipe must not reveal swipe actions",
            ui.describeClickables().contains("Settle $targetTitle"),
        )

        host.horizontalDrag(
            y = (rowBounds.top + rowBounds.bottom) * 0.5f,
            startX = rowBounds.right - 32f,
            endX = rowBounds.right - 260f,
        )
        ui.assertShows("Settle")
        ui.assertShows("Snooze")
        writeShellPng("17-b2-revealed-swipe", theme)

        // 2. Long-press opens context menu in RN order with submenus.
        host.longClick(targetTitle)
        ui.assertShows("Copy thread")
        ui.assertShows("Settle")
        ui.assertShows("Snooze")
        ui.assertShows("Rename")
        ui.assertShows("Auto-settle behavior")
        ui.assertShows("Archive")
        ui.assertShows("Delete")
        // Re-pump after assertShows triggers PopupLayout.onSizeChanged -> canCalculatePosition = true.
        host.pump(25)
        allNodes()
        host.pump(10)
        writeShellPng("18-b2-long-press-menu", theme)

        // 3. Rename dialog: prefilled, rejects empty, then closes cleanly on Cancel.
        host.click("Rename")
        ui.assertShows("Rename thread")
        host.pump(15)
        writeShellPng("19-b2-rename-dialog", theme)
        setEditableText("Rename thread title", "   ")
        host.pump(10)
        host.click("Rename")
        ui.assertShows("Thread title cannot be empty.")
        host.click("Cancel")

        // 4. Delete confirmation dialog: destructive confirmation required before deleting.
        host.longClick(targetTitle)
        host.click("Delete")
        ui.assertShows("Delete thread?")
        ui.assertShows("Recently deleted")
        host.pump(15)
        writeShellPng("20-b2-delete-confirm", theme)
        host.click("Cancel")
        assertTrue(client.workspace.value.threads.any { it.id == "thread-pen-relay" })

        // 5. Custom snooze dialog via Snooze -> Custom… submenu.
        host.longClick(targetTitle)
        host.click("Snooze")
        ui.assertShows("Custom…")
        host.click("Custom…")
        ui.assertShows("Custom snooze")
        ui.assertShows("Date and time")
        ui.assertShows("Duration")
        host.pump(15)
        writeShellPng("21-b2-custom-snooze", theme)
        host.click("Cancel")

        // 6. Settle shows floating "Settled thread" undo notice and Undo restores the thread.
        host.longClick(targetTitle)
        host.click("Settle")
        ui.assertShows("Settled thread")
        ui.assertShows("Undo")
        host.pump(15)
        writeShellPng("22-b2-undo-notice", theme)
        host.click("Undo")
        assertFalse(client.threadsListMetadata.value["thread-pen-relay"]?.isSettled == true)

        host.close()
    }

    private fun writeShellPng(name: String, theme: AppThemeMode) {
        allNodes()
        val suffix = theme.name.lowercase()
        val metrics = Resources.getSystem().displayMetrics
        val bitmap = renderWindowsPositioned(metrics.widthPixels, metrics.heightPixels)
        ui.writePng(bitmap, File(outputDir, "$name-$suffix.png"))
        ShadowTrace.reset()
    }

    private fun renderWindowsPositioned(width: Int, height: Int): Bitmap {
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.drawColor(Color.BLACK)
        val location = IntArray(2)
        ui.rootViews().forEachIndexed { index, root ->
            val params = root.layoutParams as? WindowManager.LayoutParams
            val isDim = params != null && (params.flags and WindowManager.LayoutParams.FLAG_DIM_BEHIND) != 0
            if (isDim) {
                canvas.drawColor(Color.argb((params!!.dimAmount * 255).toInt(), 0, 0, 0))
            }
            root.getLocationOnScreen(location)
            var tx = location[0].toFloat()
            var ty = location[1].toFloat()
            if (index > 0 && tx == 0f && ty == 0f && params != null) {
                when {
                    params.x != 0 || params.y != 0 -> {
                        tx = params.x.toFloat().coerceIn(0f, (width - root.width).coerceAtLeast(0).toFloat())
                        ty = params.y.toFloat().coerceIn(0f, (height - root.height).coerceAtLeast(0).toFloat())
                    }
                    isDim || (params.gravity and Gravity.CENTER) == Gravity.CENTER -> {
                        tx = ((width - root.width) / 2f).coerceAtLeast(0f)
                        ty = ((height - root.height) / 2f).coerceAtLeast(0f)
                    }
                }
            }
            canvas.save()
            canvas.translate(tx, ty)
            root.draw(canvas)
            canvas.restore()
        }
        return bitmap
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun allNodes(): List<SemanticsNode> {
        fun findRoots(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { findRoots(view.getChildAt(it)) }
            else -> emptyList()
        }
        return ui.rootViews().flatMap { root ->
            findRoots(root).flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
            }
        }
    }

    private fun findRowBounds(title: String): Rect {
        val node = allNodes().firstOrNull { candidate ->
            candidate.config.getOrNull(SemanticsActions.OnLongClick)?.action != null &&
                ui.labelsOf(candidate).any { it.contains(title) }
        } ?: throw AssertionError("No long-clickable row containing '$title'")
        return node.boundsInWindow
    }

    private fun setEditableText(label: String, value: String) {
        val target = allNodes().firstOrNull { node ->
            node.config.getOrNull(SemanticsActions.SetText)?.action != null &&
                label in ui.labelsOf(node)
        } ?: throw AssertionError("No editable node labelled '$label'")
        val handled = target.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(value))
        assertTrue("SetText on '$label' was not handled", handled)
    }

    private fun mountDeterministic(content: @Composable () -> Unit): DeterministicHost {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val clock = BroadcastFrameClock()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + clock)
        val recomposer = Recomposer(scope.coroutineContext)
        scope.launch { recomposer.runRecomposeAndApplyChanges() }
        val view = ComposeView(controller.get())
        view.setParentCompositionContext(recomposer)
        view.setContent(content)
        controller.get().setContentView(view)
        return DeterministicHost(controller, clock, scope)
    }

    private inner class DeterministicHost(
        val controller: org.robolectric.android.controller.ActivityController<ComponentActivity>,
        val clock: BroadcastFrameClock,
        val scope: CoroutineScope,
    ) {
        private var frameNanos = System.nanoTime()

        fun pump(frames: Int = 25) {
            Snapshot.sendApplyNotifications()
            repeat(frames) {
                frameNanos += 16_000_000L
                clock.sendFrame(frameNanos)
                ui.settle(millis = 16)
            }
            ShadowTrace.reset()
        }

        fun click(label: String) {
            ui.click(label)
            pump(25)
        }

        fun longClick(titleContains: String) {
            val node = allNodes().firstOrNull { candidate ->
                candidate.config.getOrNull(SemanticsActions.OnLongClick)?.action != null &&
                    ui.labelsOf(candidate).any { it.contains(titleContains) }
            } ?: throw AssertionError("No long-clickable row containing '$titleContains'")
            val handled = node.config[SemanticsActions.OnLongClick].action!!.invoke()
            assertTrue("OnLongClick on '$titleContains' was not handled", handled)
            pump(25)
        }

        fun horizontalDrag(y: Float, startX: Float, endX: Float) {
            val root = controller.get().window.decorView
            val downTime = SystemClock.uptimeMillis()
            root.dispatchTouchEvent(MotionEvent.obtain(downTime, downTime, MotionEvent.ACTION_DOWN, startX, y, 0))
            pump(2)
            for (step in 1..12) {
                val x = startX + (endX - startX) * (step / 12f)
                root.dispatchTouchEvent(
                    MotionEvent.obtain(downTime, downTime + step * 16L, MotionEvent.ACTION_MOVE, x, y, 0),
                )
                pump(1)
            }
            root.dispatchTouchEvent(MotionEvent.obtain(downTime, downTime + 220L, MotionEvent.ACTION_UP, endX, y, 0))
            pump(20)
        }

        fun close() {
            scope.cancel()
            controller.pause().stop().destroy()
            removeWindowsExcept(keep = null)
        }
    }
}
