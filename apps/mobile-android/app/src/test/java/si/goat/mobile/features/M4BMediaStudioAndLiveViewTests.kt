package si.goat.mobile.features

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.liveview.ControlLeaseHolder
import si.goat.mobile.features.liveview.LiveViewAccessMode
import si.goat.mobile.features.liveview.LiveViewDomainError
import si.goat.mobile.features.liveview.LiveViewFrameTelemetryInput
import si.goat.mobile.features.liveview.LiveViewInputAction
import si.goat.mobile.features.liveview.LiveViewLoadState
import si.goat.mobile.features.liveview.LiveViewTargetKind
import si.goat.mobile.features.liveview.LiveViewViewModel
import si.goat.mobile.features.liveview.MAX_LIVE_VIEW_SCROLL_DELTA
import si.goat.mobile.features.liveview.PreviewLiveViewClient
import si.goat.mobile.features.liveview.PrivacyCurtainReason
import si.goat.mobile.features.liveview.PrivacyCurtainState

private class MediaLiveViewTestClock(startMs: Long = 1_765_001_000_000L) {
    private var currentMs: Long = startMs

    @Synchronized
    fun now(): Long = currentMs

    @Synchronized
    fun advance(deltaMs: Long) {
        currentMs += deltaMs
    }
}

@OptIn(ExperimentalCoroutinesApi::class)
class M4BMediaStudioAndLiveViewTests {
    // region Live View Tests

    @Test
    fun testLiveViewFailClosedCurtainDefaultsAndBlocksControlAndInput() =
        runTest(UnconfinedTestDispatcher()) {
            val clock = MediaLiveViewTestClock()
            val client = PreviewLiveViewClient()

            // Newly opened session ALWAYS defaults fail-closed to AWAITING_VERIFICATION + frameRedacted
            val opened = client.openSession(
                sessionId = "lv-fresh-01",
                targetKind = LiveViewTargetKind.BROWSER_TAB,
                targetId = "tab:new",
                accessMode = LiveViewAccessMode.CONTROL,
            )
            assertEquals(
                PrivacyCurtainState.Engaged(PrivacyCurtainReason.AWAITING_VERIFICATION),
                opened.privacyCurtain,
            )
            assertTrue(opened.telemetry.frameRedacted)

            val vm = LiveViewViewModel(client = client, nowProvider = { clock.now() })
            vm.load()
            assertEquals(LiveViewLoadState.Loaded, vm.uiState.value.loadState)
            assertEquals("lv-browser-01", vm.selectedSession?.sessionId)
            assertTrue(vm.isCurtainOverlayVisible)
            assertEquals(PrivacyCurtainReason.AWAITING_VERIFICATION, vm.activeCurtainReason)

            // Curtain blocks takeControl & tap input
            vm.takeControl()
            assertEquals(
                LiveViewDomainError.PrivacyCurtainActive(
                    sessionId = "lv-browser-01",
                    reason = PrivacyCurtainReason.AWAITING_VERIFICATION,
                ),
                vm.uiState.value.lastError,
            )
            assertFalse(vm.hasActiveLocalControlLease)

            val blockedTap = vm.dispatchTap(x = 100.0, y = 100.0)
            assertNull(blockedTap)
            assertEquals(
                LiveViewDomainError.PrivacyCurtainActive(
                    sessionId = "lv-browser-01",
                    reason = PrivacyCurtainReason.AWAITING_VERIFICATION,
                ),
                vm.uiState.value.lastError,
            )
        }

