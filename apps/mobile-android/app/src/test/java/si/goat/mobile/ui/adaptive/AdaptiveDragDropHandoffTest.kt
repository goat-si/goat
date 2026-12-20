package si.goat.mobile.ui.adaptive

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_ATTACHMENTS
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_FILE_BYTES
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.threads.attach.COMPOSER_MAX_TOTAL_IMAGE_BYTES
import si.goat.mobile.features.adaptive.AdaptiveDragDropGuard
import si.goat.mobile.features.adaptive.AdaptiveDragDropLimits
import si.goat.mobile.features.adaptive.AdaptiveDropCandidate
import si.goat.mobile.features.adaptive.AdaptiveDropPayload
import si.goat.mobile.features.adaptive.AdaptiveDropRejectionReason
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceController

class AdaptiveDragDropHandoffTest {

    @Test
    fun acceptsValidContentImageVideoDocumentAndPlainTextDrops() {
        val candidates = listOf(
            AdaptiveDropCandidate.UriItem(
                uriString = "content://com.android.providers.media.documents/document/image%3A101",
                displayName = "screenshot.png",
                mimeType = "IMAGE/PNG; charset=binary",
                sizeBytes = 256_000L,
            ),
            AdaptiveDropCandidate.UriItem(
                uriString = "content://com.android.providers.media.documents/document/video%3A202",
                displayName = "demo.mp4",
                mimeType = "video/mp4",
                sizeBytes = 4_000_000L,
            ),
            AdaptiveDropCandidate.UriItem(
                uriString = "content://com.android.externalstorage.documents/document/primary%3Aspec.pdf",
                displayName = "spec.pdf",
                mimeType = "application/pdf",
                sizeBytes = 1_500_000L,
            ),
            AdaptiveDropCandidate.TextItem(
                text = "Check this stack trace from Split View",
                mimeType = "text/plain; charset=utf-8",
            ),
        )

        val result = AdaptiveDragDropGuard.validateCandidates(candidates)
        assertTrue(result.hasAccepted)
        assertFalse(result.hasRejected)
        assertEquals(4, result.accepted.size)

        val image = result.accepted[0] as AdaptiveDropPayload.Attachment
        assertEquals("screenshot.png", image.displayName)
        assertEquals("image/png", image.mimeType)
        assertTrue(image.isImage)
        assertFalse(image.isVideo)

        val video = result.accepted[1] as AdaptiveDropPayload.Attachment
        assertEquals("demo.mp4", video.displayName)
        assertFalse(video.isImage)
        assertTrue(video.isVideo)

        val doc = result.accepted[2] as AdaptiveDropPayload.Attachment
        assertEquals("application/pdf", doc.mimeType)
        assertFalse(doc.isImage)
        assertFalse(doc.isVideo)

        val text = result.accepted[3] as AdaptiveDropPayload.TextSnippet
        assertEquals("Check this stack trace from Split View", text.text)
        assertEquals("text/plain", text.mimeType)
    }

    @Test
    fun rejectsNonContentEmptyAuthorityUppercaseAndControlCharUriSchemes() {
        val badUris = listOf(
            "file:///data/data/si.goat.goat2.native/shared_prefs/secrets.xml",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "intent://scan/#Intent;end",
            "https://example.com/image.png",
            "CONTENT://provider/upper.png",
            "content://",
            "content:///missing-authority/file.png",
            "content://?foo=bar",
            "content://#frag",
            "content://user@provider/file.png",
            "content://provider/path with spaces.png",
            "content://provider/del\u007F.png",
            "",
        )
        val candidates = badUris.map {
            AdaptiveDropCandidate.UriItem(uriString = it, displayName = "item.png", mimeType = "image/png", sizeBytes = 100L)
        }

        val result = AdaptiveDragDropGuard.validateCandidates(candidates)
        assertFalse(result.hasAccepted)
        assertEquals(badUris.size, result.rejected.size)
        assertTrue(result.rejected.all { it.reason == AdaptiveDropRejectionReason.UNSUPPORTED_URI_SCHEME })
    }

