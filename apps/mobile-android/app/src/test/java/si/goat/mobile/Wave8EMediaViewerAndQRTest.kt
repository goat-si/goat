package si.goat.mobile

import android.content.Context
import android.graphics.Bitmap
import android.net.Uri
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.features.media.viewer.ImageLightboxState
import si.goat.mobile.features.media.viewer.LightboxImageItem
import si.goat.mobile.features.media.viewer.LightboxImageSource
import si.goat.mobile.features.media.viewer.LightboxMath
import si.goat.mobile.features.media.viewer.canShareLightboxItem
import si.goat.mobile.features.media.viewer.decodeBoundedBitmapOffMain
import si.goat.mobile.features.pairing.flow.CameraSessionCoordinator
import si.goat.mobile.features.pairing.flow.LiveQrScannerController
import si.goat.mobile.features.pairing.flow.PairingQrParseResult
import si.goat.mobile.features.pairing.flow.PairingQrParser
import si.goat.mobile.features.pairing.flow.PairingQrRejectionReason
import si.goat.mobile.features.pairing.flow.QrScanOutcome
import si.goat.mobile.features.threads.detail.AttachmentRejectionReason
import si.goat.mobile.features.threads.detail.DEFAULT_THUMBNAIL_MAX_DIMENSION_PX
import si.goat.mobile.features.threads.detail.DraftPhotoAttachment
import si.goat.mobile.features.threads.detail.ImageScalingHelper
import si.goat.mobile.features.threads.detail.PhotoAttachmentDraftState
import si.goat.mobile.features.threads.detail.PhotoPickerLaunchMode
import si.goat.mobile.features.threads.detail.formatAttachmentByteSize
import si.goat.mobile.features.threads.detail.formatAttachmentRejectionSummary
import si.goat.mobile.features.threads.detail.resolvePhotoPickerLaunchMode
import si.goat.mobile.features.threads.detail.resolvePickerDeliveryDecision
import java.io.File
import java.io.FileOutputStream

/**
 * Wave 8E-Android pure-JVM unit tests covering:
 * - ImageLightboxView zoom bounds, double-tap toggle, fitted-image pan bounds, drag-to-dismiss,
 *   multi-image index clamping.
 * - LiveQRScannerView pairing payload parser/validator, scheme/host/query allowlist, monotonic
 *   deduplication, Camera2 session coordinator serialization, and zero raw-token leakage.
 * - PhotoAttachmentPickerView bounded attachment strip, size/MIME/duplicate validation, state
 *   transitions, photo picker launch mode guard, and off-main-thread image scaling math.
 */
class Wave8EMediaViewerAndQRTest {

    // -------------------------------------------------------------------------
    // 1. Image Lightbox Viewer
    // -------------------------------------------------------------------------

    @Test
    fun lightboxZoomClampsStrictlyWithinOneToFourRange() {
        assertEquals(1f, LightboxMath.clampZoom(0.2f), 0.0001f)
        assertEquals(1f, LightboxMath.clampZoom(-3f), 0.0001f)
        assertEquals(1f, LightboxMath.clampZoom(Float.NaN), 0.0001f)
        assertEquals(1f, LightboxMath.clampZoom(Float.POSITIVE_INFINITY), 0.0001f)
        assertEquals(1f, LightboxMath.clampZoom(Float.NEGATIVE_INFINITY), 0.0001f)
        assertEquals(1f, LightboxMath.clampZoom(1f), 0.0001f)
        assertEquals(2.35f, LightboxMath.clampZoom(2.35f), 0.0001f)
        assertEquals(4f, LightboxMath.clampZoom(4f), 0.0001f)
        assertEquals(4f, LightboxMath.clampZoom(9.5f), 0.0001f)
    }

    @Test
    fun lightboxDoubleTapTogglesBetweenDefaultAndZoomedAndResetsPan() {
        val items = sampleLightboxImages(2)
        val initial = ImageLightboxState.initial(items, startIndex = 0)
        assertEquals(1f, initial.scale, 0.0001f)

        val zoomed = initial.toggleDoubleTap()
        assertEquals(LightboxMath.DOUBLE_TAP_ZOOM, zoomed.scale, 0.0001f)
        assertEquals(0f, zoomed.offsetX, 0.0001f)
        assertEquals(0f, zoomed.offsetY, 0.0001f)

        val panned = zoomed.applyPinchZoom(
            zoomFactor = 1.2f,
            panDeltaX = 120f,
            panDeltaY = -80f,
            viewportWidth = 1080f,
            viewportHeight = 1920f,
        )
        assertTrue(panned.scale > LightboxMath.MIN_ZOOM)
        assertTrue(panned.offsetX != 0f || panned.offsetY != 0f)

        val reset = panned.toggleDoubleTap()
        assertEquals(LightboxMath.MIN_ZOOM, reset.scale, 0.0001f)
        assertEquals(0f, reset.offsetX, 0.0001f)
        assertEquals(0f, reset.offsetY, 0.0001f)
        assertEquals(0f, reset.verticalDragOffsetY, 0.0001f)
    }

