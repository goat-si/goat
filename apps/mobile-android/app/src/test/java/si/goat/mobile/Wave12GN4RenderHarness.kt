package si.goat.mobile

import android.app.Activity
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.os.Looper
import android.provider.Settings
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.Assert.assertTrue
import org.junit.Assume
import org.robolectric.Robolectric
import org.robolectric.Shadows.shadowOf
import org.robolectric.shadows.ShadowSystemClock
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.workspace.registerWorkspaceDestinations

/**
 * Shared Robolectric headless render harness for Wave 12G N4 PR evidence.
 * Uses the same WindowManagerGlobal multi-window compositing and semantics-driven stepping as
 * `testPreviewDebug/.../contactsheet/ComposeWindowDriver.kt`. Gated on `W12G_RENDER_DIR`.
 */
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
internal object Wave12GN4RenderHarness {
    private const val FRAME_MS = 50L

    fun requireRenderDir(): File {
        val outDir = System.getenv("W12G_RENDER_DIR")?.takeIf { it.isNotBlank() }?.let(::File)
        Assume.assumeTrue("set W12G_RENDER_DIR to write headless renders", outDir != null)
        outDir!!.mkdirs()
        Dispatchers.resetMain()
        val resolver = ApplicationProvider.getApplicationContext<Context>().contentResolver
        Settings.Global.putFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 0f)
        resolver.notifyChange(Settings.Global.getUriFor(Settings.Global.ANIMATOR_DURATION_SCALE), null)
        return outDir
    }

    fun workspaceNavigator(coreClient: GoatCoreClient = PreviewGoatCoreClient()): GoatNavigator {
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = coreClient,
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = true,
                lastOpenedThreadId = { "thread-m3b" },
            )
        }
        return GoatNavigator(GoatNavigationState(), registry, onUnregisteredRoute = {})
    }

    fun settle(millis: Long = 500L) {
        val looper = shadowOf(Looper.getMainLooper())
        val steps = (millis / FRAME_MS).toInt().coerceAtLeast(1)
        repeat(steps) {
            ShadowSystemClock.advanceBy(Duration.ofMillis(FRAME_MS))
            drainLooperBounded(looper, maxTasks = 80)
        }
        drainLooperBounded(looper, maxTasks = 80)
    }

    private fun drainLooperBounded(looper: org.robolectric.shadows.ShadowLooper, maxTasks: Int) {
        repeat(maxTasks) {
            if (looper.isIdle) return
            looper.runOneTask()
        }
    }

    fun renderLightAndDark(
        outDir: File,
        stem: String,
        clearInitialFocus: Boolean = true,
        afterSettle: (Wave12GN4RenderDriver.() -> Unit)? = null,
        contentFactory: () -> (@Composable () -> Unit),
    ) {
        listOf(false to "light", true to "dark").forEach { (dark, suffix) ->
            val resolver = ApplicationProvider.getApplicationContext<Context>().contentResolver
            Settings.Global.putFloat(resolver, Settings.Global.ANIMATOR_DURATION_SCALE, 0f)
            val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
            val activity = controller.get()
            val driver = Wave12GN4RenderDriver(activity)
            try {
                val content = contentFactory()
                activity.setContent {
                    GoatNativeTheme(darkTheme = dark) {
                        Surface(
                            modifier = Modifier.fillMaxSize(),
                            color = GoatTheme.colors.screen,
                        ) {
                            content()
                        }
                    }
                }
                settle()
                if (clearInitialFocus) {
                    activity.window.decorView.findFocus()?.clearFocus()
                    settle(200L)
                }
                afterSettle?.invoke(driver)
                // Measure secondary windows (e.g. Compose PopupLayout) first so their onSizeChanged /
                // canCalculatePosition state flips, then run frames so recomposition & transitions settle.
                driver.measureAll()
                settle(300L)
                driver.measureAll()
                val bitmap = driver.captureAllWindows()
                try {
                    assertNotBlank(bitmap, "$stem-$suffix")
                    val file = File(outDir, "w12g-n4-$stem-$suffix.png")
                    file.outputStream().use { out ->
                        assertTrue("PNG encode failed: $file", bitmap.compress(Bitmap.CompressFormat.PNG, 100, out))
                    }
                    assertTrue("Empty PNG written: $file", file.length() > 0L)
                } finally {
                    bitmap.recycle()
                }
            } finally {
                controller.pause().stop().destroy()
                settle(200L)
            }
        }
    }

    fun renderRouteLightAndDark(
        outDir: File,
        stem: String,
        route: GoatRoute,
        coreClientFactory: () -> GoatCoreClient = { PreviewGoatCoreClient() },
        clearInitialFocus: Boolean = true,
        afterSettle: (Wave12GN4RenderDriver.() -> Unit)? = null,
    ) {
        renderLightAndDark(
            outDir = outDir,
            stem = stem,
            clearInitialFocus = clearInitialFocus,
            afterSettle = afterSettle,
        ) {
            val client = coreClientFactory()
            val navigator = workspaceNavigator(client)
            assertTrue("Route ${route.name.rnName} must be registered", navigator.navigate(route))
            val content: @Composable () -> Unit = {
                GoatNavigationHost(navigator = navigator) {}
            }
            content
        }
    }

    private fun assertNotBlank(bitmap: Bitmap, label: String) {
        val sampleX = listOf(16, bitmap.width / 4, bitmap.width / 2, (bitmap.width * 3) / 4)
        val stepY = (bitmap.height / 24).coerceAtLeast(1)
        val first = bitmap.getPixel(sampleX.first(), 16)
        var distinct = false
        outer@ for (y in 16 until bitmap.height step stepY) {
            for (x in sampleX) {
                if (bitmap.getPixel(x, y) != first) {
                    distinct = true
                    break@outer
                }
            }
        }
        assertTrue("Rendered bitmap '$label' appears completely blank/solid", distinct)
    }
}