    @Test
    fun rejectsBlockedMimeTypesMalformedMimesAndExtensionBypassAttempts() {
        val blockedMimes = listOf(
            "application/vnd.android.package-archive",
            "application/x-msdownload",
            "application/x-sh",
            "text/x-shellscript",
            "application/javascript",
            "application/x-unknown-binary",
            "image/png/extra",
            "text/a b",
        )
        val mimeResult = AdaptiveDragDropGuard.validateCandidates(
            blockedMimes.map { mime ->
                AdaptiveDropCandidate.UriItem(
                    uriString = "content://provider/doc/1",
                    displayName = "file.bin",
                    mimeType = mime,
                    sizeBytes = 128L,
                )
            },
        )
        assertFalse(mimeResult.hasAccepted)
        assertEquals(blockedMimes.size, mimeResult.rejected.size)
        assertTrue(mimeResult.rejected.all { it.reason == AdaptiveDropRejectionReason.DISALLOWED_MIME_TYPE })

        val bypassCandidates = listOf(
            // Standard blocked extensions
            AdaptiveDropCandidate.UriItem("content://provider/doc/1", "evil.apk", "application/octet-stream", 256L),
            AdaptiveDropCandidate.UriItem("content://provider/doc/2", "payload.sh", "application/octet-stream", 256L),
            AdaptiveDropCandidate.UriItem("content://provider/doc/3", "runner.exe", "application/octet-stream", 256L),
            // >160-char truncation bypass attempt
            AdaptiveDropCandidate.UriItem("content://provider/doc/4", "a".repeat(160) + ".apk", "application/octet-stream", 256L),
            // Double-dot rewrite bypass attempt
            AdaptiveDropCandidate.UriItem("content://provider/doc/5", "evil..apk", "application/octet-stream", 256L),
            // Trailing dot / whitespace bypass attempt
            AdaptiveDropCandidate.UriItem("content://provider/doc/6", "evil.apk.", "application/octet-stream", 256L),
            // Dotfile with blocked extension
            AdaptiveDropCandidate.UriItem("content://provider/doc/7", ".apk", "application/octet-stream", 256L),
            // displayName / percent-encoded URI mismatch bypass attempt
            AdaptiveDropCandidate.UriItem("content://provider/document/primary%3Apayload%2Eapk", "innocent", "application/octet-stream", 256L),
        )
        val extResult = AdaptiveDragDropGuard.validateCandidates(bypassCandidates)
        assertFalse(extResult.hasAccepted)
        assertEquals(bypassCandidates.size, extResult.rejected.size)
        assertTrue(extResult.rejected.all { it.reason == AdaptiveDropRejectionReason.DISALLOWED_FILE_EXTENSION })
    }

    @Test
    fun resolvesWildcardClipMimeToConcreteInferredMimeWithoutRejectingValidFiles() {
        val candidates = listOf(
            AdaptiveDropCandidate.UriItem(
                uriString = "content://provider/doc/spec.pdf",
                displayName = "spec.pdf",
                mimeType = "*/*",
                sizeBytes = 1_024L,
            ),
            AdaptiveDropCandidate.UriItem(
                uriString = "content://provider/img/photo.png",
                displayName = "photo.png",
                mimeType = "image/*",
                sizeBytes = 2_048L,
            ),
            AdaptiveDropCandidate.UriItem(
                uriString = "content://provider/doc/notes.md",
                displayName = "notes.md",
                mimeType = null,
                sizeBytes = 512L,
            ),
            AdaptiveDropCandidate.UriItem(
                uriString = "content://provider/doc/clip.mp4",
                displayName = "clip.mp4",
                mimeType = "video/*",
                sizeBytes = 4_096L,
            ),
        )

        val result = AdaptiveDragDropGuard.validateCandidates(candidates)
        assertFalse(result.hasRejected)
        assertEquals(4, result.accepted.size)
        assertEquals("application/pdf", (result.accepted[0] as AdaptiveDropPayload.Attachment).mimeType)
        assertEquals("image/png", (result.accepted[1] as AdaptiveDropPayload.Attachment).mimeType)
        assertEquals("text/plain", (result.accepted[2] as AdaptiveDropPayload.Attachment).mimeType)
        assertEquals("video/mp4", (result.accepted[3] as AdaptiveDropPayload.Attachment).mimeType)
        assertTrue(result.accepted.none { (it as AdaptiveDropPayload.Attachment).mimeType.contains('*') })
    }