    @Test
    fun lightboxPanOffsetClampsToFittedImageOverflowAndZerosAtMinZoom() {
        val atOne = LightboxMath.clampPanOffset(
            offsetX = 250f,
            offsetY = -300f,
            scale = 1f,
            viewportWidth = 1000f,
            viewportHeight = 2000f,
        )
        assertEquals(0f, atOne.first, 0.0001f)
        assertEquals(0f, atOne.second, 0.0001f)

        // At 2x zoom on a 1000x2000 viewport (unknown image aspect), max pan is 500px x 1000px.
        val atTwo = LightboxMath.clampPanOffset(
            offsetX = 999f,
            offsetY = -1500f,
            scale = 2f,
            viewportWidth = 1000f,
            viewportHeight = 2000f,
        )
        assertEquals(500f, atTwo.first, 0.0001f)
        assertEquals(-1000f, atTwo.second, 0.0001f)

        // Wide landscape 2000x500 image fitted into 1000x2000 viewport fits at 1000x250.
        // At 2x zoom it becomes 2000x500 -> horizontal overflow = 500px, vertical overflow = 0px!
        val fittedLandscape = LightboxMath.clampPanOffset(
            offsetX = 900f,
            offsetY = 400f,
            scale = 2f,
            viewportWidth = 1000f,
            viewportHeight = 2000f,
            imageWidth = 2000f,
            imageHeight = 500f,
        )
        assertEquals(500f, fittedLandscape.first, 0.0001f)
        assertEquals(0f, fittedLandscape.second, 0.0001f)
    }

    @Test
    fun lightboxVerticalDragDismissesOnlyAtThresholdWhenNotZoomed() {
        val threshold = 160f
        assertFalse(LightboxMath.shouldDismissOnVerticalDrag(0f, threshold, scale = 1f))
        assertFalse(LightboxMath.shouldDismissOnVerticalDrag(159.5f, threshold, scale = 1f))
        assertTrue(LightboxMath.shouldDismissOnVerticalDrag(160f, threshold, scale = 1f))
        assertTrue(LightboxMath.shouldDismissOnVerticalDrag(-180f, threshold, scale = 1f))
        // Drag-to-dismiss must never trigger while zoomed in.
        assertFalse(LightboxMath.shouldDismissOnVerticalDrag(400f, threshold, scale = 2.0f))

        val initial = ImageLightboxState.initial(sampleLightboxImages(2), startIndex = 0)
        val partialDrag = initial.updateVerticalDrag(90f)
        assertEquals(90f, partialDrag.verticalDragOffsetY, 0.0001f)
        val (snappedBack, dismissedPartial) = partialDrag.releaseVerticalDrag(threshold)
        assertFalse(dismissedPartial)
        assertEquals(0f, snappedBack.verticalDragOffsetY, 0.0001f)

        val deepDrag = initial.updateVerticalDrag(185f)
        val (_, dismissedDeep) = deepDrag.releaseVerticalDrag(threshold)
        assertTrue(dismissedDeep)

        // While zoomed, vertical drag offset stays 0.
        val zoomed = initial.toggleDoubleTap().updateVerticalDrag(220f)
        assertEquals(0f, zoomed.verticalDragOffsetY, 0.0001f)

        // Scrim alpha stays within safe matte bounds and dims as drag progresses.
        val restAlpha = LightboxMath.dismissScrimAlpha(0f, threshold, scale = 1f)
        val midAlpha = LightboxMath.dismissScrimAlpha(100f, threshold, scale = 1f)
        val maxDragAlpha = LightboxMath.dismissScrimAlpha(1000f, threshold, scale = 1f)
        assertEquals(1f, restAlpha, 0.0001f)
        assertTrue(midAlpha < restAlpha && midAlpha > maxDragAlpha)
        assertTrue(maxDragAlpha >= LightboxMath.MIN_SCRIM_ALPHA)
    }

    @Test
    fun lightboxMultiImageIndexClampsAndResetsZoomOnPageChange() {
        assertEquals(0, LightboxMath.clampPageIndex(0, count = 0))
        assertEquals(0, LightboxMath.clampPageIndex(5, count = 0))
        assertEquals(0, LightboxMath.clampPageIndex(-4, count = 3))
        assertEquals(1, LightboxMath.clampPageIndex(1, count = 3))
        assertEquals(2, LightboxMath.clampPageIndex(99, count = 3))

        val state = ImageLightboxState.initial(sampleLightboxImages(3), startIndex = 10)
        assertEquals(2, state.currentIndex)

        val zoomed = state.toggleDoubleTap()
        assertTrue(zoomed.isZoomed)

        val switched = zoomed.selectPage(-2)
        assertEquals(0, switched.currentIndex)
        assertEquals(1f, switched.scale, 0.0001f)
        assertEquals(0f, switched.offsetX, 0.0001f)
        assertEquals(0f, switched.offsetY, 0.0001f)
        assertEquals(0f, switched.verticalDragOffsetY, 0.0001f)
    }

    // -------------------------------------------------------------------------
    // 2. Live QR Pairing Scanner Parser, Validator, Deduplicator & Redaction
    // -------------------------------------------------------------------------

