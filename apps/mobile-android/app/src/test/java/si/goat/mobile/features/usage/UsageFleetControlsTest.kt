package si.goat.mobile.features.usage

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.core.UsageFleetMachine
import si.goat.mobile.core.UsageFleetOverview
import si.goat.mobile.core.UsageFleetThread
import si.goat.mobile.core.UsageFleetThreadState
import si.goat.mobile.core.UsageHubAccessNotice
import si.goat.mobile.core.UsageSnapshotData
import si.goat.mobile.core.UsageTab
import si.goat.mobile.core.UsageWindowRequest
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.workspace.registerWorkspaceDestinations

/**
 * Pass-5 N6-101 verification: UsageFleetPane actions are gated on drawable navigator routes,
 * "Scan new QR" routes to SettingsEnvironmentNew with routeFor/preferRoute, and controls whose
 * callback is null stay hidden or non-clickable.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xhdpi")
class UsageFleetControlsTest {

    @Test
    fun emptyRegistryReturnsAllNullFleetNavigationActions() {
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry())
        val actions = resolveUsageFleetNavigationActions(navigator)

        assertNull(actions.onOpenConnections)
        assertNull(actions.onOpenScanQr)
        assertNull(actions.onOpenThread)
        assertNull(actions.onNewThread)
    }

    @Test
    fun trunkWorkspaceRegistryGatesNewThreadAndRoutesConnectionsAndScanQr() {
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(
                coreClient = PreviewGoatCoreClient(),
                draftStore = ThreadDraftStore(),
                isPreviewDemoActive = true,
                lastOpenedThreadId = { null },
            )
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        val actions = resolveUsageFleetNavigationActions(navigator)

        // Draft route is undrawable on trunk -> New thread must be hidden.
        assertNull(actions.onNewThread)

        // Connections route is registered on trunk -> Open Connections works.
        assertNotNull(actions.onOpenConnections)
        actions.onOpenConnections!!.invoke()
        assertEquals(GoatRoute.Connections, navigator.topRoute)

        // SettingsEnvironmentNew is registered on trunk -> Scan new QR routes there with params.
        assertNotNull(actions.onOpenScanQr)
        actions.onOpenScanQr!!.invoke("env-hub")
        val qrRoute = navigator.topRoute as? GoatRoute.SettingsPage
        assertNotNull(qrRoute)
        assertEquals(GoatRouteName.SettingsEnvironmentNew, qrRoute!!.name)
        assertEquals("env-hub", qrRoute.params["routeFor"])
        assertEquals("true", qrRoute.params["preferRoute"])

        // Existing thread route is drawable -> Open thread works.
        assertNotNull(actions.onOpenThread)
        actions.onOpenThread!!.invoke("env-1", "thread-42")
        assertEquals(
            GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef("env-1", "thread-42"))),
            navigator.topRoute,
        )
    }

    @Test
    fun settingsEnvironmentsAndDraftRegistrationsRouteCleanlyWithOrWithoutSettingsRoot() {
        val withoutSettingsRoot = GoatDestinationRegistry().apply {
            register(GoatRouteName.SettingsEnvironments) {}
            register(GoatRouteName.Thread) {}
        }
        val navDirect = GoatNavigator(GoatNavigationState(), withoutSettingsRoot)
        val directActions = resolveUsageFleetNavigationActions(navDirect)
        assertNotNull(directActions.onOpenConnections)
        assertNotNull(directActions.onNewThread)

        directActions.onOpenConnections!!.invoke()
        assertEquals(GoatRouteName.SettingsEnvironments, navDirect.topRoute?.name)
        assertEquals(1, navDirect.stack.size)

        directActions.onNewThread!!.invoke()
        assertTrue((navDirect.topRoute as? GoatRoute.Thread)?.target is GoatThreadTarget.Draft)

        val withSettingsRoot = GoatDestinationRegistry().apply {
            register(GoatRouteName.Settings) {}
            register(GoatRouteName.SettingsEnvironments) {}
        }
        val navSettings = GoatNavigator(GoatNavigationState(), withSettingsRoot)
        val settingsActions = resolveUsageFleetNavigationActions(navSettings)
        settingsActions.onOpenConnections!!.invoke()
        assertEquals(listOf(GoatRouteName.Settings, GoatRouteName.SettingsEnvironments), navSettings.stack.map { it.route.name })
    }

    @Test
    fun fleetPaneHidesNullActionButtonsAndDisablesRowClicksWhenCallbacksAreNull() {
        val hubNotice = UsageHubAccessNotice(
            environmentId = "env-hub",
            environmentLabel = "Mac Studio",
            message = "Re-pair to allow hub access.",
        )
        val disconnectedState = UsageScreenUiState(
            tab = UsageTab.FLEET,
            snapshot = UsageSnapshotData(
                window = UsageWindowRequest("2026-12-13", "2026-12-19", "UTC"),
                fleetOverview = UsageFleetOverview(
                    machines = listOf(
                        UsageFleetMachine(
                            id = "m-offline",
                            environmentId = "env-offline",
                            label = "Offline Laptop",
                            answering = false,
                            connectionLabel = "Offline",
                        ),
                    ),
                    hubNotices = listOf(hubNotice),
                ),
            ),
        )
        val idleState = UsageScreenUiState(
            tab = UsageTab.FLEET,
            snapshot = UsageSnapshotData(
                window = UsageWindowRequest("2026-12-13", "2026-12-19", "UTC"),
                fleetOverview = UsageFleetOverview(
                    machines = listOf(
                        UsageFleetMachine(
                            id = "m-idle",
                            environmentId = "env-idle",
                            label = "Studio",
                            answering = true,
                            connectionLabel = "Connected",
                        ),
                    ),
                ),
            ),
        )
        val busyState = UsageScreenUiState(
            tab = UsageTab.FLEET,
            snapshot = UsageSnapshotData(
                window = UsageWindowRequest("2026-12-13", "2026-12-19", "UTC"),
                fleetOverview = UsageFleetOverview(
                    machines = listOf(
                        UsageFleetMachine(
                            id = "m-busy",
                            environmentId = "env-1",
                            label = "Studio",
                            answering = true,
                            connectionLabel = "Connected",
                            threads = listOf(
                                UsageFleetThread(
                                    threadId = "t-1",
                                    environmentId = "env-1",
                                    title = "Build release",
                                    state = UsageFleetThreadState.RUNNING,
                                    agentLabel = "Codex",
                                ),
                            ),
                        ),
                    ),
                ),
            ),
        )

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()

        // 1. Disconnected + hub notice with null callbacks -> buttons hidden and offline row not clickable.
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                UsageFleetPane(
                    state = disconnectedState,
                    onSelectPeerTokens = { _, _ -> },
                    onOpenThread = null,
                    onOpenConnections = null,
                    onOpenScanQr = null,
                    onNewThread = null,
                )
            }
        }
        val nullDisconnectedNodes = collectSemanticsNodes(activity.window.decorView)
        assertFalse(hasText(nullDisconnectedNodes, "Open Connections"))
        assertFalse(hasText(nullDisconnectedNodes, "Scan new QR"))
        assertFalse(isClickableWithText(nullDisconnectedNodes, "Offline Laptop"))

        // 2. Disconnected + hub notice with active callbacks -> buttons visible and scan QR passes envId.
        var scannedEnvId: String? = null
        var connectionsOpened = 0
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                UsageFleetPane(
                    state = disconnectedState,
                    onSelectPeerTokens = { _, _ -> },
                    onOpenThread = null,
                    onOpenConnections = { connectionsOpened += 1 },
                    onOpenScanQr = { scannedEnvId = it },
                    onNewThread = null,
                )
            }
        }
        val activeDisconnectedNodes = collectSemanticsNodes(activity.window.decorView)
        assertTrue(isClickableWithText(activeDisconnectedNodes, "Open Connections"))
        assertTrue(isClickableWithText(activeDisconnectedNodes, "Scan new QR"))
        assertTrue(isClickableWithText(activeDisconnectedNodes, "Offline Laptop"))
        clickNodeWithText(activeDisconnectedNodes, "Scan new QR")
        assertEquals("env-hub", scannedEnvId)
        clickNodeWithText(activeDisconnectedNodes, "Open Connections")
        assertEquals(1, connectionsOpened)

        // 3. Idle state with onNewThread = null -> "New thread" button hidden; non-null -> shown.
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                UsageFleetPane(
                    state = idleState,
                    onSelectPeerTokens = { _, _ -> },
                    onOpenThread = null,
                    onOpenConnections = null,
                    onOpenScanQr = null,
                    onNewThread = null,
                )
            }
        }
        assertFalse(hasText(collectSemanticsNodes(activity.window.decorView), "New thread"))

        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                UsageFleetPane(
                    state = idleState,
                    onSelectPeerTokens = { _, _ -> },
                    onOpenThread = null,
                    onOpenConnections = null,
                    onOpenScanQr = null,
                    onNewThread = {},
                )
            }
        }
        assertTrue(isClickableWithText(collectSemanticsNodes(activity.window.decorView), "New thread"))

        // 4. Busy thread with onOpenThread = null -> thread row not clickable; non-null -> clickable.
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                UsageFleetPane(
                    state = busyState,
                    onSelectPeerTokens = { _, _ -> },
                    onOpenThread = null,
                    onOpenConnections = null,
                    onOpenScanQr = null,
                    onNewThread = null,
                )
            }
        }
        assertFalse(isClickableWithText(collectSemanticsNodes(activity.window.decorView), "Build release"))

        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                UsageFleetPane(
                    state = busyState,
                    onSelectPeerTokens = { _, _ -> },
                    onOpenThread = { _, _ -> },
                    onOpenConnections = null,
                    onOpenScanQr = null,
                    onNewThread = null,
                )
            }
        }
        assertTrue(isClickableWithText(collectSemanticsNodes(activity.window.decorView), "Build release"))

        controller.pause().stop().destroy()
        shadowOf(Looper.getMainLooper()).idle()
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun collectSemanticsNodes(root: View): List<SemanticsNode> {
        shadowOf(Looper.getMainLooper()).idle()
        val roots = mutableListOf<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) roots += view
            if (view is ViewGroup) {
                for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
        }
        walk(root)
        return roots.flatMap { owner ->
            owner.measureAndLayoutForTest()
            owner.semanticsOwner.getAllSemanticsNodes(mergingEnabled = true)
        }
    }

    private fun labelsOf(node: SemanticsNode): List<String> {
        val text = node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }
        val desc = node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
        return text + desc
    }

    private fun hasText(nodes: List<SemanticsNode>, text: String): Boolean =
        nodes.any { node -> labelsOf(node).any { it == text } }

    private fun isClickableWithText(nodes: List<SemanticsNode>, text: String): Boolean =
        nodes.any { node ->
            node.config.getOrNull(SemanticsActions.OnClick)?.action != null &&
                labelsOf(node).any { it == text }
        }

    private fun clickNodeWithText(nodes: List<SemanticsNode>, text: String) {
        val node = nodes.first { n ->
            n.config.getOrNull(SemanticsActions.OnClick)?.action != null &&
                labelsOf(n).any { it == text }
        }
        assertTrue(node.config[SemanticsActions.OnClick].action!!.invoke())
    }
}
