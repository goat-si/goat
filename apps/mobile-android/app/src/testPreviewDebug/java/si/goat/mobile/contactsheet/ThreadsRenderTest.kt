package si.goat.mobile.contactsheet

import android.content.Context
import android.content.Intent
import android.content.res.Resources
import android.view.View
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Column
import androidx.compose.material3.Text
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.platform.ComposeView
import androidx.test.core.app.ApplicationProvider
import java.io.File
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
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.FleetSelectionStore
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.features.threads.list.ProcessThreadsTabFilter
import si.goat.mobile.features.threads.list.ThreadsInlineSearchRow
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsTabHeaderTitle
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.GoatWorkspaceApp

/**
 * Headless Robolectric behavior verification and Light/Dark app-shell PNG captures for Threads
 * Part A (header, inline search, filter row, persistence across recreation, >8 projects sheet).
 * Captures land in build/outputs/a2-threads/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadsRenderTest {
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

    /**
     * One test method so Compose's process-wide recomposer stays bound to this test's Choreographer
     * (see WorkspaceNavigationRobolectricTest).
     */
    @Test
    fun threadsHeaderSearchFiltersPersistenceAndCaptures() {
        outputDir.mkdirs()
        verifyGatingAndSearchBackOrder()
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            captureAppShellStates(theme)
            captureProjectsSheetInAppShell(theme)
        }
        val expected = listOf(
            "01-header-resting-light.png",
            "01-header-resting-dark.png",
            "02-header-searching-light.png",
            "02-header-searching-dark.png",
            "03-filters-selected-light.png",
            "03-filters-selected-dark.png",
            "04-projects-sheet-light.png",
            "04-projects-sheet-dark.png",
        )
        expected.forEach { name ->
            val file = File(outputDir, name)
            assertTrue("Expected capture ${file.path} to exist and be non-empty", file.isFile && file.length() > 0)
        }
    }

    private fun mountDeterministic(
        content: @Composable () -> Unit,
    ): DeterministicHost {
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

        fun pump(frames: Int = 30) {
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

        fun close() {
            scope.cancel()
            controller.pause().stop().destroy()
            removeWindowsExcept(keep = null)
        }
    }

    private fun verifyGatingAndSearchBackOrder() {
        clearPersistedFilters()
        val navState = GoatNavigationState()
        val navigator = GoatNavigator(navState, GoatDestinationRegistry())

        var keyboardVisible = true
        var searchOpen by mutableStateOf(true)
        var query by mutableStateOf("relay")

        val host = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(navigator) {
                    Column {
                        ThreadsTabHeaderTitle(
                            connectionState = CoreConnectionState.Error("Timeout"),
                            isOffline = false,
                            isLoading = false,
                            hasMachines = true,
                        )
                        if (searchOpen) {
                            ThreadsInlineSearchRow(
                                query = query,
                                onQueryChange = { query = it },
                                onClear = { query = "" },
                                onCancelSearch = { searchOpen = false; query = "" },
                                isKeyboardVisible = { keyboardVisible },
                            )
                        }
                        ThreadsScreen(
                            coreClient = UnboundGoatCoreClient(),
                            onOpenPairing = {},
                            onOpenThread = {},
                        )
                    }
                }
            }
        }
        host.pump(20)
        // Connection pill shows status text, but tap target is hidden when SettingsEnvironments is unregistered.
        ui.assertShows("Hub unreachable")
        assertFalse(
            "Unregistered SettingsEnvironments must not expose a clickable tap target",
            ui.describeClickables().contains("Hub unreachable"),
        )
        // Zero-machines Pair machine pill is hidden when SettingsEnvironmentNew is unregistered.
        assertFalse(
            "Unregistered SettingsEnvironmentNew must hide Pair machine pill",
            ui.describeClickables().contains("Pair machine"),
        )

        // First Back while keyboard is visible dismisses keyboard and keeps search open.
        host.controller.get().onBackPressedDispatcher.onBackPressed()
        host.pump(10)
        assertTrue("First Back must keep search open while keyboard was visible", searchOpen)

        // Second Back after keyboard hides cancels search and clears query.
        keyboardVisible = false
        host.controller.get().onBackPressedDispatcher.onBackPressed()
        host.pump(10)
        assertFalse("Second Back must cancel search", searchOpen)
        assertEquals("", query)
        host.close()

        // When SettingsEnvironments IS registered, tapping the connection pill navigates to it.
        val registered = GoatDestinationRegistry().apply {
            register(GoatRouteName.SettingsEnvironments) { Text("Environments screen") }
        }
        val openNavigator = GoatNavigator(GoatNavigationState(), registered)
        val openHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(openNavigator) {
                    ThreadsTabHeaderTitle(
                        connectionState = CoreConnectionState.Error("Timeout"),
                        isOffline = false,
                        isLoading = false,
                        hasMachines = true,
                    )
                }
            }
        }
        openHost.pump(15)
        openHost.click("Hub unreachable")
        ui.assertShows("Environments screen")
        openHost.close()
    }

    private fun captureAppShellStates(theme: AppThemeMode) {
        clearPersistedFilters()
        val suffix = theme.name.lowercase()
        val metrics = Resources.getSystem().displayMetrics
        fun writeShot(name: String) {
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File(outputDir, "$name-$suffix.png"))
            ShadowTrace.reset()
        }

        // 1 & 2: Header resting and inline search inside real MainActivity debug demo launch.
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        runBlocking { controller.get().activeCoreClient.updateAppTheme(theme) }
        ui.settle(500)
        controller.get().window.decorView.findFocus()?.clearFocus()
        ui.settle(300)
        ShadowTrace.reset()

        ui.assertShows("GOAT")
        ui.assertShows("Search threads")
        ui.assertShows("All machines")
        ui.assertShows("Terminals 1")
        ui.assertShows("All projects")
        assertFalse(ui.describeClickables().contains("Group by project"))
        assertFalse(ui.describeClickables().contains("Owned agents only"))
        assertFalse(ui.describeClickables().contains("Reset thread filters"))
        writeShot("01-header-resting")

        // Toggle Terminals ON, then open Search -> opening Search resets Terminals to all.
        ui.click("Terminals, 1 running")
        assertFalse(ui.describeClickables().contains("Filter threads by project"))
        ui.click("Search threads")
        ui.assertShows("Cancel search")
        ui.assertShows("Filter threads by project")
        writeShot("02-header-searching")

        ui.click("Cancel search")
        ui.assertShows("Search threads")
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
        ShadowTrace.reset()

        // 3: Select machine via FleetSwitcherSheet + project via DropdownMenu inside GoatWorkspaceApp
        // with a deterministic BroadcastFrameClock (avoids Robolectric's 0ms Choreographer spin on Popup).
        val previewClient = PreviewGoatCoreClient()
        runBlocking { previewClient.updateAppTheme(theme) }
        val host = mountDeterministic {
            GoatNativeTheme(darkTheme = theme == AppThemeMode.DARK, dynamicColor = false) {
                GoatWorkspaceApp(coreClient = previewClient, isPreviewDemoActive = true)
            }
        }
        host.pump(30)
        host.click("All machines, 3 of 3 online")
        ui.assertShows("Search machines")
        host.click("Mac Studio (Office), Online")
        ui.assertShows("Mac Studio (Office)")
        ui.assertShows("Reset thread filters")

        host.click("Filter threads by project")
        host.click("goat")
        ui.assertShows("goat")
        ui.assertShows("Reset thread filters")
        writeShot("03-filters-selected")

        // Verify filter selection survives tab switch (Threads -> Bots -> Threads).
        host.click("Bots")
        ui.assertShows("Android Release Bot")
        host.click("Threads")
        ui.assertShows("Mac Studio (Office)")
        ui.assertShows("goat")
        ui.assertShows("Reset thread filters")
        host.close()

        // Verify persisted machine + project restore on a new MainActivity launch AND survive recreate().
        val relaunchController = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        runBlocking { relaunchController.get().activeCoreClient.updateAppTheme(theme) }
        ui.settle(500)
        ui.assertShows("Mac Studio (Office)")
        ui.assertShows("goat")
        ui.assertShows("Reset thread filters")

        relaunchController.recreate()
        removeWindowsExcept(keep = relaunchController.get().window.decorView)
        runBlocking { relaunchController.get().activeCoreClient.updateAppTheme(theme) }
        ui.settle(500)
        ui.assertShows("Mac Studio (Office)")
        ui.assertShows("goat")
        ui.assertShows("Reset thread filters")

        // Reset clears both machine and project.
        ui.click("Reset thread filters")
        ui.assertShows("All machines")
        ui.assertShows("All projects")
        assertFalse(ui.describeClickables().contains("Reset thread filters"))

        relaunchController.pause().stop().destroy()
        removeWindowsExcept(keep = null)
        ShadowTrace.reset()
    }

    private fun captureProjectsSheetInAppShell(theme: AppThemeMode) {
        clearPersistedFilters()
        val base = PreviewGoatCoreClient()
        runBlocking { base.updateAppTheme(theme) }
        val manyProjectsClient = object : GoatCoreClient by base, ThreadsTerminalClient by base {
            override suspend fun loadPaletteProjects(): CoreValueResult<List<PaletteProject>> =
                CoreValueResult.Success(
                    listOf(
                        "goat", "goat-docs", "pen-relay", "mobile-android", "mobile-ios",
                        "client-runtime", "agent-sandbox", "design-tokens", "ops-telemetry", "release-tools",
                    ).mapIndexed { idx, name ->
                        PaletteProject(
                            environmentId = if (idx % 2 == 0) "host-mac-lan" else "host-cc03-ts",
                            id = "proj-$name",
                            title = name,
                            workspaceRoot = "~/Developer/$name",
                        )
                    },
                )
        }

        val host = mountDeterministic {
            GoatNativeTheme(darkTheme = theme == AppThemeMode.DARK, dynamicColor = false) {
                GoatWorkspaceApp(coreClient = manyProjectsClient, isPreviewDemoActive = true)
            }
        }
        host.pump(30)
        host.click("Filter threads by project")
        host.pump(40)
        ui.assertShows("Projects")
        ui.assertShows("Search projects")
        ui.assertShows("All projects")
        ui.assertShows("mobile-android")

        val suffix = theme.name.lowercase()
        val metrics = Resources.getSystem().displayMetrics
        ui.writePng(
            ui.render(metrics.widthPixels, metrics.heightPixels),
            File(outputDir, "04-projects-sheet-$suffix.png"),
        )
        host.close()
    }
}
