package si.goat.mobile.ui.features.pairing

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.channels.ReceiveChannel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.pairing.pairing.HubConnectResult
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenIdentityOutcome
import si.goat.mobile.features.pairing.pairing.PenIdentityState
import si.goat.mobile.features.pairing.pairing.PenMachine
import si.goat.mobile.features.pairing.pairing.PenMachinesSnapshot
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.pairing.pairing.SavedEnvironment
import si.goat.mobile.features.pairing.flow.ClassifiedPairingInput
import si.goat.mobile.features.pairing.flow.ClipboardRead
import si.goat.mobile.features.pairing.flow.PairingDialog
import si.goat.mobile.features.pairing.flow.PairingEffect
import si.goat.mobile.features.pairing.flow.PairingRouteParams
import si.goat.mobile.features.pairing.flow.PairingRouteViewModel
import si.goat.mobile.features.pairing.flow.PenChannelMismatch
import si.goat.mobile.features.pairing.flow.QrApprovalLaunch
import si.goat.mobile.features.pairing.flow.QrApprovalLauncher
import si.goat.mobile.features.pairing.flow.UnrecognizedReason
import si.goat.mobile.features.pairing.flow.formatPenChannelMismatch
import si.goat.mobile.features.pairing.flow.formatRejectedPairingInput

private open class FakePairingHost(loaded: Boolean = true, environments: List<SavedEnvironment> = emptyList()) : PairingHost {
    val snapshot = MutableStateFlow(PairingConnectionsSnapshot(loaded = loaded, environments = environments, storedHubId = environments.firstOrNull()?.environmentId))
    override val connections: StateFlow<PairingConnectionsSnapshot> = snapshot

    val connectCalls = mutableListOf<String>()
    var connectResult: HubConnectResult = HubConnectResult.Connected("env-new")
    val remembered = mutableListOf<kotlin.Pair<ConnectHubIntent, String>>()
    val removed = mutableListOf<String>()
    var dependentsNotice: String? = null
    val penRequests = mutableListOf<PenPairingRequest>()
    var penGate = CompletableDeferred<PenPairingOutcome>()
    var penViews: List<PenPairingView> = emptyList()
    val cancels = mutableListOf<Boolean>()
    var machines = listOf<PenMachine>()
    var rememberResult: CoreActionResult = CoreActionResult.Accepted
    var cancelGate: CompletableDeferred<Unit>? = null
    val discards = mutableListOf<String?>()

    override suspend fun discardPendingPen(nodeId: String?) {
        // A real host call suspends; a cancelled cleanup stops here.
        kotlinx.coroutines.yield()
        discards += nodeId
    }

    override suspend fun connectHub(pairingUrl: String, routeFor: String?, preferRoute: Boolean): HubConnectResult {
        connectCalls += pairingUrl
        return connectResult
    }

    override suspend fun rememberHub(intent: ConnectHubIntent, environmentId: String): CoreActionResult {
        remembered += intent to environmentId
        return rememberResult
    }

    override suspend fun hubDependentsNotice(environmentId: String, hubLabel: String): String? = dependentsNotice

    override suspend fun removeEnvironment(environmentId: String): CoreActionResult {
        removed += environmentId
        return CoreActionResult.Accepted
    }

    override suspend fun runPenPairing(request: PenPairingRequest, onView: (PenPairingView) -> Unit): PenPairingOutcome {
        penRequests += request
        penViews.forEach(onView)
        return penGate.await()
    }

    val scannedFlags = mutableListOf<Boolean>()
    var changedMachine: String? = null
    val newKeyAnswers = mutableListOf<Boolean>()

    override suspend fun runPenPairing(
        request: PenPairingRequest, scanned: Boolean, confirmNewKeys: suspend (machine: String) -> Boolean, onView: (PenPairingView) -> Unit,
    ): PenPairingOutcome {
        scannedFlags += scanned
        changedMachine?.let { newKeyAnswers += confirmNewKeys(it) }
        return runPenPairing(request, onView)
    }