    @Test
    fun enforcesImageFileTotalImageUnknownSizeZeroAndOverflowSafeLimits() {
        val candidates = listOf(
            AdaptiveDropCandidate.UriItem("content://provider/img/exact", "exact.jpg", "image/jpeg", COMPOSER_MAX_IMAGE_BYTES),
            AdaptiveDropCandidate.UriItem("content://provider/img/over", "over.jpg", "image/jpeg", COMPOSER_MAX_IMAGE_BYTES + 1L),
            AdaptiveDropCandidate.UriItem("content://provider/doc/exact", "archive.zip", "application/zip", COMPOSER_MAX_FILE_BYTES),
            AdaptiveDropCandidate.UriItem("content://provider/doc/over", "huge.zip", "application/zip", COMPOSER_MAX_FILE_BYTES + 1L),
            AdaptiveDropCandidate.UriItem("content://provider/doc/neg", "broken.pdf", "application/pdf", -5L),
            AdaptiveDropCandidate.UriItem("content://provider/doc/zero", "empty.txt", "text/plain", 0L),
            AdaptiveDropCandidate.UriItem("content://provider/img/stream", "stream.png", "image/png", null),
        )

        val result = AdaptiveDragDropGuard.validateCandidates(candidates)
        assertEquals(4, result.accepted.size)
        assertEquals(3, result.rejected.size)
        assertEquals(AdaptiveDropRejectionReason.EXCEEDS_IMAGE_SIZE_LIMIT, result.rejected[0].reason)
        assertEquals(AdaptiveDropRejectionReason.EXCEEDS_FILE_SIZE_LIMIT, result.rejected[1].reason)
        assertEquals(AdaptiveDropRejectionReason.INVALID_SIZE, result.rejected[2].reason)

        // Cumulative total image budget enforcement (80 MiB)
        val budgetResult = AdaptiveDragDropGuard.validateCandidates(
            candidates = listOf(
                AdaptiveDropCandidate.UriItem("content://provider/img/1", "a.png", "image/png", 6L * 1024L * 1024L),
                AdaptiveDropCandidate.UriItem("content://provider/img/2", "b.png", "image/png", 6L * 1024L * 1024L),
            ),
            existingImageBytes = COMPOSER_MAX_TOTAL_IMAGE_BYTES - (8L * 1024L * 1024L),
        )
        assertEquals(1, budgetResult.accepted.size)
        assertEquals(1, budgetResult.rejected.size)
        assertEquals(AdaptiveDropRejectionReason.EXCEEDS_TOTAL_IMAGE_BUDGET, budgetResult.rejected[0].reason)

        // Unknown-size image & overflow-safe Long.MAX_VALUE check when existing budget already exceeded
        val overBudgetUnknown = AdaptiveDragDropGuard.validateCandidates(
            candidates = listOf(
                AdaptiveDropCandidate.UriItem("content://provider/img/unknown", "unknown.png", "image/png", null),
                AdaptiveDropCandidate.UriItem("content://provider/img/tiny", "tiny.png", "image/png", 1L),
            ),
            existingImageBytes = Long.MAX_VALUE,
        )
        assertFalse(overBudgetUnknown.hasAccepted)
        assertEquals(2, overBudgetUnknown.rejected.size)
        assertTrue(overBudgetUnknown.rejected.all { it.reason == AdaptiveDropRejectionReason.EXCEEDS_TOTAL_IMAGE_BUDGET })
    }

