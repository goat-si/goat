package si.goat.mobile

import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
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
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.pairing.pairing.HubConnectResult
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenIdentityOutcome
import si.goat.mobile.features.pairing.pairing.PenMachinesSnapshot
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.library.projects.ApproveQrPayload
import si.goat.mobile.features.library.projects.CloudAndProjectsViewModel
import si.goat.mobile.features.library.projects.CloudProjectsRepository
import si.goat.mobile.features.library.projects.MeshInspect
import si.goat.mobile.features.library.projects.PreviewCloudProjectsRepository
import si.goat.mobile.features.library.projects.ProvideQrApprovalLauncher
import si.goat.mobile.features.library.projects.QrApprovalPhase
import si.goat.mobile.features.library.projects.QrApprovalSheetLauncher
import si.goat.mobile.features.library.projects.QrHostOption
import si.goat.mobile.features.library.projects.WebInspect
import si.goat.mobile.features.pairing.flow.ClassifiedPairingInput
import si.goat.mobile.features.pairing.flow.LocalQrApprovalLauncher
import si.goat.mobile.features.pairing.flow.PairingRouteParams
import si.goat.mobile.features.pairing.flow.PairingRouteViewModel
import si.goat.mobile.features.pairing.flow.QrApprovalLaunch
import si.goat.mobile.features.pairing.flow.QrApprovalLauncher
import si.goat.mobile.features.pairing.flow.formatRejectedPairingInput
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.app.MainActivity

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12GQrApprovalLauncherTest {
    @Before fun setUp() = Dispatchers.setMain(UnconfinedTestDispatcher())
    @After fun tearDown() = Dispatchers.resetMain()

    private val hash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"
    private val challenge = "abcdefghijklmnopqrstuv"
    private val devSignPub = "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVU"
    private val devNoisePub = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY"
    private val nowSec = 1_765_497_610L
    private val nowMs = nowSec * 1000L

    private fun meshQr(expSec: Long = nowSec + 80L, requestId: String = "req_1234567890ab"): String =
        "goat2-approve:mesh/v1?c=$challenge&p=$hash&m=mesh_1&a=node_a&r=$requestId&e=$expSec"

    private fun webQr(expSec: Long = nowSec + 50L, session: String = "sess_1234567890"): String =
        "goat2-approve:web/v1?s=$session&n=$challenge&p=$hash&o=https%3A%2F%2Fapp.trygoat.ai&e=$expSec"

    private class FakeQrRepo(
        private val devSignPub: String,
        private val devNoisePub: String,
    ) : CloudProjectsRepository by PreviewCloudProjectsRepository() {
        val inspectedMeshRequests = mutableListOf<String>()
        val inspectedWebSessions = mutableListOf<String>()

        override suspend fun inspectMeshJoin(payload: ApproveQrPayload.MeshJoin): Result<MeshInspect> {
            inspectedMeshRequests += payload.requestId
            return Result.success(
                MeshInspect(
                    deviceName = "Mac Studio",
                    os = "macOS",
                    observedIp = null,
                    region = null,
                    email = "jun@trygoat.ai",
                    hostFingerprint = "8D65 E213",
                    qrExpiresAtMs = payload.expSec * 1000L,
                    requestId = payload.requestId,
                    meshId = payload.meshId,
                    accountId = "acct_1",
                    approverNodeId = payload.approverNodeId,
                    devicePubKeyHash = payload.pubKeyHash,
                    newDeviceSignPub = devSignPub,
                    newDeviceNoisePub = devNoisePub,
                ),
            )
        }

        override suspend fun inspectTempWeb(payload: ApproveQrPayload.TempWeb): Result<WebInspect> {
            inspectedWebSessions += payload.session
            return Result.success(
                WebInspect(
                    origin = payload.origin,
                    browserLabel = "Firefox",
                    ipRegion = "Seoul",
                    computers = listOf(QrHostOption("env-a", "MacBook Pro", "node_a")),
                    expiresAtMs = payload.expSec * 1000L,
                    qrSessionId = payload.session,
                    webSignPub = devSignPub,
                    webNoisePub = devNoisePub,
                    webPubKeyHash = payload.pubKeyHash,
                ),
            )
        }
    }

    private class MinimalPairingHost : PairingHost {
        override val connections: StateFlow<PairingConnectionsSnapshot> =
            MutableStateFlow(PairingConnectionsSnapshot(loaded = true))

        override suspend fun connectHub(pairingUrl: String, routeFor: String?, preferRoute: Boolean): HubConnectResult =
            HubConnectResult.Connected("env-new")

        override suspend fun rememberHub(intent: ConnectHubIntent, environmentId: String): CoreActionResult =
            CoreActionResult.Accepted

        override suspend fun hubDependentsNotice(environmentId: String, hubLabel: String): String? = null

        override suspend fun removeEnvironment(environmentId: String): CoreActionResult = CoreActionResult.Accepted

        override suspend fun runPenPairing(
            request: PenPairingRequest,
            onView: (PenPairingView) -> Unit,
        ): PenPairingOutcome = PenPairingOutcome.Finished(null)

        override suspend fun awaitPenIdentity(): PenIdentityOutcome = PenIdentityOutcome.COMPLETED

        override suspend fun cancelPenPairing(discardPending: Boolean) = Unit

        override suspend fun discardPendingPen(nodeId: String?) = Unit

        override suspend fun listPenMachines(): CoreValueResult<PenMachinesSnapshot> =
            CoreValueResult.Success(PenMachinesSnapshot(emptyList()))
    }

    private fun TestScope.pairingViewModel(): PairingRouteViewModel =
        PairingRouteViewModel(
            host = MinimalPairingHost(),
            penChannel = PenChannel.RELEASE,
            params = PairingRouteParams(),
            allowDevPrefill = false,
            scope = backgroundScope,
            cleanupScope = backgroundScope,
        ).also {
            it.start()
            runCurrent()
        }

    @Test
    fun validMeshQrReturnsOpenedAndTransitionsViewModelToReview() {
        val repo = FakeQrRepo(devSignPub, devNoisePub)
        val vm = CloudAndProjectsViewModel(repo, nowMs = { nowMs })
        val launcher = QrApprovalSheetLauncher(vm, nowSec = { nowSec })

        val result = launcher.open(meshQr())

        assertEquals(QrApprovalLaunch.Opened, result)
        assertTrue(launcher.isSheetOpen)
        assertEquals(QrApprovalPhase.REVIEW, vm.uiState.value.qr.phase)
        assertEquals("Mac Studio", vm.uiState.value.qr.mesh?.deviceName)
        assertEquals(listOf("req_1234567890ab"), repo.inspectedMeshRequests)
    }

    @Test
    fun validWebQrReturnsOpenedAndTransitionsViewModelToReview() {
        val repo = FakeQrRepo(devSignPub, devNoisePub)
        val vm = CloudAndProjectsViewModel(repo, nowMs = { nowMs })
        val launcher = QrApprovalSheetLauncher(vm, nowSec = { nowSec })

        val result = launcher.open(webQr())

        assertEquals(QrApprovalLaunch.Opened, result)
        assertTrue(launcher.isSheetOpen)
        assertEquals(QrApprovalPhase.REVIEW, vm.uiState.value.qr.phase)
        assertEquals("https://app.trygoat.ai", vm.uiState.value.qr.web?.origin)
        assertEquals(listOf("sess_1234567890"), repo.inspectedWebSessions)
    }

    @Test
    fun expiredMeshAndWebQrsReturnRejectedWithExactWebFlag() {
        val repo = FakeQrRepo(devSignPub, devNoisePub)
        val vm = CloudAndProjectsViewModel(repo, nowMs = { nowMs })
        val launcher = QrApprovalSheetLauncher(vm, nowSec = { nowSec })

        assertEquals(
            QrApprovalLaunch.Rejected(ClassifiedPairingInput.ApproveQrExpired(web = false)),
            launcher.open(meshQr(expSec = nowSec)),
        )
        assertEquals(
            QrApprovalLaunch.Rejected(ClassifiedPairingInput.ApproveQrExpired(web = true)),
            launcher.open(webQr(expSec = nowSec - 1L)),
        )
        assertFalse(launcher.isSheetOpen)
        assertEquals(QrApprovalPhase.IDLE, vm.uiState.value.qr.phase)
        assertTrue(repo.inspectedMeshRequests.isEmpty())
        assertTrue(repo.inspectedWebSessions.isEmpty())
    }

    @Test
    fun garbageAndExternalApprovalDeepLinksReturnApproveQrInvalid() {
        val repo = FakeQrRepo(devSignPub, devNoisePub)
        val vm = CloudAndProjectsViewModel(repo, nowMs = { nowMs })
        val launcher = QrApprovalSheetLauncher(vm, nowSec = { nowSec })

        val rejected = listOf(
            "",
            "   ",
            "WIFI:S:Home;;",
            "https://example.com",
            "goat2://approve?c=$challenge",
            "goat2-dev://mesh-join?c=$challenge",
            "goat2://web-login?s=sess_1234567890",
            "goat2-approve://mesh/v1?c=$challenge&p=$hash&m=mesh_1&a=node_a&r=req_1234567890ab&e=${nowSec + 60}",
            "goat2-approve:mesh/v1?c=bad",
            "goat2-approve:unknown/v1?c=$challenge",
            // Expired web QR with disallowed origin must remain invalid (origin checked before expiry).
            "goat2-approve:web/v1?s=sess_1234567890&n=$challenge&p=$hash&o=https%3A%2F%2Fevil.example&e=${nowSec - 5}",
        )
        for (raw in rejected) {
            assertEquals(
                "Expected ApproveQrInvalid for '$raw'",
                QrApprovalLaunch.Rejected(ClassifiedPairingInput.ApproveQrInvalid),
                launcher.open(raw),
            )
        }
        assertEquals(QrApprovalPhase.IDLE, vm.uiState.value.qr.phase)
        assertTrue(repo.inspectedMeshRequests.isEmpty())
        assertTrue(repo.inspectedWebSessions.isEmpty())
    }

    @Test
    fun onlyOneSheetAtATimeUntilDismissed() {
        val repo = FakeQrRepo(devSignPub, devNoisePub)
        val vm = CloudAndProjectsViewModel(repo, nowMs = { nowMs })
        val launcher = QrApprovalSheetLauncher(vm, nowSec = { nowSec })

        assertEquals(QrApprovalLaunch.Opened, launcher.open(meshQr(requestId = "req_first_123456")))
        assertEquals(QrApprovalPhase.REVIEW, vm.uiState.value.qr.phase)
        assertEquals("req_first_123456", vm.uiState.value.qr.mesh?.requestId)

        // While the first sheet is open, another valid QR must not replace it or open a second sheet.
        assertEquals(QrApprovalLaunch.Opened, launcher.open(webQr(session = "sess_second_1234")))
        assertEquals("req_first_123456", vm.uiState.value.qr.mesh?.requestId)
        assertNull(vm.uiState.value.qr.web)
        assertTrue(repo.inspectedWebSessions.isEmpty())

        // After dismiss, a subsequent valid QR opens normally.
        vm.closeQr()
        assertFalse(launcher.isSheetOpen)
        assertEquals(QrApprovalLaunch.Opened, launcher.open(webQr(session = "sess_second_1234")))
        assertEquals(QrApprovalPhase.REVIEW, vm.uiState.value.qr.phase)
        assertEquals("sess_second_1234", vm.uiState.value.qr.web?.qrSessionId)
        assertEquals(listOf("sess_second_1234"), repo.inspectedWebSessions)
    }

    @Test
    fun pairingRouteViewModelEndToEndOpensApprovalSheetAndFormatsRejections() = runTest {
        val repo = FakeQrRepo(devSignPub, devNoisePub)
        val cloudVm = CloudAndProjectsViewModel(repo, nowMs = { nowMs })
        val launcher = QrApprovalSheetLauncher(cloudVm, nowSec = { nowSec })
        val pairingVm = pairingViewModel()
        pairingVm.qrApprovalLauncher = launcher
        pairingVm.onCameraPermissionResult(granted = true, canAskAgain = true)

        // Valid approval QR parks the pairing scanner and opens our approval sheet in REVIEW.
        pairingVm.onQrScanned(meshQr())
        runCurrent()
        assertTrue(pairingVm.state.value.scanComplete)
        assertNull(pairingVm.state.value.penError)
        assertEquals(QrApprovalPhase.REVIEW, cloudVm.uiState.value.qr.phase)
        assertEquals("Mac Studio", cloudVm.uiState.value.qr.mesh?.deviceName)

        // Dismiss sheet, start a fresh scan, and verify expired web QR produces RN's web-expired copy.
        cloudVm.closeQr()
        val pairingVm2 = pairingViewModel()
        pairingVm2.qrApprovalLauncher = launcher
        pairingVm2.onCameraPermissionResult(granted = true, canAskAgain = true)
        pairingVm2.onQrScanned(webQr(expSec = nowSec - 10L))
        runCurrent()
        assertEquals(
            formatRejectedPairingInput(ClassifiedPairingInput.ApproveQrExpired(web = true)),
            pairingVm2.state.value.penError,
        )
        assertEquals(QrApprovalPhase.IDLE, cloudVm.uiState.value.qr.phase)

        // Expired mesh QR produces RN's mesh-expired copy.
        val pairingVm3 = pairingViewModel()
        pairingVm3.qrApprovalLauncher = launcher
        pairingVm3.onCameraPermissionResult(granted = true, canAskAgain = true)
        pairingVm3.onQrScanned(meshQr(expSec = nowSec - 10L))
        runCurrent()
        assertEquals(
            formatRejectedPairingInput(ClassifiedPairingInput.ApproveQrExpired(web = false)),
            pairingVm3.state.value.penError,
        )
        assertEquals(QrApprovalPhase.IDLE, cloudVm.uiState.value.qr.phase)
    }
}

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w360dp-h800dp-xhdpi")
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
class Wave12GQrApprovalLauncherUiTest {
    @Before fun useAndroidMain() = Dispatchers.resetMain()