    override suspend fun awaitPenIdentity(): PenIdentityOutcome = PenIdentityOutcome.COMPLETED

    override suspend fun cancelPenPairing(discardPending: Boolean) {
        cancels += discardPending
        cancelGate?.await()
        if (!penGate.isCompleted) penGate.complete(PenPairingOutcome.Finished(null))
    }

    override suspend fun listPenMachines(): CoreValueResult<PenMachinesSnapshot> = CoreValueResult.Success(PenMachinesSnapshot(machines))
}

@OptIn(ExperimentalCoroutinesApi::class)
class PairingRouteViewModelTest {
    private val token = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8w"
    private val penLink = "goat2://pair?pen=$token"
    private val hub = SavedEnvironment("env-old", "Old Mac", "https://old.example", statusText = "Connected")
    private val other = SavedEnvironment("env-other", "Mini", "https://mini.example", statusText = "Connected")
    private val changeMachine = PairingRouteParams(intent = "change-hub")

    private fun TestScope.viewModel(host: PairingHost, params: PairingRouteParams = PairingRouteParams()) =
        PairingRouteViewModel(host, PenChannel.RELEASE, params, allowDevPrefill = false, scope = backgroundScope, cleanupScope = backgroundScope)
            .also { it.start(); runCurrent() }

    private fun ReceiveChannel<PairingEffect>.drain(): List<PairingEffect> = buildList {
        while (true) add(tryReceive().getOrNull() ?: break)
    }

    @Test
    fun intentIsFixedWhenTheCatalogLoads() = runTest {
        val host = FakePairingHost()
        val vm = viewModel(host)
        assertEquals(ConnectHubIntent.HUB, vm.state.value.intent)
        assertEquals("Pair a machine", vm.state.value.copy.title)
        host.snapshot.value = host.snapshot.value.copy(environments = listOf(hub))
        runCurrent()
        assertEquals(ConnectHubIntent.HUB, vm.state.value.intent)
    }

    @Test
    fun scannedHubLinkConnectsRemembersTheHubAndLeaves() = runTest {
        val host = FakePairingHost()
        val vm = viewModel(host)
        vm.onCameraPermissionResult(granted = true, canAskAgain = true)
        vm.onQrScanned("https://hub.example.com/#token=abc")
        runCurrent()
        assertEquals(listOf("https://hub.example.com/#token=abc"), host.connectCalls)
        assertEquals(listOf(ConnectHubIntent.HUB to "env-new"), host.remembered)
        val effects = vm.effects.drain()
        assertTrue(PairingEffect.Haptic(success = true) in effects)
        assertTrue(PairingEffect.Leave in effects)
    }

    @Test
    fun changeHubAsksBeforeRemovingTheOldHubAndKeepsItWhenDeclined() = runTest {
        val host = FakePairingHost(environments = listOf(hub)).apply { dependentsNotice = "2 machines go with it." }
        val vm = viewModel(host, changeMachine)
        assertEquals(ConnectHubIntent.CHANGE_HUB, vm.state.value.intent)
        vm.onQrScanned("https://new.example.com/#token=tok")
        runCurrent()
        assertEquals(PairingDialog.RemoveOldHub("Old Mac", "2 machines go with it."), vm.state.value.dialog)
        vm.onConfirmRemoveOldHub(false)
        runCurrent()
        assertTrue(host.removed.isEmpty())
        assertTrue(PairingEffect.Leave in vm.effects.drain())
    }

    @Test
    fun changeHubAsksBeforeRemovingTheOldHubAlsoWhenNothingDependsOnIt() = runTest {
        val host = FakePairingHost(environments = listOf(hub))
        val vm = viewModel(host, changeMachine)
        vm.onQrScanned("https://new.example.com/#token=tok")
        runCurrent()
        assertEquals(PairingDialog.RemoveOldHub("Old Mac", null), vm.state.value.dialog)
        assertEquals("Nothing goes before the person says so", emptyList<String>(), host.removed)
        vm.onConfirmRemoveOldHub(true)
        runCurrent()
        assertEquals(listOf("env-old"), host.removed)
        assertTrue(PairingEffect.Leave in vm.effects.drain())
    }