    @Test
    fun qrParserAcceptsValidGoatAndHttpsPairingLinksAndClassifiesRoutes() {
        val token = "PEN_INVITE_TOKEN_AbCdEf1234567890"
        val validCases = listOf(
            "goat://pair?pen=$token" to ConnectionRouteKind.PEN_RELAY,
            "goat2://pair?pen=$token" to ConnectionRouteKind.PEN_RELAY,
            "goat2-dev://pair?pen=$token" to ConnectionRouteKind.PEN_RELAY,
            "goat2-native://pair?pen=$token&route=tailscale" to ConnectionRouteKind.TAILSCALE,
            "goat2-native-dev://pair?pen=$token&route=lan" to ConnectionRouteKind.DIRECT_LAN,
            "https://pair.goat.si/pair?pen=$token" to ConnectionRouteKind.PEN_RELAY,
            "https://pair.goat.si/?pen=$token&route=direct_lan" to ConnectionRouteKind.DIRECT_LAN,
            "https://goat.si/pair?pen=$token" to ConnectionRouteKind.PEN_RELAY,
            "  GOAT2://pair?pen=$token  " to ConnectionRouteKind.PEN_RELAY,
        )

        validCases.forEach { (raw, expectedRoute) ->
            val result = PairingQrParser.parse(raw)
            assertTrue("expected valid pairing QR for $raw, got $result", result is PairingQrParseResult.Valid)
            val parsed = (result as PairingQrParseResult.Valid).payload
            assertEquals(expectedRoute, parsed.routeKind)
            assertEquals(raw.trim(), parsed.rawPayload)
        }
    }

    @Test
    fun qrParserRejectsUnsafeSchemesUntrustedHostsEncodedTricksAndMalformedLinks() {
        val token = "VALID_TOKEN_12345678"
        val rejectedCases = listOf(
            "" to PairingQrRejectionReason.EMPTY,
            "   \n\t  " to PairingQrRejectionReason.EMPTY,
            "http://pair.goat.si/pair?pen=$token" to PairingQrRejectionReason.UNSUPPORTED_SCHEME,
            "javascript:alert(1)" to PairingQrRejectionReason.UNSUPPORTED_SCHEME,
            "file:///etc/passwd" to PairingQrRejectionReason.UNSUPPORTED_SCHEME,
            "intent://pair?pen=$token#Intent;end" to PairingQrRejectionReason.UNSUPPORTED_SCHEME,
            "data:text/html,<script>alert(1)</script>" to PairingQrRejectionReason.UNSUPPORTED_SCHEME,
            "https://evil.example/pair?pen=$token" to PairingQrRejectionReason.UNTRUSTED_HOST,
            "https://pair.goat.si.evil.example/pair?pen=$token" to PairingQrRejectionReason.UNTRUSTED_HOST,
            "https://evilpair.goat.si/pair?pen=$token" to PairingQrRejectionReason.UNTRUSTED_HOST,
            "https://pair.goat.si@evil.example/pair?pen=$token" to PairingQrRejectionReason.UNSAFE_URL_COMPONENT,
            "https://pair.goat.si:8443/pair?pen=$token" to PairingQrRejectionReason.UNSAFE_URL_COMPONENT,
            "https://pair.goat.si/pair?pen=$token#frag" to PairingQrRejectionReason.UNSAFE_URL_COMPONENT,
            "https://goat.si/settings?pen=$token" to PairingQrRejectionReason.INVALID_PATH,
            "https://goat.si/%70air?pen=$token" to PairingQrRejectionReason.INVALID_PATH,
            "goat2://pair-invalid?pen=$token" to PairingQrRejectionReason.UNTRUSTED_HOST,
            "goat2://pair/extra?pen=$token" to PairingQrRejectionReason.INVALID_PATH,
            "goat2://pair" to PairingQrRejectionReason.MISSING_OR_INVALID_TOKEN,
            "goat2://pair?pen=" to PairingQrRejectionReason.MISSING_OR_INVALID_TOKEN,
            "goat2://pair?pen=abc" to PairingQrRejectionReason.MISSING_OR_INVALID_TOKEN,
            "goat2://pair?pen=bad!token" to PairingQrRejectionReason.MISSING_OR_INVALID_TOKEN,
            "goat2://pair?pen=encoded%20token" to PairingQrRejectionReason.MISSING_OR_INVALID_TOKEN,
            "goat2://pair?pen=$token&pen=SECOND_TOKEN_999" to PairingQrRejectionReason.MISSING_OR_INVALID_TOKEN,
            "goat2://pair?pen=$token&extra=1" to PairingQrRejectionReason.MISSING_OR_INVALID_TOKEN,
            "goat2://pair?pen=$token&route=evil" to PairingQrRejectionReason.UNSAFE_URL_COMPONENT,
            "goat2://pair?pen=" + "a".repeat(2500) to PairingQrRejectionReason.PAYLOAD_TOO_LARGE,
        )

        rejectedCases.forEach { (raw, expectedReason) ->
            val result = PairingQrParser.parse(raw)
            assertTrue("expected invalid for $raw, got $result", result is PairingQrParseResult.Invalid)
            val invalid = result as PairingQrParseResult.Invalid
            assertEquals("mismatch for input: $raw", expectedReason, invalid.reason)
        }
    }