    private fun allWindowNodes(): List<SemanticsNode> {
        fun collect(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::collect)
        fun findRoots(view: View): List<RootForTest> = buildList {
            if (view is RootForTest) add(view)
            if (view is ViewGroup) for (i in 0 until view.childCount) addAll(findRoots(view.getChildAt(i)))
        }
        val global = Class.forName("android.view.WindowManagerGlobal")
        val instance = global.getMethod("getInstance").invoke(null)
        @Suppress("UNCHECKED_CAST")
        val views = global.getDeclaredField("mViews").apply { isAccessible = true }.get(instance) as List<View>
        return views.flatMap(::findRoots).flatMap { collect(it.semanticsOwner.rootSemanticsNode) }
    }

    private fun allText(nodes: List<SemanticsNode>): List<String> =
        nodes.flatMap { it.config.getOrNull(SemanticsProperties.Text).orEmpty().map { s -> s.text } }

    @Test
    fun provideQrApprovalLauncherProvidesLocalHostsSheetAndClosesOnDismiss() {
        val controller = Robolectric.buildActivity(MainActivity::class.java).setup()
        fun idle() = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(500))
        val hash = "10EoZztkvF3xo8nKwSIaTXZ9Uqhkf8_olLh7-Q7SA6c"
        val challenge = "abcdefghijklmnopqrstuv"
        val validMesh = "goat2-approve:mesh/v1?c=$challenge&p=$hash&m=mesh_1&a=node_a&r=req_1234567890ab&e=${
            System.currentTimeMillis() / 1000L + 60L
        }"
        var capturedLauncher: QrApprovalLauncher? = null
        try {
            controller.get().setContent {
                val ignored = LocalView.current
                GoatNativeTheme {
                    ProvideQrApprovalLauncher(coreClient = PreviewGoatCoreClient()) {
                        capturedLauncher = LocalQrApprovalLauncher.current
                        Text("Shell Root Content")
                    }
                }
            }
            idle()

            assertTrue("Shell Root Content" in allText(allWindowNodes()))
            val launcher = capturedLauncher
            assertNotNull("ProvideQrApprovalLauncher must provide LocalQrApprovalLauncher", launcher)

            assertEquals(QrApprovalLaunch.Opened, launcher!!.open(validMesh))
            idle()

            val openTexts = allText(allWindowNodes())
            assertTrue("Expected approval sheet title", "Approve new computer" in openTexts)
            assertTrue("Expected inspected device details", "Mac Studio" in openTexts)

            val decline = allWindowNodes().single {
                "Decline" in it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
            }
            assertTrue(decline.config[SemanticsActions.OnClick].action!!.invoke())
            idle()

            val closedTexts = allText(allWindowNodes())
            assertFalse("Sheet must close after Decline", "Approve new computer" in closedTexts)
            assertTrue("Shell content stays mounted", "Shell Root Content" in closedTexts)
        } finally {
            controller.pause().stop().destroy()
            idle()
        }
    }
}