    @Test
    fun testLiveViewClearCurtainLeaseClampingAndLeaseExpiry() =
        runTest(UnconfinedTestDispatcher()) {
            val clock = MediaLiveViewTestClock(startMs = 1_765_002_000_000L)
            val client = PreviewLiveViewClient()
            val vm = LiveViewViewModel(client = client, nowProvider = { clock.now() })
            vm.load()

            // Clear curtain via verified frame telemetry -> overlay hides
            vm.ingestTelemetry(
                LiveViewFrameTelemetryInput(
                    seq = 2L,
                    frameWidth = 1440,
                    frameHeight = 900,
                    viewportWidth = 1440,
                    viewportHeight = 900,
                    capturedAtMs = clock.now(),
                    ageMs = 14L,
                    curtainEngaged = false,
                    curtainReason = null,
                ),
            )
            assertFalse(vm.isCurtainOverlayVisible)

            // Acquire control lease with 30s TTL
            vm.takeControl(ttlMs = 30_000L)
            assertTrue(vm.hasActiveLocalControlLease)
            assertEquals(ControlLeaseHolder.LOCAL_OPERATOR, vm.selectedSession?.controlLease?.holder)
            assertEquals(30, vm.leaseRemainingSeconds)

            // Clamped tap coordinates outside [0, 1440] x [0, 900]
            val clampedTap = vm.dispatchTap(x = 2_500.0, y = -40.0)
            assertNotNull("Expected clamped tap result", clampedTap)
            assertTrue(clampedTap!!.wasClamped)
            assertEquals(LiveViewInputAction.Tap(1_440.0, 0.0), clampedTap.clampedAction)

            // Clamped scroll deltas exceeding +/- 4096.0
            val clampedScroll = vm.dispatchScroll(
                x = 500.0,
                y = 400.0,
                deltaX = 9_999.0,
                deltaY = -8_000.0,
            )
            assertNotNull("Expected clamped scroll result", clampedScroll)
            assertTrue(clampedScroll!!.wasClamped)
            assertEquals(
                LiveViewInputAction.Scroll(
                    x = 500.0,
                    y = 400.0,
                    deltaX = MAX_LIVE_VIEW_SCROLL_DELTA,
                    deltaY = -MAX_LIVE_VIEW_SCROLL_DELTA,
                ),
                clampedScroll.clampedAction,
            )

            // Advance deterministic clock to lease expiry -> input rejected and lease revoked
            clock.advance(30_000L)
            val expiredResult = vm.dispatchTap(x = 100.0, y = 100.0)
            assertNull(expiredResult)
            assertEquals(
                LiveViewDomainError.LeaseExpired("lv-browser-01"),
                vm.uiState.value.lastError,
            )
            assertEquals(ControlLeaseHolder.NONE, vm.selectedSession?.controlLease?.holder)
            assertFalse(vm.hasActiveLocalControlLease)
        }