    @Test
    fun qrParserAndControllerNeverLeakRawPairingTokenInSummariesErrorsOrToString() {
        val secretToken = "SUPER_SECRET_PEN_TOKEN_987654321_XYZ"
        val validUrl = "goat2-native://pair?pen=$secretToken&route=tailscale"
        val valid = PairingQrParser.parse(validUrl) as PairingQrParseResult.Valid

        assertFalse("redactedSummary leaked token", valid.payload.redactedSummary.contains(secretToken))
        assertTrue(valid.payload.redactedSummary.contains("[REDACTED]"))
        assertFalse("toString leaked token", valid.payload.toString().contains(secretToken))
        assertFalse("dedupeFingerprint leaked token", valid.payload.dedupeFingerprint.contains(secretToken))
        assertFalse("ParseResult.toString leaked token", valid.toString().contains(secretToken))

        // Even an invalid payload carrying a secret token must never echo it in error diagnostics.
        val evilUrl = "https://evil.example/pair?pen=$secretToken"
        val invalid = PairingQrParser.parse(evilUrl) as PairingQrParseResult.Invalid
        assertFalse("userMessage leaked token", invalid.userMessage.contains(secretToken))
        assertFalse("invalid toString leaked token", invalid.toString().contains(secretToken))

        // Controller state & outcomes must also never leak the raw token.
        val controller = LiveQrScannerController()
        val outcome = controller.onFrameDecoded(validUrl, nowMs = 1_000L)
        assertTrue(outcome is QrScanOutcome.Accepted)
        assertFalse("controller state toString leaked token", controller.state.toString().contains(secretToken))
        assertFalse("outcome toString leaked token", outcome.toString().contains(secretToken))
    }

    @Test
    fun qrControllerDeduplicatesRepeatedFramesUsingMonotonicClockAndRespectsResume() {
        val token = "REPEAT_INVITE_TOKEN_42424242"
        var fakeMonotonicMs = 1_000L
        val controller = LiveQrScannerController(
            dedupeWindowMs = 3_000L,
            monotonicClockMs = { fakeMonotonicMs },
        )

        // First scan is accepted and locks scanner until resumed.
        val first = controller.onFrameDecoded("goat://pair?pen=$token")
        assertTrue(first is QrScanOutcome.Accepted)
        assertTrue(controller.state.isLockedAfterCapture)

        // Immediate repeat frame is deduplicated while locked.
        fakeMonotonicMs = 1_100L
        val lockedRepeat = controller.onFrameDecoded("goat://pair?pen=$token")
        assertTrue(lockedRepeat is QrScanOutcome.IgnoredDuplicate)

        // Resuming within the dedupe window still deduplicates the same invite across schemes.
        controller.resumeScanning()
        assertFalse(controller.state.isLockedAfterCapture)
        fakeMonotonicMs = 2_500L
        val crossSchemeDup = controller.onFrameDecoded("goat2://pair?pen=$token")
        assertTrue(crossSchemeDup is QrScanOutcome.IgnoredDuplicate)

        // A different invite token is accepted immediately after resume.
        fakeMonotonicMs = 2_600L
        val second = controller.onFrameDecoded("goat2://pair?pen=OTHER_INVITE_999999")
        assertTrue(second is QrScanOutcome.Accepted)

        // After dedupe window expires and scanner resumes, the original token can be retried.
        controller.resumeScanning()
        fakeMonotonicMs = 7_000L
        val retried = controller.onFrameDecoded("goat://pair?pen=$token")
        assertTrue(retried is QrScanOutcome.Accepted)

        // Invalid frames update feedback safely without locking the scanner.
        controller.resumeScanning()
        fakeMonotonicMs = 7_500L
        val rejected = controller.onFrameDecoded("https://untrusted.example/pair?pen=$token")
        assertTrue(rejected is QrScanOutcome.Rejected)
        assertFalse(controller.state.isLockedAfterCapture)
        assertNotNull(controller.state.errorMessage)
        assertFalse(controller.state.errorMessage!!.contains(token))

        // Explicit exit (Back / Close / Manual fallback) synchronously invalidates any queued frame
        // even while the composition is still resumed before disposal.
        val countBeforeExit = controller.state.acceptedCount
        controller.markExited()
        assertTrue(controller.state.isExited)
        fakeMonotonicMs = 20_000L
        val afterExit = controller.onFrameDecoded("goat2://pair?pen=FRESH_QUEUED_TOKEN_999999")
        assertTrue("queued frame after explicit exit must be ignored", afterExit is QrScanOutcome.IgnoredDuplicate)
        assertEquals(countBeforeExit, controller.state.acceptedCount)
        controller.resumeScanning()
        assertTrue("resumeScanning must not re-enable an exited scanner", controller.state.isExited)
    }

