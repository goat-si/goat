package si.goat.mobile.features.usage

import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.resetMain
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.UsageFleetMachine
import si.goat.mobile.core.UsageFleetOverview
import si.goat.mobile.core.UsageFleetThread
import si.goat.mobile.core.UsageFleetThreadState
import si.goat.mobile.core.UsageHubAccessNotice
import si.goat.mobile.core.UsageSnapshotData
import si.goat.mobile.core.UsageTab
import si.goat.mobile.core.UsageWindowRequest
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * Pass-5 N6-101 Compose UI verification: UsageFleetPane hides action buttons and disables row
 * clicks when callbacks are null, and wires Scan new QR / Open Connections / New thread / Open
 * thread when callbacks are non-null.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h1400dp-xhdpi")
class UsageFleetControlsTest {

    @Before
    fun resetMainDispatcher() {
        Dispatchers.resetMain()
    }

    @OptIn(ExperimentalComposeUiApi::class)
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

        val controller = Robolectric.buildActivity(ComponentActivity::class.java).create()
        try {
            val activity = controller.get()
            lateinit var root: RootForTest

            var currentState by mutableStateOf(disconnectedState)
            var currentOpenThread by mutableStateOf<((String, String) -> Unit)?>(null)
            var currentOpenConnections by mutableStateOf<(() -> Unit)?>(null)
            var currentOpenScanQr by mutableStateOf<((String) -> Unit)?>(null)
            var currentNewThread by mutableStateOf<(() -> Unit)?>(null)

            activity.setContent {
                root = LocalView.current as RootForTest
                GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                    UsageFleetPane(
                        state = currentState,
                        onSelectPeerTokens = { _, _ -> },
                        onOpenThread = currentOpenThread,
                        onOpenConnections = currentOpenConnections,
                        onOpenScanQr = currentOpenScanQr,
                        onNewThread = currentNewThread,
                    )
                }
            }
            controller.start().resume().visible()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(500))

            // 1. Disconnected + hub notice with null callbacks -> buttons hidden and offline row not clickable.
            val nullDisconnectedNodes = collectSemanticsNodes { root }
            assertFalse(hasText(nullDisconnectedNodes, "Open Connections"))
            assertFalse(hasText(nullDisconnectedNodes, "Scan new QR"))
            assertFalse(isClickableWithText(nullDisconnectedNodes, "Offline Laptop"))

            // 2. Disconnected + hub notice with active callbacks -> buttons visible and scan QR passes envId.
            var scannedEnvId: String? = null
            var connectionsOpened = 0
            currentOpenConnections = { connectionsOpened += 1 }
            currentOpenScanQr = { scannedEnvId = it }
            val activeDisconnectedNodes = collectSemanticsNodes { root }
            assertTrue(isClickableWithText(activeDisconnectedNodes, "Open Connections"))
            assertTrue(isClickableWithText(activeDisconnectedNodes, "Scan new QR"))
            assertTrue(isClickableWithText(activeDisconnectedNodes, "Offline Laptop"))
            clickNodeWithText(activeDisconnectedNodes, "Scan new QR")
            assertEquals("env-hub", scannedEnvId)
            clickNodeWithText(activeDisconnectedNodes, "Open Connections")
            assertEquals(1, connectionsOpened)

            // 3. Idle state with onNewThread = null -> "New thread" button hidden; non-null -> shown.
            currentState = idleState
            currentOpenConnections = null
            currentOpenScanQr = null
            currentNewThread = null
            assertFalse(hasText(collectSemanticsNodes { root }, "New thread"))

            currentNewThread = {}
            assertTrue(isClickableWithText(collectSemanticsNodes { root }, "New thread"))

            // 4. Busy thread with onOpenThread = null -> thread row not clickable; non-null -> clickable.
            currentState = busyState
            currentNewThread = null
            currentOpenThread = null
            assertFalse(isClickableWithText(collectSemanticsNodes { root }, "Build release"))

            currentOpenThread = { _, _ -> }
            assertTrue(isClickableWithText(collectSemanticsNodes { root }, "Build release"))
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(500))
        }
    }

    @OptIn(ExperimentalComposeUiApi::class)
    private fun collectSemanticsNodes(rootProvider: () -> RootForTest): List<SemanticsNode> {
        Snapshot.sendApplyNotifications()
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(500))
        val root = rootProvider()
        fun walk(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::walk)
        return walk(root.semanticsOwner.rootSemanticsNode)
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