    @Test
    fun enforcesPerDropAndTotalAttachmentCountBudgets() {
        val limits = AdaptiveDragDropLimits(maxItemsPerDrop = 3, maxTotalAttachments = COMPOSER_MAX_ATTACHMENTS)
        val batch = (1..5).map { idx ->
            AdaptiveDropCandidate.UriItem(
                uriString = "content://provider/doc/$idx",
                displayName = "file_$idx.txt",
                mimeType = "text/plain",
                sizeBytes = 64L,
            )
        }
        val dropLimitResult = AdaptiveDragDropGuard.validateCandidates(batch, limits = limits)
        assertEquals(3, dropLimitResult.accepted.size)
        assertEquals(2, dropLimitResult.rejected.size)
        assertTrue(dropLimitResult.rejected.all { it.reason == AdaptiveDropRejectionReason.EXCEEDS_DROP_ITEM_LIMIT })

        val totalLimitResult = AdaptiveDragDropGuard.validateCandidates(
            candidates = batch.take(3),
            existingAttachmentCount = COMPOSER_MAX_ATTACHMENTS - 1,
            limits = limits,
        )
        assertEquals(1, totalLimitResult.accepted.size)
        assertEquals(2, totalLimitResult.rejected.size)
        assertTrue(totalLimitResult.rejected.all { it.reason == AdaptiveDropRejectionReason.EXCEEDS_TOTAL_ATTACHMENT_LIMIT })
    }

    @Test
    fun sanitizesPathTraversalControlCharsAndPreservesExtensionOnTruncation() {
        assertEquals("passwd", AdaptiveDragDropGuard.sanitizeDisplayName("../../etc/passwd"))
        assertEquals("report.pdf", AdaptiveDragDropGuard.sanitizeDisplayName("C:\\Users\\evil\\report.pdf"))
        assertEquals("clean_name.png", AdaptiveDragDropGuard.sanitizeDisplayName("clean\u0000_name\n.png"))
        assertEquals("attachment", AdaptiveDragDropGuard.sanitizeDisplayName("..."))
        val truncated = AdaptiveDragDropGuard.sanitizeDisplayName("a".repeat(250) + ".png")
        assertEquals(160, truncated.length)
        assertTrue(truncated.endsWith(".png"))
    }

    @Test
    fun validatesTextPayloadsMalformedTextMimeEmptyBatchesAndMimeDescriptionPreFilter() {
        val emptyBatch = AdaptiveDragDropGuard.validateCandidates(emptyList())
        assertFalse(emptyBatch.hasAccepted)
        assertEquals(AdaptiveDropRejectionReason.EMPTY_PAYLOAD, emptyBatch.rejected.single().reason)

        val textBatch = AdaptiveDragDropGuard.validateCandidates(
            listOf(
                AdaptiveDropCandidate.TextItem("   \n\t "),
                AdaptiveDropCandidate.TextItem("x".repeat(AdaptiveDragDropLimits.DEFAULT_MAX_TEXT_CHARS + 1)),
                AdaptiveDropCandidate.TextItem("alert(1)", mimeType = "application/javascript"),
                AdaptiveDropCandidate.TextItem("hello", mimeType = "not-a-mime"),
                AdaptiveDropCandidate.TextItem("hello default", mimeType = ""),
            ),
        )
        assertEquals(1, textBatch.accepted.size)
        assertEquals("text/plain", (textBatch.accepted.single() as AdaptiveDropPayload.TextSnippet).mimeType)
        assertEquals(
            listOf(
                AdaptiveDropRejectionReason.EMPTY_PAYLOAD,
                AdaptiveDropRejectionReason.TEXT_TOO_LARGE,
                AdaptiveDropRejectionReason.DISALLOWED_MIME_TYPE,
                AdaptiveDropRejectionReason.DISALLOWED_MIME_TYPE,
            ),
            textBatch.rejected.map { it.reason },
        )

        assertTrue(AdaptiveDragDropGuard.canAcceptMimeDescriptions(listOf("image/png")))
        assertTrue(AdaptiveDragDropGuard.canAcceptMimeDescriptions(listOf("*/*")))
        assertTrue(AdaptiveDragDropGuard.canAcceptMimeDescriptions(listOf("image/*")))
        assertTrue(AdaptiveDragDropGuard.canAcceptMimeDescriptions(listOf("application/*")))
        assertTrue(AdaptiveDragDropGuard.canAcceptMimeDescriptions(listOf("application/vnd.android.package-archive", "text/plain")))
        assertFalse(AdaptiveDragDropGuard.canAcceptMimeDescriptions(emptyList()))
        assertFalse(AdaptiveDragDropGuard.canAcceptMimeDescriptions(listOf("application/vnd.android.package-archive")))
        assertFalse(AdaptiveDragDropGuard.canAcceptMimeDescriptions(listOf("font/*")))
    }