    @Test
    fun dismissingTheQuestionKeepsTheOldHub() = runTest {
        val host = FakePairingHost(environments = listOf(hub))
        val vm = viewModel(host, changeMachine)
        vm.onQrScanned("https://new.example.com/#token=tok")
        runCurrent()
        vm.onDialogDismiss()
        runCurrent()
        assertEquals(emptyList<String>(), host.removed)
        assertTrue(PairingEffect.Leave in vm.effects.drain())
    }

    @Test
    fun pairingWithoutAnIntentAddsAComputerAndKeepsTheSavedOnes() = runTest {
        for (link in listOf("https://new.example.com/#token=tok", penLink)) {
            val host = FakePairingHost(environments = listOf(hub, other)).apply {
                machines = listOf(PenMachine(nodeId = "node-1", label = "New", environmentId = "env-new"))
            }
            val vm = viewModel(host)
            assertEquals(ConnectHubIntent.ADD_SERVER, vm.state.value.intent)
            assertEquals("Pair another machine", vm.state.value.copy.title)
            vm.onQrScanned(link)
            runCurrent()
            host.penGate.complete(PenPairingOutcome.Finished(PenPairingView.Paired("device-1", machineNodeId = "node-1")))
            runCurrent()
            assertNull(link, vm.state.value.dialog)
            assertEquals(link, emptyList<String>(), host.removed)
        }
    }

    @Test
    fun changeMachineReplacesTheComputerInUseNotTheFirstSavedOrTheNewOne() = runTest {
        val host = object : FakePairingHost(environments = listOf(other, hub)) {
            override suspend fun rememberHub(intent: ConnectHubIntent, environmentId: String): CoreActionResult {
                // The new computer is in use from now on.
                snapshot.value = snapshot.value.copy(environments = snapshot.value.environments + hub.copy(environmentId = environmentId, label = "New"), storedHubId = environmentId)
                return super.rememberHub(intent, environmentId)
            }
        }
        host.snapshot.value = host.snapshot.value.copy(storedHubId = "env-old")
        val vm = viewModel(host, changeMachine)
        vm.onQrScanned("https://new.example.com/#token=tok")
        runCurrent()
        assertEquals(PairingDialog.RemoveOldHub("Old Mac", null), vm.state.value.dialog)
        vm.onConfirmRemoveOldHub(true)
        runCurrent()
        assertEquals(listOf("env-old"), host.removed)
    }

    @Test
    fun aComputerThatCannotBeNamedIsNeverRemoved() = runTest {
        val unknownHub = FakePairingHost(environments = listOf(other, hub)).apply { snapshot.value = snapshot.value.copy(storedHubId = null) }
        val unknownTarget = FakePairingHost(environments = listOf(hub))
        for ((host, params) in listOf(unknownHub to changeMachine, unknownTarget to changeMachine.copy(replaceEnvironmentId = "env-gone"))) {
            val vm = viewModel(host, params)
            vm.onQrScanned("https://new.example.com/#token=tok")
            runCurrent()
            assertNull(vm.state.value.dialog)
            assertEquals(emptyList<String>(), host.removed)
            assertTrue("The new computer stays connected", PairingEffect.Leave in vm.effects.drain())
        }
    }

    @Test
    fun onlyACodeFromTheCameraCountsAsScanned() = runTest {
        val scan = FakePairingHost()
        viewModel(scan).onQrScanned(penLink)
        runCurrent()
        assertEquals(listOf(true), scan.scannedFlags)
        val typed = FakePairingHost()
        viewModel(typed).run { onPenLinkChange(penLink); onPenLinkSubmit() }
        runCurrent()
        assertEquals(listOf(false), typed.scannedFlags)
        val opened = FakePairingHost()
        viewModel(opened, PairingRouteParams(pen = token))
        runCurrent()
        assertFalse(true in opened.scannedFlags)
    }