    @Test
    fun cameraSessionCoordinatorSerializesOpenCloseAndStaleAsyncCallbacks() {
        val coordinator = CameraSessionCoordinator()
        assertFalse(coordinator.isOpen)

        val gen1 = coordinator.beginOpen()
        assertTrue(coordinator.isOpen)
        assertTrue(coordinator.onDeviceOpened(gen1).accept)
        assertTrue(coordinator.onSessionConfigured(gen1).accept)

        // Closing invalidates gen1 so any late async callback closes its resource without surfacing errors.
        coordinator.close()
        assertFalse(coordinator.isOpen)
        val staleOpen = coordinator.onDeviceOpened(gen1)
        assertFalse(staleOpen.accept)
        assertTrue(staleOpen.closeResource)
        assertFalse(staleOpen.notifyUnavailable)

        val staleConfigure = coordinator.onSessionConfigured(gen1)
        assertFalse(staleConfigure.accept)
        assertTrue(staleConfigure.closeResource)

        val staleError = coordinator.onDeviceErrorOrDisconnect(gen1)
        assertTrue(staleError.closeResource)
        assertFalse("stale error after close must not trigger unavailable banner", staleError.notifyUnavailable)

        // Active generation error closes resource and notifies unavailable exactly once.
        val gen2 = coordinator.beginOpen()
        val liveError = coordinator.onDeviceErrorOrDisconnect(gen2)
        assertFalse(liveError.accept)
        assertTrue(liveError.closeResource)
        assertTrue(liveError.notifyUnavailable)
        assertFalse(coordinator.isOpen)

        // Subsequent configure failure for gen2 after error is already stale.
        val afterError = coordinator.onSessionConfigureFailed(gen2)
        assertFalse(afterError.notifyUnavailable)
        assertTrue(afterError.closeResource)

        // Main-thread delivery gating: gen2 already failed so queued decode must NOT deliver,
        // while queued unavailable notification IS allowed until close()/reopen().
        assertFalse(coordinator.shouldDeliverToMain(gen2))
        assertTrue(coordinator.shouldNotifyUnavailable(gen2))

        // Reopening (gen3) cancels any queued unavailable notification from gen2 and enables gen3 delivery.
        val gen3 = coordinator.beginOpen()
        assertFalse("reopen must cancel stale unavailable notification from gen2", coordinator.shouldNotifyUnavailable(gen2))
        assertTrue(coordinator.shouldDeliverToMain(gen3))
        assertFalse(coordinator.shouldDeliverToMain(gen1))

        // Explicit close() / ON_PAUSE cancels queued frame delivery for gen3.
        coordinator.close()
        assertFalse("pause/close must cancel queued frame delivery", coordinator.shouldDeliverToMain(gen3))
        assertFalse("explicit close must not show unavailable", coordinator.shouldNotifyUnavailable(gen3))
    }

    @Test
    fun pickerDeliveryDecisionSurfacesPartialRejectionsWhenNoExternalSinkExists() {
        val state = PhotoAttachmentDraftState(maxCount = 2, maxFileBytes = 1024L, maxTotalBytes = 4096L)
        val ok = DraftPhotoAttachment("a", "ok.jpg", "content://1", "image/jpeg", 512L)
        val big = DraftPhotoAttachment("b", "huge.jpg", "content://2", "image/jpeg", 2048L)

        // All accepted -> dismisses cleanly with no inline error.
        val allOk = resolvePickerDeliveryDecision(state.add(ok), hasExternalRejectionSink = false)
        assertEquals(1, allOk.added.size)
        assertTrue(allOk.shouldDismiss)
        assertNull(allOk.inlineFeedback)

        // Partial rejection WITHOUT external sink -> keeps sheet open to display inline feedback.
        val partialNoSink = resolvePickerDeliveryDecision(state.addAll(listOf(ok, big)), hasExternalRejectionSink = false)
        assertEquals(1, partialNoSink.added.size)
        assertEquals(1, partialNoSink.rejections.size)
        assertFalse("must keep sheet open so partial rejection is not lost", partialNoSink.shouldDismiss)
        assertNotNull(partialNoSink.inlineFeedback)

        // Partial rejection WITH external sink -> delegates rejections to host strip and dismisses.
        val partialWithSink = resolvePickerDeliveryDecision(state.addAll(listOf(ok, big)), hasExternalRejectionSink = true)
        assertEquals(1, partialWithSink.added.size)
        assertEquals(1, partialWithSink.rejections.size)
        assertTrue(partialWithSink.shouldDismiss)
        assertNull(partialWithSink.inlineFeedback)

        // All rejected -> stays open with inline feedback even when external sink exists.
        val allRejected = resolvePickerDeliveryDecision(state.add(big), hasExternalRejectionSink = true)
        assertTrue(allRejected.added.isEmpty())
        assertFalse(allRejected.shouldDismiss)
        assertNotNull(allRejected.inlineFeedback)
    }

    // -------------------------------------------------------------------------
    // 3. Photo Attachment Picker & Draft Strip
    // -------------------------------------------------------------------------

