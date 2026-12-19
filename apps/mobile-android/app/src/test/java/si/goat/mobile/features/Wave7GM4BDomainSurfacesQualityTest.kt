package si.goat.mobile.features

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.lifecycle.ViewModelStoreOwner
import java.io.File
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import si.goat.mobile.features.liveview.ControlLeaseHolder
import si.goat.mobile.features.liveview.LiveViewAccessMode
import si.goat.mobile.features.liveview.LiveViewClient
import si.goat.mobile.features.liveview.LiveViewDomainError
import si.goat.mobile.features.liveview.LiveViewFrameTelemetryInput
import si.goat.mobile.features.liveview.LiveViewInputAction
import si.goat.mobile.features.liveview.LiveViewSession
import si.goat.mobile.features.liveview.LiveViewSessionStatus
import si.goat.mobile.features.liveview.LiveViewTargetKind
import si.goat.mobile.features.liveview.LiveViewTelemetry
import si.goat.mobile.features.liveview.LiveViewUiState
import si.goat.mobile.features.liveview.LiveViewViewModel
import si.goat.mobile.features.liveview.PreviewLiveViewClient
import si.goat.mobile.features.liveview.PrivacyCurtainReason
import si.goat.mobile.features.liveview.PrivacyCurtainState
import si.goat.mobile.features.liveview.ValidatedLiveViewInput

@OptIn(ExperimentalCoroutinesApi::class)
class Wave7GM4BDomainSurfacesQualityTest {

    // 1. Lifecycle ViewModel

    @Test
    fun liveViewViewModelExtendsAndroidXViewModel() {
        assertTrue(
            "LiveViewViewModel must extend androidx.lifecycle.ViewModel",
            ViewModel::class.java.isAssignableFrom(LiveViewViewModel::class.java),
        )
    }

    // 2. LiveView Safety P0s