@OptIn(ExperimentalComposeUiApi::class)
internal class Wave12GN4RenderDriver(private val activity: Activity) {

    @Suppress("UNCHECKED_CAST")
    fun rootViews(): List<View> {
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
        return views.toList().filter { it.isAttachedToWindow && it.visibility == View.VISIBLE && it.width > 0 && it.height > 0 }
    }

    private fun composeRoots(view: View): List<ViewRootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    fun measureAll() {
        rootViews().forEach { root ->
            composeRoots(root).forEach { it.measureAndLayoutForTest() }
        }
    }

    private fun nodesByWindow(): List<List<SemanticsNode>> = rootViews().map { root ->
        composeRoots(root).flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    private fun labelsOf(node: SemanticsNode): List<String> {
        val text = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        val description = node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        return text + description
    }

    private fun isClickable(node: SemanticsNode): Boolean =
        node.config.getOrNull(SemanticsActions.OnClick)?.action != null

    fun click(label: String, occurrence: Int = 0) {
        val matches = nodesByWindow().asReversed().asSequence()
            .map { window ->
                window.filter {
                    isClickable(it) &&
                        SemanticsProperties.EditableText !in it.config &&
                        label in labelsOf(it)
                }
            }
            .firstOrNull { it.isNotEmpty() }
            ?: throw AssertionError("No clickable node labelled '$label'. Available:\n${describeAll()}")
        val node = matches.sortedWith(compareBy({ it.boundsInRoot.top }, { it.boundsInRoot.left }))
            .getOrNull(occurrence)
            ?: throw AssertionError("Only ${matches.size} nodes labelled '$label', wanted #$occurrence")
        assertTrue("Click on '$label' was not handled", node.config[SemanticsActions.OnClick].action!!.invoke())
        Wave12GN4RenderHarness.settle()
    }

    fun expandTopmostSheet() {
        val node = nodesByWindow().asReversed().asSequence()
            .flatMap { it.asSequence() }
            .firstOrNull { it.config.getOrNull(SemanticsActions.Expand)?.action != null }
            ?: return
        node.config[SemanticsActions.Expand].action!!.invoke()
        Wave12GN4RenderHarness.settle()
    }

    fun scrollVerticalBy(dyPx: Float) {
        val node = nodesByWindow().asReversed().asSequence()
            .flatMap { it.asSequence() }
            .firstOrNull { it.config.getOrNull(SemanticsActions.ScrollBy)?.action != null }
            ?: throw AssertionError("No scrollable node found. Available:\n${describeAll()}")
        assertTrue("ScrollBy($dyPx) failed", node.config[SemanticsActions.ScrollBy].action!!.invoke(0f, dyPx))
        Wave12GN4RenderHarness.settle(300L)
    }

    fun assertShows(substring: String) {
        repeat(5) {
            val found = nodesByWindow().flatten().any { node -> labelsOf(node).any { it.contains(substring) } }
            if (found) return
            Wave12GN4RenderHarness.settle(400L)
        }
        throw AssertionError("'$substring' not found on screen. Available:\n${describeAll()}")
    }

    private fun describeAll(): String = nodesByWindow().withIndex().joinToString("\n") { (idx, nodes) ->
        "window $idx: " + nodes.flatMap(::labelsOf).distinct().take(40).joinToString(" | ")
    }

    fun captureAllWindows(): Bitmap {
        val decor = activity.window.decorView
        val width = decor.width
        val height = decor.height
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.drawColor(Color.BLACK)
        val location = IntArray(2)
        rootViews().forEach { view ->
            val params = view.layoutParams as? WindowManager.LayoutParams
            if (view !== decor && params != null && (params.flags and WindowManager.LayoutParams.FLAG_DIM_BEHIND) != 0) {
                canvas.drawColor(Color.argb((params.dimAmount * 255).toInt(), 0, 0, 0))
            }
            view.getLocationOnScreen(location)
            val maxDx = (width - view.width).coerceAtLeast(0).toFloat()
            val maxDy = (height - view.height).coerceAtLeast(0).toFloat()
            val dx: Float
            val dy: Float
            if (view === decor) {
                dx = 0f
                dy = 0f
            } else if (location[0] != 0 || location[1] != 0) {
                dx = location[0].toFloat().coerceIn(0f, maxDx)
                dy = location[1].toFloat().coerceIn(0f, maxDy)
            } else if (params != null && (params.x != 0 || params.y != 0)) {
                dx = params.x.toFloat().coerceIn(0f, maxDx)
                dy = params.y.toFloat().coerceIn(0f, maxDy)
            } else {
                dx = if (view.width < width) (width - view.width) / 2f else 0f
                dy = if (view.height < height) (height - view.height) / 2f else 0f
            }
            canvas.save()
            canvas.translate(dx, dy)
            view.draw(canvas)
            canvas.restore()
        }
        return bitmap
    }
}
