package si.goat.mobile.contactsheet

import android.content.ClipData
import android.content.ClipboardManager
import android.content.res.Resources
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.material3.Surface
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.pairing.pairing.AccountBrowserFlow
import si.goat.mobile.features.pairing.pairing.AccountMachine
import si.goat.mobile.features.pairing.pairing.AccountPendingApproval
import si.goat.mobile.features.pairing.pairing.AccountRoomState
import si.goat.mobile.features.pairing.pairing.AccountSessionSnapshot
import si.goat.mobile.features.pairing.pairing.AccountSessionStatus
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.pairing.pairing.ConnectionDiagnosis
import si.goat.mobile.features.pairing.pairing.ConnectionDiagnosisHop
import si.goat.mobile.features.pairing.pairing.ConnectionHopResult
import si.goat.mobile.features.pairing.pairing.ConnectionPhase
import si.goat.mobile.features.pairing.pairing.EnvironmentMachineKind
import si.goat.mobile.features.pairing.pairing.HubConnectResult
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingDiagnosis
import si.goat.mobile.features.pairing.pairing.PairingDiagnosticStep
import si.goat.mobile.features.pairing.pairing.PairingDiagnosticStepId
import si.goat.mobile.features.pairing.pairing.PairingDiagnosticStepState
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenIdentityOutcome
import si.goat.mobile.features.pairing.pairing.PenMachine
import si.goat.mobile.features.pairing.pairing.PenMachinesSnapshot
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.pairing.pairing.SavedEnvironment
import si.goat.mobile.features.pairing.flow.CameraPermissionState
import si.goat.mobile.features.pairing.flow.ConnectionsRouteScreen
import si.goat.mobile.features.pairing.flow.PairingRouteParams
import si.goat.mobile.features.pairing.flow.PairingRouteScreen
import si.goat.mobile.features.pairing.flow.PairingScanCard
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme

private const val PEN_LINK = "goat2://pair?pen=AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8w"

private val HUB = SavedEnvironment(
    environmentId = "env-studio",
    label = "Mac Studio (Office)",
    displayUrl = "https://studio.tail0b1c.ts.net",
    statusText = "Connected",
    phase = ConnectionPhase.CONNECTED,
    machineKind = EnvironmentMachineKind.MAC_STUDIO,
)

private val FAILING = SavedEnvironment(
    environmentId = "env-mini",
    label = "Mac mini",
    displayUrl = "https://mini.tail0b1c.ts.net",
    statusText = "Connection failed. Reason: timed out",
    phase = ConnectionPhase.ERROR,
    connectionFailed = true,
    machineKind = EnvironmentMachineKind.MAC_MINI,
    diagnosis = ConnectionDiagnosis(
        headline = "Mac mini doesn't answer",
        hops = listOf(
            ConnectionDiagnosisHop("This phone", ConnectionHopResult.OK),
            ConnectionDiagnosisHop("Mac mini", ConnectionHopResult.FAILED),
        ),
        steps = listOf("Check that Mac mini is awake.", "Check that both devices are on the same network."),
        facts = listOf("Route" to "direct", "Error" to "timed out"),
        moreInfoUrl = null,
        copyText = "Mac mini doesn't answer",
    ),
    retryAttempt = 2,
)

/** A host scripted per scene; its Pen pairing shows [penViews], then ends with [penEnd] or waits. */
private class SceneHost(
    environments: List<SavedEnvironment> = emptyList(),
    account: AccountSessionSnapshot = AccountSessionSnapshot(),
    private val machines: List<PenMachine> = emptyList(),
    private val connect: HubConnectResult = HubConnectResult.Connected("env-new"),
    private val penViews: List<PenPairingView> = emptyList(),
    private val penEnd: PenPairingView? = null,
) : PairingHost {
    override val connections: StateFlow<PairingConnectionsSnapshot> =
        MutableStateFlow(PairingConnectionsSnapshot(loaded = true, environments = environments, storedHubId = environments.firstOrNull()?.environmentId))
    override val accountSession: StateFlow<AccountSessionSnapshot> = MutableStateFlow(account)

    override suspend fun connectHub(pairingUrl: String, routeFor: String?, preferRoute: Boolean) = connect

    override suspend fun runPenPairing(request: PenPairingRequest, onView: (PenPairingView) -> Unit): PenPairingOutcome {
        penViews.forEach(onView)
        if (penEnd == null) awaitCancellation()
        return PenPairingOutcome.Finished(penEnd)
    }

    override suspend fun awaitPenIdentity() = PenIdentityOutcome.COMPLETED

    override suspend fun inspectPenInvite(payload: String) = "192.168.1.24:47021"

    override suspend fun listPenMachines() = CoreValueResult.Success(PenMachinesSnapshot(machines))

    override suspend fun rememberHub(intent: ConnectHubIntent, environmentId: String) = CoreActionResult.Accepted
}