    @Test
    fun photoAttachmentStripEnforcesCapacitySizeMimeAndDuplicateRules() {
        var state = PhotoAttachmentDraftState(
            maxCount = 3,
            maxFileBytes = 5L * 1024L * 1024L,
            maxTotalBytes = 8L * 1024L * 1024L,
        )

        val img1 = DraftPhotoAttachment(
            id = "p1",
            displayName = "screen-1.png",
            uriString = "content://media/picker/1",
            mimeType = "image/png",
            sizeBytes = 3L * 1024L * 1024L,
            widthPx = 1080,
            heightPx = 1920,
            contentHash = "sha256:aaa",
        )
        val res1 = state.add(img1)
        assertEquals(1, res1.added.size)
        assertTrue(res1.rejections.isEmpty())
        state = res1.nextState
        assertEquals(1, state.items.size)
        assertEquals(2, state.remainingSlots)

        // Duplicate by URI rejected
        val dupUri = img1.copy(id = "p1-dup", contentHash = "sha256:different")
        val resDupUri = state.add(dupUri)
        assertTrue(resDupUri.added.isEmpty())
        assertEquals(AttachmentRejectionReason.DUPLICATE, resDupUri.rejections.single().reason)
        assertNotNull(formatAttachmentRejectionSummary(resDupUri.rejections))

        // Duplicate by content hash rejected
        val dupHash = img1.copy(id = "p1-hash-dup", uriString = "content://media/picker/99")
        val resDupHash = state.add(dupHash)
        assertEquals(AttachmentRejectionReason.DUPLICATE, resDupHash.rejections.single().reason)

        // Invalid size (0 bytes) rejected
        val zeroSize = img1.copy(id = "p-zero", uriString = "content://media/picker/2", sizeBytes = 0L, contentHash = null)
        assertEquals(
            AttachmentRejectionReason.INVALID_EMPTY_SIZE,
            state.add(zeroSize).rejections.single().reason,
        )

        // Exceeds per-file limit (6 MB > 5 MB) rejected
        val tooLarge = img1.copy(
            id = "p-big",
            uriString = "content://media/picker/3",
            sizeBytes = 6L * 1024L * 1024L,
            contentHash = null,
        )
        assertEquals(
            AttachmentRejectionReason.FILE_TOO_LARGE,
            state.add(tooLarge).rejections.single().reason,
        )

        // Unsupported MIME rejected
        val badMime = img1.copy(
            id = "p-pdf",
            uriString = "content://media/picker/4",
            mimeType = "application/pdf",
            sizeBytes = 100_000L,
            contentHash = null,
        )
        assertEquals(
            AttachmentRejectionReason.UNSUPPORTED_MIME,
            state.add(badMime).rejections.single().reason,
        )

        // Second valid photo brings total to 7 MB
        val img2 = DraftPhotoAttachment(
            id = "p2",
            displayName = "screen-2.jpg",
            uriString = "content://media/picker/5",
            mimeType = "image/jpeg",
            sizeBytes = 4L * 1024L * 1024L,
            widthPx = 1920,
            heightPx = 1080,
            contentHash = "sha256:bbb",
        )
        state = state.add(img2).nextState
        assertEquals(2, state.items.size)

        // Exceeds total byte budget (7 MB + 2 MB = 9 MB > 8 MB)
        val overTotal = img2.copy(
            id = "p3-heavy",
            uriString = "content://media/picker/6",
            sizeBytes = 2L * 1024L * 1024L,
            contentHash = "sha256:ccc",
        )
        assertEquals(
            AttachmentRejectionReason.TOTAL_SIZE_EXCEEDED,
            state.add(overTotal).rejections.single().reason,
        )

        // Third valid small photo reaches capacity (3/3)
        val img3 = img2.copy(
            id = "p3",
            displayName = "thumb.webp",
            uriString = "content://media/picker/7",
            mimeType = "image/webp",
            sizeBytes = 512L * 1024L,
            contentHash = "sha256:ddd",
        )
        state = state.add(img3).nextState
        assertEquals(3, state.items.size)
        assertTrue(state.isAtCapacity)

        // Fourth photo rejected with CAPACITY_REACHED
        val img4 = img3.copy(
            id = "p4",
            uriString = "content://media/picker/8",
            contentHash = "sha256:eee",
        )
        assertEquals(
            AttachmentRejectionReason.CAPACITY_REACHED,
            state.add(img4).rejections.single().reason,
        )

        // Remove frees capacity and preserves order
        val afterRemove = state.remove("p2")
        assertEquals(listOf("p1", "p3"), afterRemove.items.map { it.id })
        assertFalse(afterRemove.isAtCapacity)

        // Conversion to ComposerAttachment preserves name, kind, and formatted size
        val composer = img3.toComposerAttachment()
        assertEquals("p3", composer.id)
        assertEquals("thumb.webp", composer.name)
        assertEquals(AttachmentKind.IMAGE, composer.kind)
        assertEquals("512 KB", composer.sizeLabel)

        // Clear resets strip
        val cleared = afterRemove.clear()
        assertTrue(cleared.items.isEmpty())
        assertEquals(0L, cleared.totalBytes)
    }

    @Test
    fun photoPickerLaunchModeRespectsAndroidMultiPickerMinimumOfTwo() {
        assertEquals(PhotoPickerLaunchMode.Disabled, resolvePhotoPickerLaunchMode(remainingSlots = 0))
        assertEquals(PhotoPickerLaunchMode.Disabled, resolvePhotoPickerLaunchMode(remainingSlots = -1))
        assertEquals(PhotoPickerLaunchMode.Single, resolvePhotoPickerLaunchMode(remainingSlots = 1))
        assertEquals(PhotoPickerLaunchMode.Multiple(maxItems = 2), resolvePhotoPickerLaunchMode(remainingSlots = 2))
        assertEquals(PhotoPickerLaunchMode.Multiple(maxItems = 8), resolvePhotoPickerLaunchMode(remainingSlots = 8))
    }