    @Test
    fun otherKeysForAConfirmedComputerAreAskedAbout() = runTest {
        for (answer in listOf(true, false, null)) {
            val host = FakePairingHost().apply { changedMachine = "Studio" }
            val vm = viewModel(host)
            vm.onQrScanned(penLink)
            runCurrent()
            assertEquals(PairingDialog.ConfirmedMachineChanged("Studio"), vm.state.value.dialog)
            assertTrue(host.newKeyAnswers.isEmpty())
            if (answer == null) vm.onDialogDismiss() else vm.onConfirmNewKeys(answer)
            runCurrent()
            assertEquals(listOf(answer == true), host.newKeyAnswers)
            assertNull(vm.state.value.dialog)
        }
    }

    @Test
    fun aFailedConnectShowsTheError() = runTest {
        val host = FakePairingHost().apply { connectResult = HubConnectResult.Failed("Host unreachable", diagnosis = null) }
        val vm = viewModel(host)
        vm.onPenLinkChange("https://hub.example.com/#token=tok")
        vm.onPenLinkSubmit()
        runCurrent()
        assertEquals("Host unreachable", vm.state.value.errorMessage)
        assertFalse(vm.state.value.isSubmitting)
        assertTrue(PairingEffect.Haptic(success = false) in vm.effects.drain())
    }

    @Test
    fun unsupportedClientOpensTheDialog() = runTest {
        val host = FakePairingHost().apply { connectResult = HubConnectResult.Unsupported("Update GOAT on the hub.") }
        val vm = viewModel(host)
        vm.onQrScanned("https://hub.example.com/#token=abc")
        runCurrent()
        assertEquals(PairingDialog.ClientNotSupported("Update GOAT on the hub."), vm.state.value.dialog)
    }

    @Test
    fun aSixDigitCodeInTheLinkFieldIsRefusedWithRnCopy() = runTest {
        val vm = viewModel(FakePairingHost())
        vm.onPenLinkChange("482913")
        vm.onPenLinkSubmit()
        runCurrent()
        assertEquals(formatRejectedPairingInput(ClassifiedPairingInput.SasCode("482913")), vm.state.value.penError)
    }

    @Test
    fun rejectedScanShowsCopyAndLocksTheScannerBriefly() = runTest {
        val host = FakePairingHost()
        val vm = viewModel(host)
        vm.onCameraPermissionResult(granted = true, canAskAgain = true)
        vm.onQrScanned("WIFI:S:Home;;")
        runCurrent()
        assertEquals(formatRejectedPairingInput(ClassifiedPairingInput.Unrecognized(UnrecognizedReason.NOT_GOAT_QR)), vm.state.value.penError)
        vm.onQrScanned("https://hub.example.com/#token=abc")
        runCurrent()
        assertTrue(host.connectCalls.isEmpty())
        advanceTimeBy(601)
        vm.onQrScanned("https://hub.example.com/#token=abc")
        runCurrent()
        assertEquals(1, host.connectCalls.size)
    }

    @Test
    fun penPairingWalksTheViewsAndMakesThePairedMachineTheHub() = runTest {
        val host = FakePairingHost().apply {
            penViews = listOf(PenPairingView.Dialling(false), PenPairingView.Requesting, PenPairingView.Code("482913"))
            machines = listOf(PenMachine(nodeId = "node-1", label = "Mac", environmentId = "env-pen"))
        }
        val vm = viewModel(host)
        vm.onPenLinkChange(penLink)
        runCurrent()
        assertEquals(PenPairingView.Code("482913"), vm.state.value.penView)
        assertEquals("482913", vm.state.value.lastPairingCode)
        assertTrue(vm.state.value.penPairingActive)
        host.penGate.complete(PenPairingOutcome.Finished(PenPairingView.Paired("device-1", machineNodeId = "node-1")))
        runCurrent()
        assertEquals(PenIdentityState.COMPLETED, vm.state.value.penIdentityState)
        assertNull(vm.state.value.lastPairingCode)
        assertEquals(listOf(ConnectHubIntent.HUB to "env-pen"), host.remembered)
        assertEquals(listOf<PenPairingRequest>(PenPairingRequest.Payload(penLink)), host.penRequests)
    }

