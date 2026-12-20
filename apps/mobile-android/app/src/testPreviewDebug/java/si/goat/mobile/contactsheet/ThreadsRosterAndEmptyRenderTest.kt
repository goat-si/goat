package si.goat.mobile.contactsheet

import android.content.Context
import android.content.Intent
import android.content.res.Resources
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
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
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
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.threads.list.OfflineHubBannerEnvironment
import si.goat.mobile.features.threads.list.OfflineHubRecoveryBanner
import si.goat.mobile.features.threads.list.ProcessThreadsTabFilter
import si.goat.mobile.features.threads.list.ThreadsCatalogConnectionPhase
import si.goat.mobile.features.threads.list.ThreadsCatalogEmptyInput
import si.goat.mobile.features.threads.list.ThreadsCatalogEmptyBody
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsTabFilter
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.GoatWorkspaceApp

/**
 * Headless Robolectric behavior verification and Light/Dark app-shell PNG captures for Threads
 * Part A items 4-5 (Terminals roster populated/empty, route gating for terminal & empty-state
 * actions, RN catalog empty states, and filtered-empty states). Captures land in
 * build/outputs/a2-threads/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ThreadsRosterAndEmptyRenderTest {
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
    fun terminalsRosterEmptyStatesGatingAndCaptures() {
        outputDir.mkdirs()
        verifyRouteGatingForTerminalsAndEmptyActions()
        for (theme in listOf(AppThemeMode.LIGHT, AppThemeMode.DARK)) {
            captureTerminalsAndFilteredInDemoLaunch(theme)
            captureTerminalsEmptyAndCatalogEmptyStates(theme)
        }
        val expected = listOf(
            "05-terminals-populated-light.png",
            "05-terminals-populated-dark.png",
            "06-terminals-empty-light.png",
            "06-terminals-empty-dark.png",
            "07-empty-connect-hub-light.png",
            "07-empty-connect-hub-dark.png",
            "08-empty-unavailable-light.png",
            "08-empty-unavailable-dark.png",
            "09-empty-no-projects-light.png",
            "09-empty-no-projects-dark.png",
            "10-empty-no-threads-light.png",
            "10-empty-no-threads-dark.png",
            "11-empty-loading-skeleton-light.png",
            "11-empty-loading-skeleton-dark.png",
            "12-empty-filtered-search-light.png",
            "12-empty-filtered-search-dark.png",
        )
        expected.forEach { name ->
            val file = File(outputDir, name)
            assertTrue("Expected capture ${file.path} to exist and be non-empty", file.isFile && file.length() > 0)
        }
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

        fun close() {
            scope.cancel()
            controller.pause().stop().destroy()
            removeWindowsExcept(keep = null)
        }
    }

    private fun verifyRouteGatingForTerminalsAndEmptyActions() {
        clearPersistedFilters()
        // 1. Unregistered routes hide Scan QR code, Change hub, New thread, New terminal, and terminal row taps.
        val closedNav = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val preview = PreviewGoatCoreClient()
        ProcessThreadsTabFilter.state.set(ThreadsTabFilter.TERMINALS)

        val closedTerminalsHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(closedNav) {
                    ThreadsScreen(coreClient = preview, onOpenPairing = {}, onOpenThread = {})
                }
            }
        }
        closedTerminalsHost.pump(25)
        ui.assertShows("Terminals")
        ui.assertShows("All")
        ui.assertShows("Needs you")
        assertFalse(
            "Unregistered ThreadTerminal must hide New terminal button",
            ui.describeClickables().contains("New terminal"),
        )
        assertFalse(
            "Unregistered ThreadTerminal must not make terminal rows tappable",
            ui.describeClickables().contains("terminal in goat"),
        )
        closedTerminalsHost.close()

        // Unregistered SettingsEnvironmentNew hides Scan QR code on Connect your hub.
        ProcessThreadsTabFilter.resetForTests()
        val closedEmptyHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(closedNav) {
                    ThreadsScreen(coreClient = UnboundGoatCoreClient(), onOpenPairing = {}, onOpenThread = {})
                }
            }
        }
        closedEmptyHost.pump(20)
        ui.assertShows("Connect your hub")
        assertFalse(
            "Unregistered SettingsEnvironmentNew must hide Scan QR code",
            ui.describeClickables().contains("Scan QR code"),
        )
        closedEmptyHost.close()

        // Unregistered draft / NewTaskProject hides New thread; unregistered SettingsEnvironmentNew hides Change hub.
        val closedUnsupportedHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(closedNav) {
                    ThreadsCatalogEmptyBody(
                        catalogInput = ThreadsCatalogEmptyInput(
                            hasConnections = true,
                            connectionPhase = ThreadsCatalogConnectionPhase.UNSUPPORTED,
                            hasLoadedShellSnapshot = false,
                        ),
                        projectCount = 0,
                        selectedMachineId = null,
                        feedbackMessage = null,
                        onDismissFeedback = {},
                        onRetry = {},
                    )
                }
            }
        }
        closedUnsupportedHost.pump(15)
        ui.assertShows("Client not supported")
        assertFalse(
            "Unregistered SettingsEnvironmentNew must hide Change hub",
            ui.describeClickables().contains("Change hub"),
        )
        closedUnsupportedHost.close()

        // 2. Registered routes navigate with exact RN route & intent parameters.
        var lastOpenedTerminal: GoatRoute.ThreadTerminal? = null
        var lastPairingIntent: String? = null
        var lastDraftOpened = false
        val openRegistry = GoatDestinationRegistry().apply {
            register(GoatRouteName.ThreadTerminal) { route ->
                lastOpenedTerminal = route as GoatRoute.ThreadTerminal
                Text("Terminal destination")
            }
            register(GoatRouteName.SettingsEnvironmentNew) { route ->
                val page = route as GoatRoute.SettingsPage
                lastPairingIntent = page.params["intent"]
                Text("Pairing destination")
            }
            register(GoatRouteName.Thread) { route ->
                lastDraftOpened = (route as GoatRoute.Thread).target is GoatThreadTarget.Draft
                Text("Draft destination")
            }
        }
        val openNav = GoatNavigator(GoatNavigationState(), openRegistry)

        // Registered ThreadTerminal enables both New terminal and row tap.
        ProcessThreadsTabFilter.state.set(ThreadsTabFilter.TERMINALS)
        val openTerminalsHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(openNav) {
                    ThreadsScreen(coreClient = preview, onOpenPairing = {}, onOpenThread = {})
                }
            }
        }
        openTerminalsHost.pump(25)
        openTerminalsHost.click("M3-B Android 4-screen interactive MVP, terminal in goat")
        ui.assertShows("Terminal destination")
        assertEquals(GoatTerminalTarget.Existing("term-build-1"), lastOpenedTerminal?.terminal)
        assertEquals("host-mac-lan", lastOpenedTerminal?.ref?.environmentId)
        openNav.goBack()
        openTerminalsHost.pump(20)

        openTerminalsHost.click("New terminal")
        ui.assertShows("Terminal destination")
        assertEquals(GoatTerminalTarget.New, lastOpenedTerminal?.terminal)
        openNav.popToWorkspace()
        openTerminalsHost.close()

        // Registered SettingsEnvironmentNew opens Change hub with intent="change-hub".
        val openChangeHubHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(openNav) {
                    ThreadsCatalogEmptyBody(
                        catalogInput = ThreadsCatalogEmptyInput(
                            hasConnections = true,
                            connectionPhase = ThreadsCatalogConnectionPhase.UNSUPPORTED,
                            hasLoadedShellSnapshot = false,
                        ),
                        projectCount = 0,
                        selectedMachineId = null,
                        feedbackMessage = null,
                        onDismissFeedback = {},
                        onRetry = {},
                    )
                }
            }
        }
        openChangeHubHost.pump(15)
        openChangeHubHost.click("Change hub")
        ui.assertShows("Pairing destination")
        assertEquals("change-hub", lastPairingIntent)
        openNav.popToWorkspace()
        openChangeHubHost.close()

        // Registered draft Thread opens New thread from No threads yet.
        val openDraftHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(openNav) {
                    ThreadsCatalogEmptyBody(
                        catalogInput = ThreadsCatalogEmptyInput(
                            hasConnections = true,
                            hasReadyEnvironment = true,
                            hasLoadedShellSnapshot = true,
                            connectionPhase = ThreadsCatalogConnectionPhase.CONNECTED,
                        ),
                        projectCount = 2,
                        selectedMachineId = "host-mac-lan",
                        feedbackMessage = null,
                        onDismissFeedback = {},
                        onRetry = {},
                    )
                }
            }
        }
        openDraftHost.pump(15)
        openDraftHost.click("New thread")
        ui.assertShows("Draft destination")
        assertTrue(lastDraftOpened)
        openDraftHost.close()

        // 3. OfflineHubRecoveryBanner shows standby switch + confirm dialog, hides Manage machines when unregistered.
        var promotedHubId: String? = null
        var switchedMachineId: String? = null
        val bannerHost = mountDeterministic {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(closedNav) {
                    OfflineHubRecoveryBanner(
                        catalogReady = true,
                        environments = listOf(
                            OfflineHubBannerEnvironment("hub-1", "Mac Studio", isOnline = false, connectionState = "error"),
                            OfflineHubBannerEnvironment("srv-1", "cc-03 Linux Server", isOnline = true, connectionState = "connected"),
                        ),
                        preferredHubId = "hub-1",
                        onSwitchToMachine = { switchedMachineId = it },
                        onPromoteToHub = { promotedHubId = it },
                        onManageMachines = null,
                        immediate = true,
                    )
                }
            }
        }
        bannerHost.pump(15)
        ui.assertShows("Hub (Mac Studio) is offline")
        bannerHost.click("Use cc-03 Linux Server")
        assertEquals("srv-1", switchedMachineId)
        bannerHost.click("Set cc-03 Linux Server as Hub")
        ui.assertShows("Set cc-03 Linux Server as Hub?")
        bannerHost.click("Set as Hub")
        assertEquals("srv-1", promotedHubId)
        bannerHost.close()
    }

    private fun captureTerminalsAndFilteredInDemoLaunch(theme: AppThemeMode) {
        clearPersistedFilters()
        val suffix = theme.name.lowercase()
        val metrics = Resources.getSystem().displayMetrics
        fun writeShot(name: String) {
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File(outputDir, "$name-$suffix.png"))
            ShadowTrace.reset()
        }

        // Launch real MainActivity debug demo for Terminals populated and filtered-empty search captures.
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        runBlocking { controller.get().activeCoreClient.updateAppTheme(theme) }
        ui.settle(500)
        controller.get().window.decorView.findFocus()?.clearFocus()
        ui.settle(200)
        ShadowTrace.reset()

        // Tap Terminals chip -> swaps thread list for Terminals roster.
        ui.click("Terminals, 1 running")
        ui.settle(300)
        ui.assertShows("Terminals")
        ui.assertShows("3 machines connected")
        ui.assertShows("All")
        ui.assertShows("Needs you")
        ui.assertShows("Running")
        ui.assertShows("Exited")
        ui.assertShows("Mac Studio (Office)")
        ui.assertShows("cc-03 (Linux Builder)")
        ui.assertShows("Cloud Hub EU")
        writeShot("05-terminals-populated")

        // Verify filter chip switches rows cleanly.
        ui.click("Exited 1")
        ui.settle(200)
        ui.assertShows("Team release notes draft")
        ui.click("All 3")
        ui.settle(200)

        // Open search (resets Terminals to all), enter unmatched query -> RN "No results" filtered empty state.
        ui.click("Search threads")
        ui.settle(200)
        setEditableText("Search threads", "zzz-no-match")
        ui.settle(300)
        ui.assertShows("No results")
        ui.assertShows("No threads matching \"zzz-no-match\".")
        assertFalse(ui.describeClickables().contains("Reset filters"))
        writeShot("12-empty-filtered-search")

        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
        ShadowTrace.reset()
    }

    private fun captureTerminalsEmptyAndCatalogEmptyStates(theme: AppThemeMode) {
        val suffix = theme.name.lowercase()
        val metrics = Resources.getSystem().displayMetrics
        val dark = theme == AppThemeMode.DARK

        fun captureShell(name: String, client: GoatCoreClient, assertText: String, preAction: ((DeterministicHost) -> Unit)? = null) {
            clearPersistedFilters()
            val host = mountDeterministic {
                GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
                    GoatWorkspaceApp(coreClient = client, isPreviewDemoActive = true)
                }
            }
            host.pump(30)
            preAction?.invoke(host)
            ui.assertShows(assertText)
            ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), File(outputDir, "$name-$suffix.png"))
            host.close()
        }

        // 06: Terminals empty inside app shell.
        val emptyTerminalsClient = object : GoatCoreClient by PreviewGoatCoreClient(), ThreadsTerminalClient {
            override suspend fun loadThreadsTerminals(): CoreValueResult<List<ThreadsTerminalSummary>> =
                CoreValueResult.Success(emptyList())
        }
        captureShell("06-terminals-empty", emptyTerminalsClient, "No terminals") { host ->
            host.click("Terminals, 0 running")
        }

        // 07: Connect your hub (Unbound / no saved connections).
        captureShell("07-empty-connect-hub", UnboundGoatCoreClient(), "Connect your hub")

        // 08: Environment unavailable (error connection with saved hosts, no threads).
        val unavailableClient = snapshotClient(
            transform = { snap ->
                snap.copy(
                    connectionState = CoreConnectionState.Error("The saved environment is offline. Check the URL or start the environment, then retry."),
                    threads = emptyList(),
                )
            },
        )
        captureShell("08-empty-unavailable", unavailableClient, "Environment unavailable")

        // 09: No projects found (connected, 0 projects, 0 threads).
        val noProjectsClient = snapshotClient(
            transform = { snap -> snap.copy(threads = emptyList()) },
            projects = emptyList(),
        )
        captureShell("09-empty-no-projects", noProjectsClient, "No projects found")

        // 10: No threads yet (connected, projects exist, 0 threads).
        val noThreadsClient = snapshotClient(
            transform = { snap -> snap.copy(threads = emptyList()) },
        )
        captureShell("10-empty-no-threads", noThreadsClient, "No threads yet")

        // 11: Connecting to environment (loading skeleton).
        val loadingClient = snapshotClient(
            transform = { snap ->
                snap.copy(
                    connectionState = CoreConnectionState.Connecting("Mac Studio (Office)"),
                    isLoading = true,
                    threads = emptyList(),
                )
            },
        )
        captureShell("11-empty-loading-skeleton", loadingClient, "Connecting to environment")
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun setEditableText(label: String, value: String) {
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
                label in ui.labelsOf(node)
        } ?: throw AssertionError("No editable node labelled '$label'")
        val handled = target.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(value))
        assertTrue("SetText on '$label' was not handled", handled)
    }

    private fun snapshotClient(
        transform: (WorkspaceSnapshot) -> WorkspaceSnapshot,
        projects: List<PaletteProject>? = null,
    ): GoatCoreClient {
        val base = PreviewGoatCoreClient()
        val flow = MutableStateFlow(transform(base.workspace.value))
        return object : GoatCoreClient by base, ThreadsTerminalClient by base {
            override val workspace: StateFlow<WorkspaceSnapshot> = flow
            override suspend fun loadPaletteProjects(): CoreValueResult<List<PaletteProject>> =
                if (projects != null) CoreValueResult.Success(projects) else base.loadPaletteProjects()
        }
    }
}