    @Test
    fun imageScalingHelperComputesPowerOfTwoSampleSizeAndAspectPreservingBounds() {
        // Already fits inside maxDimension -> no downsampling, no upscaling
        assertEquals(1, ImageScalingHelper.computeSampleSize(800, 600, maxDimensionPx = 2048))
        assertEquals(800 to 600, ImageScalingHelper.computeScaledDimensions(800, 600, maxDimensionPx = 2048))

        // Large 4000x3000 photo scaled to max 1000px -> sampleSize=4, dims=1000x750
        assertEquals(4, ImageScalingHelper.computeSampleSize(4000, 3000, maxDimensionPx = 1000))
        assertEquals(1000 to 750, ImageScalingHelper.computeScaledDimensions(4000, 3000, maxDimensionPx = 1000))

        // Portrait 1500x3000 scaled to max 1000px -> dims=500x1000
        assertEquals(500 to 1000, ImageScalingHelper.computeScaledDimensions(1500, 3000, maxDimensionPx = 1000))

        // Invalid dimensions guarded safely
        assertEquals(1, ImageScalingHelper.computeSampleSize(0, 0, maxDimensionPx = 1024))
        assertEquals(1, ImageScalingHelper.computeSampleSize(1000, 1000, maxDimensionPx = 0))
        assertEquals(0 to 0, ImageScalingHelper.computeScaledDimensions(0, -10, maxDimensionPx = 1024))

        // Byte formatting
        assertEquals("512 B", formatAttachmentByteSize(512L))
        assertEquals("184 KB", formatAttachmentByteSize(184L * 1024L))
        assertEquals("2.5 MB", formatAttachmentByteSize((2.5 * 1024.0 * 1024.0).toLong()))
    }

    @Test
    fun wave8ESourceFilesObeyDesignInvariantsAndTouchTargets() {
        val lightbox = readMainSource("features/media/viewer/ImageLightboxView.kt")
        val scanner = readMainSource("features/pairing/flow/LiveQRScannerView.kt")
        val cameraSession = readMainSource("features/pairing/flow/QrCameraSession.kt")
        val qrModels = readMainSource("features/pairing/flow/PairingQrModels.kt")
        val scanCard = readMainSource("features/pairing/flow/PairingScanCard.kt")
        val manualSection = readMainSource("features/pairing/flow/PairingManualSection.kt")
        val pairingChrome = readMainSource("features/pairing/flow/PairingChrome.kt")
        val picker = readMainSource("features/threads/detail/PhotoAttachmentPickerView.kt")

        // DESIGN.md §2.1 & §10.2: matte obsidian, never pure Color.Black canvas, no legacy #181818
        assertTrue("lightbox uses Recessed Precision matte obsidian", lightbox.contains("GoatTokens.DarkScreen"))
        assertFalse("lightbox must not use Color.Black canvas", lightbox.contains("Color.Black"))
        assertTrue("lightbox wires BackHandler", lightbox.contains("BackHandler"))

        // DESIGN.md §8.1: >= 12sp floor — never use 11sp labelSmall in Wave 8E / pairing scanner files
        listOf(
            "ImageLightboxView.kt" to lightbox,
            "LiveQRScannerView.kt" to scanner,
            "QrCameraSession.kt" to cameraSession,
            "PairingQrModels.kt" to qrModels,
            "PairingScanCard.kt" to scanCard,
            "PairingManualSection.kt" to manualSection,
            "PhotoAttachmentPickerView.kt" to picker,
        ).forEach { (name, source) ->
            assertFalse("$name must not use 11sp labelSmall (DESIGN.md >=12sp floor)", source.contains("labelSmall"))
            assertNotEquals("$name must not be empty", "", source.trim())
        }
        listOf(
            "ImageLightboxView.kt" to lightbox,
            "PairingChrome.kt" to pairingChrome,
            "PairingManualSection.kt" to manualSection,
            "PhotoAttachmentPickerView.kt" to picker,
        ).forEach { (name, source) ->
            assertTrue("$name must enforce 48dp MinTouchTarget", source.contains("GoatTokens.MinTouchTarget"))
        }

        // Photo picker uses native PickVisualMedia, PickMultipleVisualMedia, and real TakePicture (no fabricated camera:// URI)
        assertTrue(picker.contains("PickVisualMedia"))
        assertTrue(picker.contains("PickMultipleVisualMedia"))
        assertTrue(picker.contains("ActivityResultContracts.TakePicture()"))
        assertFalse("must not use low-res TakePicturePreview", picker.contains("TakePicturePreview"))
        assertFalse("must not fabricate camera:// URI", picker.contains("camera://"))
        assertTrue("must persist pending camera URI across recreation", picker.contains("rememberSaveable"))
        assertTrue(picker.contains("Dispatchers.IO"))

        // Embedded QR viewfinder + Camera2 session enforce ON_PAUSE release, permission guard, torch, and main-thread gating
        assertTrue(scanner.contains("Lifecycle.Event.ON_PAUSE"))
        assertTrue(scanner.contains("stateHolder.close()"))
        assertTrue(cameraSession.contains("Manifest.permission.CAMERA"))
        assertTrue(cameraSession.contains("ImageReader.newInstance"))
        assertTrue(cameraSession.contains("shouldDeliverToMain"))
        assertTrue(cameraSession.contains("shouldNotifyUnavailable"))
        assertTrue(cameraSession.contains("CaptureRequest.FLASH_MODE_TORCH"))
        assertTrue(scanCard.contains("R.string.a8_composer_open_settings"))
        assertTrue(scanCard.contains("LiveQRScannerView("))
    }

    private fun sampleLightboxImages(count: Int): List<LightboxImageItem> =
        (0 until count).map { idx ->
            LightboxImageItem(
                id = "img-$idx",
                title = "Screenshot ${idx + 1}",
                contentDescription = "Screenshot ${idx + 1} preview",
                source = LightboxImageSource.LocalFilePath("/tmp/nonexistent-$idx.png"),
            )
        }