    @Test
    fun handoffChannelManagesHoverAndReleasesPermissionsOnRejectOverwriteClearAndConsume() {
        val controller = AdaptiveWorkspaceController()
        val channel = controller.dragDropHandoff

        assertFalse(channel.isDragHovering)
        assertNull(channel.pendingDrop)

        // 1. Rejected-only drop releases permissions immediately
        var rejectedReleaseCount = 0
        val rejectedOnly = AdaptiveDragDropGuard.validateCandidates(
            listOf(AdaptiveDropCandidate.UriItem("file:///etc/hosts", "hosts", "text/plain", 10L)),
        )
        assertFalse(channel.submitDrop(rejectedOnly) { rejectedReleaseCount += 1 })
        assertEquals(1, rejectedReleaseCount)
        assertEquals(rejectedOnly, channel.pendingDrop)

        // 2. Text-only accepted drop releases URI permissions immediately (no attachments)
        var textOnlyReleaseCount = 0
        val textResult = AdaptiveDragDropGuard.validateCandidates(
            listOf(AdaptiveDropCandidate.TextItem("Dropped into split pane")),
        )
        assertTrue(channel.submitDrop(textResult) { textOnlyReleaseCount += 1 })
        assertEquals(1, textOnlyReleaseCount)

        // 3. Attachment drop holds permission until overwritten or consumed
        var firstGrantReleaseCount = 0
        val attachmentResult1 = AdaptiveDragDropGuard.validateCandidates(
            listOf(AdaptiveDropCandidate.UriItem("content://provider/doc/1", "a.png", "image/png", 100L)),
        )
        assertTrue(channel.submitDrop(attachmentResult1) { firstGrantReleaseCount += 1 })
        assertEquals(0, firstGrantReleaseCount)

        // Overwriting with a second drop releases the first grant
        var secondGrantReleaseCount = 0
        val attachmentResult2 = AdaptiveDragDropGuard.validateCandidates(
            listOf(AdaptiveDropCandidate.UriItem("content://provider/doc/2", "b.png", "image/png", 100L)),
        )
        assertTrue(channel.submitDrop(attachmentResult2) { secondGrantReleaseCount += 1 })
        assertEquals(1, firstGrantReleaseCount)
        assertEquals(0, secondGrantReleaseCount)

        // consumeDropWithRelease transfers ownership and release() is idempotent
        val consumed = channel.consumeDropWithRelease()
        assertNotNull(consumed)
        assertEquals(attachmentResult2, consumed!!.result)
        assertNull(channel.pendingDrop)
        assertEquals(0, secondGrantReleaseCount)
        consumed.release()
        consumed.release()
        assertEquals(1, secondGrantReleaseCount)

        // clear() releases any held grant and resets hover
        var thirdGrantReleaseCount = 0
        channel.onDragHoverChanged(true)
        assertTrue(channel.isDragHovering)
        assertTrue(channel.submitDrop(attachmentResult1) { thirdGrantReleaseCount += 1 })
        channel.clear()
        assertEquals(1, thirdGrantReleaseCount)
        assertNull(channel.pendingDrop)
        assertFalse(channel.isDragHovering)
    }
}