    @Test
    fun liveViewKeyTapAlwaysDispatchesMatchingKeyUp() = runTest(UnconfinedTestDispatcher()) {
        val dispatched = mutableListOf<LiveViewInputAction>()
        val base = PreviewLiveViewClient()
        val recordingClient = object : LiveViewClient by base {
            override suspend fun dispatchInput(
                sessionId: String,
                action: LiveViewInputAction,
                nowMs: Long,
            ): ValidatedLiveViewInput {
                dispatched += action
                return base.dispatchInput(sessionId, action, nowMs)
            }

            override suspend fun dispatchInput(
                sessionId: String,
                action: LiveViewInputAction,
                nowMs: Long,
                expectedLeaseId: String?,
            ): ValidatedLiveViewInput {
                dispatched += action
                return base.dispatchInput(sessionId, action, nowMs, expectedLeaseId)
            }
        }
        val clock = AtomicLong(1_765_010_000_000L)
        val vm = LiveViewViewModel(client = recordingClient, nowProvider = { clock.get() })
        vm.load()
        vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq = 2L,
                frameWidth = 1440,
                frameHeight = 900,
                viewportWidth = 1440,
                viewportHeight = 900,
                capturedAtMs = clock.get(),
                ageMs = 10L,
                curtainEngaged = false,
                curtainReason = null,
            ),
        )
        vm.takeControl(ttlMs = 60_000L)

        val result = vm.sendRedactedKeyTap("Return")
        assertNotNull("Expected key tap to succeed", result)
        val keyEvents = dispatched.filterIsInstance<LiveViewInputAction.KeyPress>()
        assertEquals("Key tap must send both key-down and matching key-up", 2, keyEvents.size)
        assertEquals(LiveViewInputAction.KeyPress("Return", down = true), keyEvents[0])
        assertEquals(LiveViewInputAction.KeyPress("Return", down = false), keyEvents[1])

        // Cancelled while key-down awaits + session switch mid-tap MUST still send key-up to ORIGINAL session.
        val dispatchedBySession = mutableListOf<Pair<String, LiveViewInputAction>>()
        val downGate = CompletableDeferred<Unit>()
        val base2 = PreviewLiveViewClient()
        val slowKeyClient = object : LiveViewClient by base2 {
            override suspend fun dispatchInput(
                sessionId: String,
                action: LiveViewInputAction,
                nowMs: Long,
            ): ValidatedLiveViewInput {
                dispatchedBySession += sessionId to action
                if (action is LiveViewInputAction.KeyPress && action.down) {
                    downGate.await()
                }
                return base2.dispatchInput(sessionId, action, nowMs)
            }

            override suspend fun dispatchInput(
                sessionId: String,
                action: LiveViewInputAction,
                nowMs: Long,
                expectedLeaseId: String?,
            ): ValidatedLiveViewInput {
                dispatchedBySession += sessionId to action
                if (action is LiveViewInputAction.KeyPress && action.down) {
                    downGate.await()
                }
                return base2.dispatchInput(sessionId, action, nowMs, expectedLeaseId)
            }
        }
        val vm2 = LiveViewViewModel(client = slowKeyClient, nowProvider = { clock.get() }, externalScope = this)
        vm2.launchLoad().join() // Also proves immediate-completion launchLoad does not crash on lateinit job.
        // Clear & acquire lease on BOTH lv-browser-01 and lv-phone-01.
        vm2.ingestTelemetry(
            LiveViewFrameTelemetryInput(2L, 1440, 900, 1440, 900, clock.get(), 10L, false, null),
        )
        vm2.takeControl(ttlMs = 60_000L)
        vm2.selectSession("lv-phone-01")
        vm2.ingestTelemetry(
            LiveViewFrameTelemetryInput(5L, 393, 852, 393, 852, clock.get(), 10L, false, null),
        )
        vm2.takeControl(ttlMs = 60_000L)

        // Switching between two clear leased sessions MUST wipe pendingSecureText.
        vm2.updatePendingSecureText("secret-for-phone")
        assertEquals("secret-for-phone", vm2.uiState.value.pendingSecureText)
        vm2.selectSession("lv-browser-01")
        assertEquals("Session switch must wipe pendingSecureText even between clear leased sessions", "", vm2.uiState.value.pendingSecureText)

        // Start key tap on lv-browser-01, switch to lv-phone-01 while key-down is suspended, then cancel tap.
        val tapJob = launch { vm2.sendRedactedKeyTap("Tab") }
        vm2.selectSession("lv-phone-01")
        tapJob.cancel()
        downGate.complete(Unit)
        tapJob.join()

        val browserKeys = dispatchedBySession.filter { it.first == "lv-browser-01" }.map { it.second }
        val phoneKeys = dispatchedBySession.filter { it.first == "lv-phone-01" }.map { it.second }
        assertTrue("Cancelled key-down must still send key-up to original session", browserKeys.contains(LiveViewInputAction.KeyPress("Tab", down = false)))
        assertTrue("Key-up must NEVER leak to newly selected session", phoneKeys.isEmpty())

        // Client-level lease enforcement rejects a stale lease ID even after a replacement lease is acquired.
        val replacementSession = base2.acquireControl("lv-browser-01", nowMs = clock.get(), ttlMs = 60_000L)
        try {
            base2.dispatchInput(
                sessionId = "lv-browser-01",
                action = LiveViewInputAction.KeyPress("Tab", down = false),
                nowMs = clock.get(),
                expectedLeaseId = "lease_stale_000000",
            )
            fail("Expected ControlLeaseRequired when lease ID changed on host")
        } catch (err: LiveViewDomainError) {
            assertTrue(err is LiveViewDomainError.ControlLeaseRequired)
            assertNotNull(replacementSession.controlLease.leaseId)
        }
    }

    @Test
    fun liveViewLocalLeaseGateBlocksUnauthorizedRpcDispatch() = runTest(UnconfinedTestDispatcher()) {
        val rpcCount = AtomicInteger(0)
        val base = PreviewLiveViewClient()
        val countingClient = object : LiveViewClient by base {
            override suspend fun dispatchInput(
                sessionId: String,
                action: LiveViewInputAction,
                nowMs: Long,
            ): ValidatedLiveViewInput {
                rpcCount.incrementAndGet()
                return base.dispatchInput(sessionId, action, nowMs)
            }
        }
        val clock = AtomicLong(1_765_020_000_000L)
        val vm = LiveViewViewModel(client = countingClient, nowProvider = { clock.get() })
        vm.load()
        // Clear curtain, but DO NOT acquire local control lease.
        vm.ingestTelemetry(
            LiveViewFrameTelemetryInput(
                seq = 2L,
                frameWidth = 1440,
                frameHeight = 900,
                viewportWidth = 1440,
                viewportHeight = 900,
                capturedAtMs = clock.get(),
                ageMs = 10L,
                curtainEngaged = false,
                curtainReason = null,
            ),
        )
        assertFalse(vm.isCurtainOverlayVisible)
        assertFalse(vm.hasActiveLocalControlLease)

        // Secure text must not buffer without local lease.
        vm.updatePendingSecureText("should-not-buffer")
        assertEquals("", vm.uiState.value.pendingSecureText)

        // Tap without local lease must fail closed locally without dispatching RPC.
        assertNull(vm.dispatchTap(100.0, 100.0))
        assertEquals(0, rpcCount.get())
        assertTrue(vm.uiState.value.lastError is LiveViewDomainError.ControlLeaseRequired)

        // Host PrivacyCurtainActive rejection must fail closed locally (engage curtain, revoke lease, wipe text).
        val rejectBase = PreviewLiveViewClient()
        val hostCurtainClient = object : LiveViewClient by rejectBase {
            override suspend fun dispatchInput(
                sessionId: String,
                action: LiveViewInputAction,
                nowMs: Long,
            ): ValidatedLiveViewInput {
                throw LiveViewDomainError.PrivacyCurtainActive(sessionId, PrivacyCurtainReason.SECURE_FIELD)
            }
        }
        val rejectVm = LiveViewViewModel(client = hostCurtainClient, nowProvider = { clock.get() })
        rejectVm.load()
        rejectVm.ingestTelemetry(
            LiveViewFrameTelemetryInput(2L, 1440, 900, 1440, 900, clock.get(), 10L, false, null),
        )
        rejectVm.takeControl(ttlMs = 60_000L)
        rejectVm.updatePendingSecureText("ephemeral-secret")
        assertNull(rejectVm.dispatchTap(100.0, 100.0))
        assertTrue("Host PrivacyCurtainActive must engage local curtain immediately", rejectVm.isCurtainOverlayVisible)
        assertEquals(PrivacyCurtainReason.SECURE_FIELD, rejectVm.activeCurtainReason)
        assertFalse("Host PrivacyCurtainActive must revoke local lease", rejectVm.hasActiveLocalControlLease)
        assertEquals("Host PrivacyCurtainActive must wipe secure text", "", rejectVm.uiState.value.pendingSecureText)
    }

    @Test
    fun liveViewEmergencyStopCannotBeOverwrittenByInFlightAsyncResponses() = runTest(UnconfinedTestDispatcher()) {
        val telemetryGate = CompletableDeferred<Unit>()
        val base = PreviewLiveViewClient()
        val slowClient = object : LiveViewClient by base {
            override suspend fun ingestFrameTelemetry(
                sessionId: String,
                frame: LiveViewFrameTelemetryInput,
            ): LiveViewSession {
                val updated = base.ingestFrameTelemetry(sessionId, frame)
                telemetryGate.await()
                return updated
            }
        }
        val clock = AtomicLong(1_765_030_000_000L)
        val vm = LiveViewViewModel(client = slowClient, nowProvider = { clock.get() })
        vm.load()

        // Launch an in-flight clear-curtain telemetry update that resolves AFTER emergencyStop().
        val slowTelemetry = async {
            vm.ingestTelemetry(
                LiveViewFrameTelemetryInput(
                    seq = 2L,
                    frameWidth = 1440,
                    frameHeight = 900,
                    viewportWidth = 1440,
                    viewportHeight = 900,
                    capturedAtMs = clock.get(),
                    ageMs = 8L,
                    curtainEngaged = false,
                    curtainReason = null,
                ),
            )
        }

        // Trigger Emergency Stop while telemetry call is suspended.
        vm.emergencyStop()
        assertEquals(LiveViewAccessMode.OFF, vm.selectedSession?.accessMode)
        assertTrue(vm.isCurtainOverlayVisible)

        // Release the stale in-flight response.
        telemetryGate.complete(Unit)
        slowTelemetry.await()

        // Emergency Stop state MUST survive intact (no async overwrite race).
        assertEquals(LiveViewAccessMode.OFF, vm.selectedSession?.accessMode)
        assertEquals(ControlLeaseHolder.NONE, vm.selectedSession?.controlLease?.holder)
        assertEquals(
            PrivacyCurtainState.Engaged(PrivacyCurtainReason.ACCESS_OFF),
            vm.selectedSession?.privacyCurtain,
        )
        assertTrue(vm.selectedSession?.telemetry?.frameRedacted == true)
        assertTrue(vm.isCurtainOverlayVisible)

        // Refresh started WHILE client.emergencyStop() is suspended returning an older CONTROL snapshot
        // MUST NOT overwrite Emergency Stop!
        val staleControlSession = LiveViewSession(
            sessionId = "lv-browser-01",
            targetKind = LiveViewTargetKind.BROWSER_TAB,
            targetId = "tab:github-pr-6441",
            accessMode = LiveViewAccessMode.CONTROL,
            status = LiveViewSessionStatus.STREAMING,
            privacyCurtain = PrivacyCurtainState.Clear,
            telemetry = LiveViewTelemetry(1440, 900, 1440, 900, 2L, 2L, 0L, 300, 10L, clock.get(), frameRedacted = false),
        )
        val midStopRefreshGate = CompletableDeferred<Unit>()
        val midStopStopGate = CompletableDeferred<Unit>()
        val midStopClient = object : LiveViewClient by PreviewLiveViewClient() {
            var listCount = 0
            override suspend fun listSessions(): List<LiveViewSession> {
                listCount += 1
                if (listCount >= 2) midStopRefreshGate.await()
                return listOf(staleControlSession)
            }
            override suspend fun emergencyStop(sessionId: String): LiveViewSession {
                midStopStopGate.await()
                return staleControlSession.copy(
                    accessMode = LiveViewAccessMode.OFF,
                    privacyCurtain = PrivacyCurtainState.Engaged(PrivacyCurtainReason.ACCESS_OFF),
                    telemetry = staleControlSession.telemetry.copy(frameRedacted = true),
                )
            }
        }
        val vmMid = LiveViewViewModel(client = midStopClient, nowProvider = { clock.get() })
        vmMid.load()
        val stopJob = async { vmMid.emergencyStop() }
        // Start refresh WHILE emergencyStop is suspended (captures post-bump epoch).
        val refreshJob = async { vmMid.load() }
        midStopStopGate.complete(Unit)
        stopJob.await()
        // Now stale CONTROL refresh resolves AFTER emergencyStop completed.
        midStopRefreshGate.complete(Unit)
        refreshJob.await()
        assertEquals("Refresh started mid-stop must never restore CONTROL", LiveViewAccessMode.OFF, vmMid.selectedSession?.accessMode)
        assertTrue("Refresh started mid-stop must keep curtain engaged", vmMid.isCurtainOverlayVisible)
    }

    @Test
    fun liveViewFailClosedCurtainCoversZeroViewportOrAccessOffEvenIfCurtainClaimsClear() {
        val accessOffButClear = LiveViewSession(
            sessionId = "s-off",
            targetKind = LiveViewTargetKind.BROWSER_TAB,
            targetId = "tab:1",
            accessMode = LiveViewAccessMode.OFF,
            status = LiveViewSessionStatus.STREAMING,
            privacyCurtain = PrivacyCurtainState.Clear,
            telemetry = LiveViewTelemetry(
                frameWidth = 1280,
                frameHeight = 720,
                viewportWidth = 1280,
                viewportHeight = 720,
                framesReceived = 2L,
                frameRedacted = false,
            ),
        )
        val stateOff = LiveViewUiState(sessions = listOf(accessOffButClear), selectedSessionId = "s-off")
        assertTrue("ACCESS_OFF must always engage privacy curtain", stateOff.isCurtainOverlayVisible)
        assertEquals(PrivacyCurtainReason.ACCESS_OFF, stateOff.activeCurtainReason)

        val zeroViewport = accessOffButClear.copy(
            sessionId = "s-zero",
            accessMode = LiveViewAccessMode.CONTROL,
            telemetry = LiveViewTelemetry(
                frameWidth = 0,
                frameHeight = 0,
                viewportWidth = 0,
                viewportHeight = 0,
                framesReceived = 0L,
                frameRedacted = false,
            ),
        )
        val stateZero = LiveViewUiState(sessions = listOf(zeroViewport), selectedSessionId = "s-zero")
        assertTrue("Unverified zero-frame viewport must stay curtained", stateZero.isCurtainOverlayVisible)
    }

    // 7. Systemic Typography (>=12sp), Forbidden Icon, Inset & Gate Ratchets

    @Test
    fun ownedLiveViewSourcesRespectTypographyFloorInsetsForbiddenIconsAndGuards() {
        val root = findFeaturesRoot()
        val ownedFiles = listOf(
            "liveview/LiveViewComponents.kt",
            "liveview/LiveViewModels.kt",
            "liveview/LiveViewScreen.kt",
            "liveview/LiveViewState.kt",
            "liveview/LiveViewViewModel.kt",
        ).map { File(root, it) }

        val subFloorViolations = mutableListOf<String>()
        val forbiddenIconViolations = mutableListOf<String>()
        val subFloorRegex = Regex("""\blabelSmall\b|\b(11|10|9|8)\.sp\b|\bGoatSemanticBadge\b""")
        val forbiddenIconRegex = Regex("""\bPsychology\b|brain\.head\.profile""")

        for (file in ownedFiles) {
            assertTrue("Expected owned file ${file.path}", file.isFile)
            file.readLines().forEachIndexed { idx, line ->
                if (subFloorRegex.containsMatchIn(line)) {
                    subFloorViolations += "${file.name}:${idx + 1}: ${line.trim()}"
                }
                if (forbiddenIconRegex.containsMatchIn(line)) {
                    forbiddenIconViolations += "${file.name}:${idx + 1}: ${line.trim()}"
                }
            }
        }
        assertTrue(
            "Owned M4-B files must not use 11.sp/labelSmall/GoatSemanticBadge:\n${subFloorViolations.joinToString("\n")}",
            subFloorViolations.isEmpty(),
        )
        assertTrue(
            "Owned M4-B files must not use Psychology or brain.head.profile:\n${forbiddenIconViolations.joinToString("\n")}",
            forbiddenIconViolations.isEmpty(),
        )

        val screenFiles = listOf(
            "liveview/LiveViewScreen.kt",
        ).map { File(root, it) }
        for (screen in screenFiles) {
            val content = screen.readText()
            assertTrue("${screen.name} must use ViewModelProvider / LocalViewModelStoreOwner", content.contains("LocalViewModelStoreOwner"))
            assertTrue("${screen.name} must apply statusBars insets", content.contains("statusBarsPadding") || content.contains("WindowInsets.statusBars"))
            assertTrue("${screen.name} must apply navigationBars insets", content.contains("navigationBarsPadding"))
            assertTrue("${screen.name} must apply imePadding", content.contains("imePadding"))
        }

        val liveViewComponents = File(root, "liveview/LiveViewComponents.kt").readText()
        assertTrue(
            "LiveViewComponents viewport pointerInput must enforce hasLocalLease gate",
            liveViewComponents.contains("if (isCurtainVisible || !hasLocalLease)"),
        )
    }

    private fun findFeaturesRoot(): File {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile/features"),
            File("app/src/main/java/si/goat/mobile/features"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile/features"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Could not locate features directory from ${File(".").absolutePath}")
    }
}