    @Test
    fun testLiveViewEmergencyStopRedactedKeystrokesAndBrowserOnlyHistoryGuard() =
        runTest(UnconfinedTestDispatcher()) {
            val clock = MediaLiveViewTestClock(startMs = 1_765_003_000_000L)
            val client = PreviewLiveViewClient()
            val vm = LiveViewViewModel(client = client, nowProvider = { clock.now() })
            vm.load()

            // Verify direct action redaction on toString()
            val secret = "s3cr3t-pass"
            val textAction = LiveViewInputAction.TextInput(secret)
            assertEquals("TextInput { text: <11 bytes> }", textAction.toString())
            assertFalse(textAction.toString().contains(secret))

            val keyAction = LiveViewInputAction.KeyPress(key = secret, down = true)
            assertEquals("KeyPress { key: <redacted>, down: true }", keyAction.toString())
            assertFalse(keyAction.toString().contains(secret))

            // Clear curtain alone preserves frameRedacted=true until a verified clear frame arrives (fail-closed)
            vm.updatePrivacyCurtain(PrivacyCurtainState.Clear)
            assertTrue(vm.selectedSession?.telemetry?.frameRedacted ?: false)
            assertTrue(vm.isCurtainOverlayVisible)

            // Verified clear frame lifts frameRedacted and hides overlay
            vm.ingestTelemetry(
                LiveViewFrameTelemetryInput(
                    seq = 2L,
                    frameWidth = 1440,
                    frameHeight = 900,
                    viewportWidth = 1440,
                    viewportHeight = 900,
                    capturedAtMs = clock.now(),
                    ageMs = 14L,
                    curtainEngaged = false,
                    curtainReason = null,
                ),
            )
            assertFalse(vm.isCurtainOverlayVisible)
            vm.takeControl(ttlMs = 60_000L)
            assertTrue(vm.hasActiveLocalControlLease)

            // Browser tab allows history navigation
            val navResult = vm.navigateHistory(back = true)
            assertEquals(LiveViewInputAction.HistoryNavigate(back = true), navResult?.clampedAction)

            // Send redacted text input & key press: wipes buffer and NEVER retains plaintext on UiState
            vm.updatePendingSecureText(secret)
            assertFalse(vm.uiState.value.toString().contains(secret))
            val validatedText = vm.sendRedactedTextInput()
            assertNotNull("Expected redacted text input to succeed", validatedText)
            assertEquals("", vm.uiState.value.pendingSecureText)
            assertNull(vm.uiState.value.lastValidatedInput)
            assertEquals(1, vm.uiState.value.keystrokeState.dispatchedCount)
            assertEquals(secret.toByteArray(Charsets.UTF_8).size, vm.uiState.value.keystrokeState.lastPayloadByteCount)
            assertEquals(clock.now(), vm.uiState.value.keystrokeState.lastDispatchedAtMs)
            assertEquals("Sent 11 bytes redacted", vm.uiState.value.keystrokeState.confirmationLabel)
            assertFalse(validatedText.toString().contains(secret))
            assertFalse(vm.uiState.value.keystrokeState.toString().contains(secret))
            assertFalse((vm.uiState.value.feedback?.message ?: "").contains(secret))

            val validatedKey = vm.sendRedactedKeyPress(key = secret, down = true)
            assertNotNull("Expected redacted key press to succeed", validatedKey)
            assertNull(vm.uiState.value.lastValidatedInput)
            assertFalse(validatedKey.toString().contains(secret))

            // Engaging privacy curtain wipes pending secure text immediately
            vm.updatePendingSecureText(secret)
            vm.updatePrivacyCurtain(PrivacyCurtainState.Engaged(PrivacyCurtainReason.SECURE_FIELD))
            assertEquals("", vm.uiState.value.pendingSecureText)
            assertNull(vm.uiState.value.lastValidatedInput)
            assertTrue(vm.isCurtainOverlayVisible)

            // Emergency stop revokes lease, forces accessMode = OFF, engages ACCESS_OFF curtain, and wipes pending text + input
            vm.ingestTelemetry(
                LiveViewFrameTelemetryInput(
                    seq = 3L,
                    frameWidth = 1440,
                    frameHeight = 900,
                    viewportWidth = 1440,
                    viewportHeight = 900,
                    capturedAtMs = clock.now(),
                    ageMs = 12L,
                    curtainEngaged = false,
                    curtainReason = null,
                ),
            )
            vm.takeControl(ttlMs = 60_000L)
            vm.dispatchTap(x = 120.0, y = 120.0)
            assertNotNull(vm.uiState.value.lastValidatedInput)
            vm.updatePendingSecureText(secret)
            vm.emergencyStop()
            assertEquals("", vm.uiState.value.pendingSecureText)
            assertNull(vm.uiState.value.lastValidatedInput)
            assertEquals(ControlLeaseHolder.NONE, vm.selectedSession?.controlLease?.holder)
            assertEquals(LiveViewAccessMode.OFF, vm.selectedSession?.accessMode)
            assertEquals(
                PrivacyCurtainState.Engaged(PrivacyCurtainReason.ACCESS_OFF),
                vm.selectedSession?.privacyCurtain,
            )
            assertTrue(vm.selectedSession?.telemetry?.frameRedacted ?: false)
            assertTrue(vm.isCurtainOverlayVisible)

            // Browser-only history guard rejects non-browser targets (phone device)
            vm.selectSession("lv-phone-01")
            vm.ingestTelemetry(
                LiveViewFrameTelemetryInput(
                    seq = 5L,
                    frameWidth = 393,
                    frameHeight = 852,
                    viewportWidth = 393,
                    viewportHeight = 852,
                    capturedAtMs = clock.now(),
                    ageMs = 16L,
                    curtainEngaged = false,
                    curtainReason = null,
                ),
            )
            vm.takeControl(ttlMs = 60_000L)
            val phoneNav = vm.navigateHistory(back = true)
            assertNull(phoneNav)
            assertTrue(
                "Expected InvalidInputAction when navigating history on phoneDevice",
                vm.uiState.value.lastError is LiveViewDomainError.InvalidInputAction,
            )
        }

    // endregion
}