    @Test
    fun theSameInviteIsNotStartedTwice() = runTest {
        val host = FakePairingHost()
        val vm = viewModel(host)
        vm.onPenLinkChange(penLink)
        runCurrent()
        vm.onPenLinkSubmit()
        runCurrent()
        assertEquals(1, host.penRequests.size)
    }

    @Test
    fun aDevLinkInAReleaseBuildIsRefused() = runTest {
        val host = FakePairingHost()
        val vm = viewModel(host)
        vm.onQrScanned("goat2-dev://pair?pen=$token")
        runCurrent()
        assertTrue(host.penRequests.isEmpty())
        assertEquals(
            formatPenChannelMismatch(PenChannelMismatch(PenChannel.RELEASE, PenChannel.DEV, "goat2-dev")),
            vm.state.value.penError,
        )
    }

    @Test
    fun backDuringPairingAsksAndCancelsWithDiscard() = runTest {
        val host = FakePairingHost().apply { penViews = listOf(PenPairingView.Code("482913")) }
        val vm = viewModel(host)
        vm.onPenLinkChange(penLink)
        runCurrent()
        assertTrue(vm.requestLeave())
        assertEquals(PairingDialog.CancelPairing(inCodeOrChecking = true), vm.state.value.dialog)
        vm.onConfirmCancelPairing()
        runCurrent()
        assertEquals(listOf(true), host.cancels)
        assertTrue(PairingEffect.Leave in vm.effects.drain())
        assertFalse(viewModel(FakePairingHost()).requestLeave())
    }

    @Test
    fun pasteReadsTheClipboardAndExplainsFailures() = runTest {
        val vm = viewModel(FakePairingHost())
        vm.onPasteRequested { ClipboardRead.Text("") }
        runCurrent()
        assertEquals("Clipboard is empty. Copy a pairing link from GOAT Desktop first.", vm.state.value.penError)
        vm.onPasteRequested { ClipboardRead.Failed }
        runCurrent()
        assertEquals("Could not read the clipboard. Paste the link manually under Advanced.", vm.state.value.penError)
        assertTrue(vm.state.value.advancedExpanded)
    }

    @Test
    fun approvalQrOpensTheSheetOrIsRefusedWithoutOne() = runTest {
        val vm = viewModel(FakePairingHost())
        vm.onCameraPermissionResult(granted = true, canAskAgain = true)
        val opened = mutableListOf<String>()
        vm.qrApprovalLauncher = QrApprovalLauncher { raw -> opened += raw; QrApprovalLaunch.Opened }
        vm.onQrScanned("goat2-approve:mesh/v1?c=abc")
        runCurrent()
        assertEquals(listOf("goat2-approve:mesh/v1?c=abc"), opened)
        assertTrue(vm.state.value.scanComplete)
        assertNull(vm.state.value.penError)

        val bare = viewModel(FakePairingHost())
        bare.onCameraPermissionResult(granted = true, canAskAgain = true)
        bare.onQrScanned("goat2-approve:mesh/v1?c=abc")
        runCurrent()
        assertEquals(formatRejectedPairingInput(ClassifiedPairingInput.ApproveQrInvalid), bare.state.value.penError)
    }

    @Test
    fun deniedCameraWithoutAnotherAskOpensTheSettingsDialog() = runTest {
        val vm = viewModel(FakePairingHost())
        vm.onScanPress()
        assertTrue(PairingEffect.RequestCameraPermission in vm.effects.drain())
        vm.onCameraPermissionResult(granted = false, canAskAgain = false)
        assertEquals(PairingDialog.CameraAccessNeeded, vm.state.value.dialog)
    }