/**
 * Headless Light and Dark renders of every lane A5 screen and state (Pair a machine / Add Environment,
 * Advanced, Pen verification, errors and diagnosis, incoming link, account approval, Environments), driven
 * through the page's own controls. Images land in build/outputs/a5-evidence/.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h1500dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PairingContactSheetTest {
    private val outputDir = File("build/outputs/a5-evidence")
    private val written = mutableListOf<File>()

    @Test
    fun everyPairingStateRendersInLightAndDark() {
        outputDir.deleteRecursively()
        for (dark in listOf(false, true)) {
            pairing("pair-a-machine", dark, SceneHost(machines = listOf(PenMachine("node-1", "MacBook Pro", "env-1", pairedAtEpochMs = 1L))))
            pairing("not-attached", dark, PairingHost.NotAttached)
            pairing("pair-sheet", dark, SceneHost(), isFormSheet = true) { ui, _ ->
                // The face sleeps for 0.8 s of real time here, then wakes up in frames of the test.
                Thread.sleep(1_000)
                ui.settle(3_000)
            }
            pairing("change-machine-advanced", dark, SceneHost(environments = listOf(HUB))) { ui, _ -> ui.click("Advanced") }
            pairing(
                "hub-failure-diagnosis",
                dark,
                SceneHost(connect = HubConnectResult.Failed("Could not reach hub.example.com.", NETWORK_DIAGNOSIS)),
            ) { ui, activity -> paste(ui, activity, "https://hub.example.com/#token=abc") }
            pairing("rejected-qr", dark, SceneHost()) { ui, activity -> paste(ui, activity, "WIFI:S:Home;T:WPA;;") }
            pairing(
                "pen-verification-code",
                dark,
                SceneHost(penViews = listOf(PenPairingView.Dialling(false), PenPairingView.Requesting, PenPairingView.Code("482913"))),
            ) { ui, activity -> paste(ui, activity, PEN_LINK) }
            pairing(
                "pen-cancel-dialog",
                dark,
                SceneHost(penViews = listOf(PenPairingView.Code("482913"))),
            ) { ui, activity ->
                paste(ui, activity, PEN_LINK)
                activity.onBackPressedDispatcher.onBackPressed()
                ui.settle()
                ui.assertShows("Cancel pairing?")
            }
            pairing(
                "pen-paired",
                dark,
                SceneHost(
                    environments = listOf(HUB),
                    penViews = listOf(PenPairingView.Code("482913")),
                    penEnd = PenPairingView.Paired("device-1", machineNodeId = "node-9"),
                    machines = listOf(PenMachine("node-9", "MacBook Pro", "env-9", pairedAtEpochMs = 1L)),
                ),
                params = PairingRouteParams(intent = ConnectHubIntent.ADD_SERVER.wire),
            ) { ui, activity -> paste(ui, activity, PEN_LINK) }
            pairing("incoming-pen-link", dark, SceneHost(), params = PairingRouteParams(pen = PEN_LINK))
            pairing(
                "account-approval",
                dark,
                SceneHost(
                    account = AccountSessionSnapshot(
                        status = AccountSessionStatus.AWAITING_APPROVAL,
                        accountId = "acct-1",
                        email = "jun@example.com",
                        pendingApproval = AccountPendingApproval("req-1", "node-1", "Mac Studio", "482913"),
                    ),
                ),
            )
            pairing(
                "account-signin-error-recovery",
                dark,
                SceneHost(
                    environments = listOf(HUB),
                    account = AccountSessionSnapshot(
                        status = AccountSessionStatus.SIGNED_OUT,
                        browserFlow = AccountBrowserFlow.NONE,
                        error = "OAuth state mismatch. Please try signing in again.",
                    ),
                ),
            )
            pairing(
                "account-machines-online",
                dark,
                SceneHost(
                    environments = listOf(HUB),
                    account = AccountSessionSnapshot(
                        status = AccountSessionStatus.SIGNED_IN,
                        accountId = "acct-1",
                        email = "jun@trygoat.ai",
                        roomState = AccountRoomState.CONNECTED,
                        machines = listOf(
                            AccountMachine("node-studio", "Mac Studio", online = true),
                            AccountMachine("node-mbp", "MacBook Pro", online = true),
                        ),
                    ),
                ),
            )
            capture("scan-card-camera-denied", dark) {
                Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                    PairingScanCard(
                        disabled = false,
                        cameraActive = false,
                        cameraAvailable = true,
                        cameraPermissionState = CameraPermissionState.DENIED,
                        onScan = {},
                        onScanPress = {},
                        onCancelScan = {},
                        onOpenSettings = {},
                        onPasteLink = {},
                        onEnterManual = {},
                        frameDecoder = { null },
                    )
                }
            }
            capture("environments", dark, after = { ui, _ -> ui.click("Expand details for Mac mini") }) {
                ConnectionsRouteScreen(host = SceneHost(environments = listOf(HUB, FAILING)), onBack = {}, onAddConnection = {})
            }
            capture("environments-empty", dark) {
                ConnectionsRouteScreen(host = SceneHost(), onBack = {}, onAddConnection = {})
            }
        }
        assertTrue(written.size == 32 && written.all { it.length() > 0 })
    }

    private fun pairing(
        name: String,
        dark: Boolean,
        host: PairingHost,
        params: PairingRouteParams = PairingRouteParams(),
        isFormSheet: Boolean = false,
        after: (ComposeWindowDriver, ComponentActivity) -> Unit = { _, _ -> },
    ) = capture(name, dark, after) {
        PairingRouteScreen(host = host, penChannel = PenChannel.RELEASE, params = params, isFormSheet = isFormSheet, onClose = {})
    }

    private fun paste(ui: ComposeWindowDriver, activity: ComponentActivity, text: String) {
        activity.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("link", text))
        ui.click("Paste pairing link")
    }

    private fun capture(
        name: String,
        dark: Boolean,
        after: (ComposeWindowDriver, ComponentActivity) -> Unit = { _, _ -> },
        content: @Composable () -> Unit,
    ) {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).create()
        val activity = controller.get()
        // A phone has a camera; Robolectric reports none unless told, which would show the camera-less card.
        org.robolectric.Shadows.shadowOf(activity.packageManager)
            .setSystemFeature(android.content.pm.PackageManager.FEATURE_CAMERA_ANY, true)
        activity.setContent {
            GoatNativeTheme(darkTheme = dark) {
                Surface(color = GoatTheme.colors.screen, modifier = Modifier.fillMaxSize()) { content() }
            }
        }
        controller.start().resume().visible()
        val ui = ComposeWindowDriver()
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        after(ui, activity)
        ui.settle()
        val metrics = Resources.getSystem().displayMetrics
        val file = File(outputDir, "headless-a5-$name-${if (dark) "dark" else "light"}.png")
        ui.writePng(ui.render(metrics.widthPixels, metrics.heightPixels), file)
        written += file
        controller.pause().stop().destroy()
    }

    private companion object {
        val NETWORK_DIAGNOSIS = PairingDiagnosis(
            steps = listOf(
                PairingDiagnosticStep(PairingDiagnosticStepId.NETWORK, PairingDiagnosticStepState.FAILED),
                PairingDiagnosticStep(PairingDiagnosticStepId.HUB, PairingDiagnosticStepState.UNCHECKED),
                PairingDiagnosticStep(PairingDiagnosticStepId.TOKEN, PairingDiagnosticStepState.UNCHECKED),
            ),
            failedStep = PairingDiagnosticStepId.NETWORK,
            offline = false,
            tailnet = false,
        )
    }
}
