package si.goat.mobile.contactsheet

import android.content.Context
import android.content.res.Resources
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.material3.Text
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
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
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.designsystem.components.GoatHapticCue
import si.goat.mobile.designsystem.components.ProvideGoatHaptics
import si.goat.mobile.designsystem.components.RecordingGoatHapticEngine
import si.goat.mobile.features.threads.list.ProcessThreadsTabFilter
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.GoatWorkspaceApp

/**
 * Headless Robolectric verification and Light/Dark app-shell PNG captures for Threads Part B1:
 * Priority + shelves, nested launch groups, flat Android rows, PR route gating (N2-08), Priority
 * seam gating, search exact-title promotion + excerpt, Show more / Load failed · Retry footer,
 * and pull-to-refresh indicator + light haptic. Captures land in build/outputs/a2-threads/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadsListB1RenderTest {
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
    fun threadsListB1BehaviorGatingAndLightDarkCaptures() {
        outputDir.mkdirs()
        verifyPrControlPrioritySeamAndPullRefreshHaptic()
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            capturePopulatedShelvesInShell(theme)
            captureSearchResultInShell(theme)
            capturePagingFooterStatesInShell(theme)
            capturePullToRefreshInShell(theme)
        }
        val expected = listOf(
            "13-b1-populated-shelves-light.png",
            "13-b1-populated-shelves-dark.png",
            "14-b1-search-result-light.png",
            "14-b1-search-result-dark.png",
            "15a-b1-show-more-light.png",
            "15a-b1-show-more-dark.png",
            "15b-b1-load-failed-light.png",
            "15b-b1-load-failed-dark.png",
            "16-b1-pull-to-refresh-light.png",
            "16-b1-pull-to-refresh-dark.png",
        )
        expected.forEach { name ->
            val file = File(outputDir, name)
            assertTrue("Expected capture ${file.path} to exist and be non-empty", file.isFile && file.length() > 0)
        }
    }

    private fun verifyPrControlPrioritySeamAndPullRefreshHaptic() {
        clearPersistedFilters()
        val preview = PreviewGoatCoreClient()

        // 1. Unregistered PullRequest route MUST hide the PR button (pass-3 N2-08).
        val closedNav = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val closedHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(closedNav) {
                    ThreadsScreen(coreClient = preview, onOpenPairing = {}, onOpenThread = {})
                }
            }
        }
        closedHost.pump(25)
        ui.assertShows("Priority (2)")
        ui.assertShows("Approval")
        assertFalse(
            "Unregistered PullRequest route must hide PR button",
            ui.describeClickables().contains("Open #6423 pull request open"),
        )
        closedHost.close()

        // 2. Registered PullRequest route exposes the interactive PR button and navigates on tap.
        var openedPr: GoatRoute.PullRequest? = null
        val openRegistry = GoatDestinationRegistry().apply {
            register(GoatRouteName.PullRequest) { route ->
                openedPr = route as GoatRoute.PullRequest
                Text("PR detail screen")
            }
        }
        val openNav = GoatNavigator(GoatNavigationState(), openRegistry)
        val openHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(openNav) {
                    ThreadsScreen(coreClient = preview, onOpenPairing = {}, onOpenThread = {})
                }
            }
        }
        openHost.pump(25)
        openHost.click("Open #6423 pull request open")
        ui.assertShows("PR detail screen")
        assertEquals(6423, openedPr?.number)
        openHost.close()

        // 3. Client WITHOUT ThreadsListClient seam hides Priority actions menu button.
        val noSeamClient = object : GoatCoreClient by preview {}
        val noSeamHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(closedNav) {
                    ThreadsScreen(coreClient = noSeamClient, onOpenPairing = {}, onOpenThread = {})
                }
            }
        }
        noSeamHost.pump(25)
        ui.assertShows("Priority (2)")
        assertFalse(
            "Missing ThreadsListClient seam must hide Priority actions menu",
            ui.describeClickables().contains("Priority actions"),
        )
        noSeamHost.close()

        // 4. Pull-to-refresh drag inside real GoatWorkspaceApp dispatches LIGHT_TAP haptic and calls refreshWorkspace().
        val recorder = RecordingGoatHapticEngine()
        var refreshCalls = 0
        val refreshGate = CompletableDeferred<CoreActionResult>()
        val refreshClient = object : GoatCoreClient by preview, ThreadsTerminalClient by preview, ThreadsListClient by preview {
            override suspend fun refreshWorkspace(): CoreActionResult {
                refreshCalls++
                return refreshGate.await()
            }
        }
        val hapticHost = mountDeterministic {
            ProvideGoatHaptics(engine = recorder) {
                GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                    GoatWorkspaceApp(coreClient = refreshClient, isPreviewDemoActive = true)
                }
            }
        }
        hapticHost.pump(25)
        hapticHost.click("Threads")
        hapticHost.pullDownList()
        assertEquals("Pull-to-refresh must call refreshWorkspace()", 1, refreshCalls)
        assertTrue(
            "Pull-to-refresh must dispatch LIGHT_TAP haptic on start",
            GoatHapticCue.LIGHT_TAP in recorder.dispatchedCues,
        )
        refreshGate.complete(CoreActionResult.Accepted)
        hapticHost.close()
    }

    private fun capturePopulatedShelvesInShell(theme: AppThemeMode) {
        clearPersistedFilters()
        val client = ThreadsListB1RenderFixtures.buildPopulatedShelvesClient()
        runBlocking { client.updateAppTheme(theme) }
        val host = mountDeterministic {
            GoatNativeTheme(darkTheme = theme == AppThemeMode.DARK, dynamicColor = false) {
                GoatWorkspaceApp(coreClient = client, isPreviewDemoActive = true)
            }
        }
        host.pump(30)
        host.click("Threads")
        ui.assertShows("Priority (2)")
        ui.assertShows("Threads")
        ui.assertShows("Working (1)")
        ui.assertShows("Snoozed (1)")
        ui.assertShows("Settled (1)")
        host.click("1 working thread")
        host.click("1 snoozed thread")
        host.click("Settled (1)")
        ui.assertShows("Woke")
        ui.assertShows("Today 18:00")
        // The snoozed slim row retains its project origin on the second line.
        ui.assertShows("goat-docs")
        ui.assertShows("Archived, restores on open")
        ui.assertShows("2 threads")

        writeShellPng("13-b1-populated-shelves", theme)
        host.close()
    }

    private fun captureSearchResultInShell(theme: AppThemeMode) {
        clearPersistedFilters()
        val client = ThreadsListB1RenderFixtures.buildSearchPromotionClient()
        runBlocking { client.updateAppTheme(theme) }
        val host = mountDeterministic {
            GoatNativeTheme(darkTheme = theme == AppThemeMode.DARK, dynamicColor = false) {
                GoatWorkspaceApp(coreClient = client, isPreviewDemoActive = true)
            }
        }
        host.pump(25)
        host.click("Threads")
        host.click("Search threads")
        setSearchText("relay")
        host.pump(30)
        ui.assertShows("Relay")
        ui.assertShows("Pen relay reconnect jitter investigation")
        ui.assertShows("Mobile transport stability notes")

        writeShellPng("14-b1-search-result", theme)
        host.close()
    }

    private fun capturePagingFooterStatesInShell(theme: AppThemeMode) {
        clearPersistedFilters()
        val client = ThreadsListB1RenderFixtures.buildPagingClient(failLoadMore = true)
        runBlocking { client.updateAppTheme(theme) }
        val host = mountDeterministic {
            GoatNativeTheme(darkTheme = theme == AppThemeMode.DARK, dynamicColor = false) {
                GoatWorkspaceApp(coreClient = client, isPreviewDemoActive = true)
            }
        }
        host.pump(30)
        host.click("Threads")
        ui.assertShows("Show more (5)")
        writeShellPng("15a-b1-show-more", theme)

        host.click("Show more (5)")
        ui.assertShows("Load failed · Retry")
        writeShellPng("15b-b1-load-failed", theme)
        host.close()
    }

    private fun capturePullToRefreshInShell(theme: AppThemeMode) {
        clearPersistedFilters()
        val gate = CompletableDeferred<CoreActionResult>()
        val base = PreviewGoatCoreClient()
        runBlocking { base.updateAppTheme(theme) }
        val client = object : GoatCoreClient by base, ThreadsTerminalClient by base, ThreadsListClient by base {
            override suspend fun refreshWorkspace(): CoreActionResult = gate.await()
        }
        val host = mountDeterministic {
            GoatNativeTheme(darkTheme = theme == AppThemeMode.DARK, dynamicColor = false) {
                GoatWorkspaceApp(coreClient = client, isPreviewDemoActive = true)
            }
        }
        host.pump(25)
        host.click("Threads")
        host.pullDownList()
        ui.assertShows("Priority (2)")
        writeShellPng("16-b1-pull-to-refresh", theme)
        gate.complete(CoreActionResult.Accepted)
        host.close()
    }

    private fun writeShellPng(name: String, theme: AppThemeMode) {
        val suffix = theme.name.lowercase()
        val metrics = Resources.getSystem().displayMetrics
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File(outputDir, "$name-$suffix.png"))
        ShadowTrace.reset()
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun setSearchText(value: String) {
        fun findRoots(view: View): List<ViewRootForTest> = when (view) {
            is ViewRootForTest -> listOf(view)
            is ViewGroup -> (0 until view.childCount).flatMap { findRoots(view.getChildAt(it)) }
            else -> emptyList()
        }
        val nodes = ui.rootViews().flatMap { root ->
            findRoots(root).flatMap { owner ->
                owner.measureAndLayoutForTest()
                owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
            }
        }
        val target = nodes.firstOrNull { node ->
            node.config.getOrNull(SemanticsActions.SetText)?.action != null &&
                "Search threads" in ui.labelsOf(node)
        } ?: throw AssertionError("No editable node labelled 'Search threads'")
        val handled = target.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(value))
        assertTrue("SetText on 'Search threads' was not handled", handled)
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

        fun pullDownList() {
            val metrics = Resources.getSystem().displayMetrics
            val root = controller.get().window.decorView
            val x = metrics.widthPixels * 0.5f
            val startY = metrics.heightPixels * 0.32f
            val endY = metrics.heightPixels * 0.78f
            val downTime = SystemClock.uptimeMillis()
            root.dispatchTouchEvent(MotionEvent.obtain(downTime, downTime, MotionEvent.ACTION_DOWN, x, startY, 0))
            pump(2)
            for (step in 1..12) {
                val y = startY + (endY - startY) * (step / 12f)
                root.dispatchTouchEvent(
                    MotionEvent.obtain(downTime, downTime + step * 16L, MotionEvent.ACTION_MOVE, x, y, 0),
                )
                pump(1)
            }
            root.dispatchTouchEvent(MotionEvent.obtain(downTime, downTime + 220L, MotionEvent.ACTION_UP, x, endY, 0))
            pump(20)
        }

        fun close() {
            scope.cancel()
            controller.pause().stop().destroy()
            removeWindowsExcept(keep = null)
        }
    }
}