    @Test
    fun addRouteVerifiesTheMachineFirst() = runTest {
        val host = object : PairingHost by FakePairingHost() {
            override suspend fun verifyPenRoute(routeFor: String, payload: String?, resumeNodeId: String?): String? =
                "This QR code is for a different machine. Scan the code shown on Mac."
        }
        val vm = viewModel(host, PairingRouteParams(routeFor = "env-1"))
        assertEquals(ConnectHubIntent.ADD_ROUTE, vm.state.value.intent)
        assertTrue(vm.state.value.advancedExpanded)
        vm.onPenLinkChange(penLink)
        runCurrent()
        assertEquals("This QR code is for a different machine. Scan the code shown on Mac.", vm.state.value.penError)
        assertNull(vm.state.value.penView)
    }

    @Test
    fun aHubThatCannotBeSavedKeepsTheOldHubAndStays() = runTest {
        val host = FakePairingHost(environments = listOf(hub)).apply { rememberResult = CoreActionResult.Unavailable("Storage is locked.") }
        val vm = viewModel(host, changeMachine)
        vm.onQrScanned("https://new.example.com/#token=abc")
        runCurrent()
        assertEquals("Storage is locked.", vm.state.value.errorMessage)
        assertTrue(host.removed.isEmpty())
        assertFalse(PairingEffect.Leave in vm.effects.drain())
    }

    @Test
    fun aNewPairingWaitsForTheCancelOfTheOneBefore() = runTest {
        val host = FakePairingHost().apply {
            penViews = listOf(PenPairingView.Code("482913"))
            cancelGate = CompletableDeferred()
        }
        val vm = viewModel(host)
        vm.onPenLinkChange(penLink)
        runCurrent()
        vm.onPenCancel()
        runCurrent()
        host.penGate = CompletableDeferred()
        vm.onPenLinkChange("goat2://pair?pen=${token.reversed()}")
        runCurrent()
        assertEquals(1, host.penRequests.size)
        host.cancelGate!!.complete(Unit)
        runCurrent()
        assertEquals(2, host.penRequests.size)
        assertEquals(listOf(true), host.cancels)
    }

    @Test
    fun leavingWhileACancelIsPendingStillFinishesTheCancelAndDiscard() = runTest {
        val host = FakePairingHost().apply {
            penViews = listOf(PenPairingView.Code("482913"))
            cancelGate = CompletableDeferred()
        }
        val pageScope = kotlinx.coroutines.CoroutineScope(backgroundScope.coroutineContext + kotlinx.coroutines.Job())
        val vm = PairingRouteViewModel(host, PenChannel.RELEASE, PairingRouteParams(), allowDevPrefill = false, scope = pageScope, cleanupScope = backgroundScope)
        vm.start()
        runCurrent()
        vm.onPenLinkChange(penLink)
        runCurrent()
        vm.onPenCancel()
        runCurrent()
        vm.onCleared()
        pageScope.coroutineContext[kotlinx.coroutines.Job]!!.cancel()
        host.cancelGate!!.complete(Unit)
        runCurrent()
        assertEquals(listOf(true), host.cancels)
        assertEquals(listOf<String?>(null), host.discards)
    }

    @Test
    fun aBuildWithoutAPairingHostShowsNotAttachedAndDisablesEveryControl() = runTest {
        val vm = viewModel(PairingHost.NotAttached)
        val state = vm.state.value
        assertFalse(state.hostAttached)
        assertFalse(state.pairingReady)
        assertEquals(PairingHost.NOT_ATTACHED, state.errorMessage)
        // Shown once at the page level, not again under the paired machines.
        assertNull(state.penMachinesError)
        assertTrue(state.accountActionsDisabled)
        assertTrue(state.penLinkSubmitDisabled)
        vm.onPasteRequested { ClipboardRead.Text("https://hub.example.com/#token=abc") }
        runCurrent()
        assertNull(state.penError)
        assertFalse(vm.state.value.pastingClipboard)
    }
}