    private fun readMainSource(relativeUnderPackage: String): String {
        val relative = "src/main/java/si/goat/mobile/$relativeUnderPackage"
        val file = listOf(
            File(relative),
            File("app/$relative"),
            File("apps/mobile-android/app/$relative"),
        ).firstOrNull { it.isFile }
        assertNotNull("Expected source file $relative", file)
        return file!!.readText()
    }
}

/**
 * Robolectric Android-runtime tests verifying real `BitmapFactory` two-pass bounds decoding,
 * true source byte measurement, compact thumbnail sizing, and Share URI eligibility.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Wave8ERobolectricRuntimeTest {

    @Test
    fun lightboxAndPhotoPickerTwoPassDecodeSucceedsOnRealImageAndMeasuresTrueSourceSize() = runBlocking {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val tempFile = File.createTempFile("wave8e-real-image", ".png", context.cacheDir)
        try {
            val sourceBitmap = Bitmap.createBitmap(800, 600, Bitmap.Config.ARGB_8888)
            FileOutputStream(tempFile).use { out ->
                assertTrue(sourceBitmap.compress(Bitmap.CompressFormat.PNG, 100, out))
            }
            sourceBitmap.recycle()

            val expectedFileBytes = tempFile.length()
            assertTrue("encoded PNG must be non-empty", expectedFileBytes > 0L)

            // 1. Lightbox two-pass bounds + decode succeeds (regression proof for P1 #1).
            val lightboxDecoded = decodeBoundedBitmapOffMain(
                openStream = { tempFile.inputStream() },
                maxDimensionPx = 400,
                dispatcher = Dispatchers.Unconfined,
            )
            assertNotNull("two-pass lightbox decode must not return null on valid image", lightboxDecoded)
            assertTrue(lightboxDecoded!!.width <= 400)
            assertTrue(lightboxDecoded.height <= 400)

            // 2. PhotoAttachmentPickerView decodeAndScaleFromUri succeeds on real file URI.
            val fileUri = Uri.fromFile(tempFile)
            val scaled = ImageScalingHelper.decodeAndScaleFromUri(
                context = context,
                uri = fileUri,
                maxDimensionPx = 400,
                dispatcher = Dispatchers.Unconfined,
            )
            assertNotNull("decodeAndScaleFromUri must succeed on valid image URI", scaled)
            assertEquals(400, scaled!!.widthPx)
            assertEquals(300, scaled.heightPx)

            // 3. buildDraftAttachmentFromUri measures TRUE source file bytes (not discarded thumbnail bytes)
            //    and decodes a compact thumbnail <= DEFAULT_THUMBNAIL_MAX_DIMENSION_PX (regression proof for P1 #5).
            val draft = ImageScalingHelper.buildDraftAttachmentFromUri(
                context = context,
                uri = fileUri,
                dispatcher = Dispatchers.Unconfined,
            )
            assertNotNull("buildDraftAttachmentFromUri must succeed on valid image URI", draft)
            assertEquals("must measure true retained source byte count", expectedFileBytes, draft!!.sizeBytes)
            assertEquals(800, draft.widthPx)
            assertEquals(600, draft.heightPx)
            assertNotNull(draft.contentHash)
            assertNotNull(draft.thumbnail)
            assertTrue(draft.thumbnail!!.width <= DEFAULT_THUMBNAIL_MAX_DIMENSION_PX)
            assertTrue(draft.thumbnail!!.height <= DEFAULT_THUMBNAIL_MAX_DIMENSION_PX)

            // 4. Oversized file fast-skips thumbnail decode and classifies as FILE_TOO_LARGE.
            val oversizedDraft = ImageScalingHelper.buildDraftAttachmentFromUri(
                context = context,
                uri = fileUri,
                maxFileBytes = 100L,
                dispatcher = Dispatchers.Unconfined,
            )
            assertNotNull(oversizedDraft)
            assertNull("oversized file should not decode a thumbnail bitmap", oversizedDraft!!.thumbnail)
            assertTrue(oversizedDraft.sizeBytes > 100L)
            val rejection = PhotoAttachmentDraftState(maxFileBytes = 100L).add(oversizedDraft).rejections.single()
            assertEquals(AttachmentRejectionReason.FILE_TOO_LARGE, rejection.reason)
        } finally {
            tempFile.delete()
        }
    }

    @Test
    fun lightboxShareGuardPreventsSilentNoOpOnUnshareableSources() {
        val fileItem = LightboxImageItem(
            id = "f1",
            source = LightboxImageSource.LocalFilePath("/data/local/tmp/a.png"),
        )
        val contentItem = LightboxImageItem(
            id = "c1",
            source = LightboxImageSource.ContentUri("content://media/external/images/media/42"),
        )
        val badUriItem = LightboxImageItem(
            id = "b1",
            source = LightboxImageSource.ContentUri("file:///sdcard/a.png"),
        )

        assertFalse(canShareLightboxItem(null, hasCustomShareHandler = true))
        assertFalse("file path without custom share handler must not expose no-op Share", canShareLightboxItem(fileItem, hasCustomShareHandler = false))
        assertTrue("file path with custom share handler is shareable", canShareLightboxItem(fileItem, hasCustomShareHandler = true))
        assertTrue("content:// URI is directly shareable", canShareLightboxItem(contentItem, hasCustomShareHandler = false))
        assertFalse("file:// disguised in ContentUri is rejected", canShareLightboxItem(badUriItem, hasCustomShareHandler = false))
    }
}
