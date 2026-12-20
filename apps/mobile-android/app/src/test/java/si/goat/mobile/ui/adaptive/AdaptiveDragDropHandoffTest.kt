package si.goat.mobile.ui.adaptive

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.composerattach.COMPOSER_MAX_ATTACHMENTS
import si.goat.mobile.features.composerattach.COMPOSER_MAX_FILE_BYTES
import si.goat.mobile.features.composerattach.COMPOSER_MAX_IMAGE_BYTES
import si.goat.mobile.features.composerattach.COMPOSER_MAX_TOTAL_IMAGE_BYTES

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
    fun rejectsNonContentAndMalformedUriSchemes() {
        val badUris = listOf(
            "file:///data/data/si.goat.goat2.native/shared_prefs/secrets.xml",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "intent://scan/#Intent;end",
            "https://example.com/image.png",
            "content://",
            "content:///missing-authority/file.png",
            "content://provider/path with spaces.png",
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
    fun rejectsBlockedMimeTypesAndDangerousExtensions() {
        val blockedMimes = listOf(
            "application/vnd.android.package-archive",
            "application/x-msdownload",
            "application/x-sh",
            "text/x-shellscript",
            "application/javascript",
            "application/x-unknown-binary",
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

        val dangerousFiles = listOf("evil.apk", "payload.sh", "runner.exe", "libhack.so", "dropper.jar")
        val extResult = AdaptiveDragDropGuard.validateCandidates(
            dangerousFiles.map { name ->
                AdaptiveDropCandidate.UriItem(
                    uriString = "content://provider/doc/$name",
                    displayName = name,
                    mimeType = "application/octet-stream",
                    sizeBytes = 256L,
                )
            },
        )
        assertFalse(extResult.hasAccepted)
        assertEquals(dangerousFiles.size, extResult.rejected.size)
        assertTrue(extResult.rejected.all { it.reason == AdaptiveDropRejectionReason.DISALLOWED_FILE_EXTENSION })
    }

    @Test
    fun enforcesImageFileTotalImageAndNegativeSizeLimits() {
        val candidates = listOf(
            // Exact image limit passes
            AdaptiveDropCandidate.UriItem(
                uriString = "content://provider/img/exact",
                displayName = "exact.jpg",
                mimeType = "image/jpeg",
                sizeBytes = COMPOSER_MAX_IMAGE_BYTES,
            ),
            // 1 byte over image limit fails
            AdaptiveDropCandidate.UriItem(
                uriString = "content://provider/img/over",
                displayName = "over.jpg",
                mimeType = "image/jpeg",
                sizeBytes = COMPOSER_MAX_IMAGE_BYTES + 1L,
            ),
            // Exact file limit passes
            AdaptiveDropCandidate.UriItem(
                uriString = "content://provider/doc/exact",
                displayName = "archive.zip",
                mimeType = "application/zip",
                sizeBytes = COMPOSER_MAX_FILE_BYTES,
            ),
            // 1 byte over file limit fails
            AdaptiveDropCandidate.UriItem(
                uriString = "content://provider/doc/over",
                displayName = "huge.zip",
                mimeType = "application/zip",
                sizeBytes = COMPOSER_MAX_FILE_BYTES + 1L,
            ),
            // Negative size rejected
            AdaptiveDropCandidate.UriItem(
                uriString = "content://provider/doc/neg",
                displayName = "broken.pdf",
                mimeType = "application/pdf",
                sizeBytes = -5L,
            ),
        )

        val result = AdaptiveDragDropGuard.validateCandidates(candidates)
        assertEquals(2, result.accepted.size)
        assertEquals(3, result.rejected.size)
        assertEquals(AdaptiveDropRejectionReason.EXCEEDS_IMAGE_SIZE_LIMIT, result.rejected[0].reason)
        assertEquals(AdaptiveDropRejectionReason.EXCEEDS_FILE_SIZE_LIMIT, result.rejected[1].reason)
        assertEquals(AdaptiveDropRejectionReason.INVALID_SIZE, result.rejected[2].reason)

        // Cumulative total image budget enforcement (80 MiB)
        val budgetResult = AdaptiveDragDropGuard.validateCandidates(
            candidates = listOf(
                AdaptiveDropCandidate.UriItem(
                    uriString = "content://provider/img/1",
                    displayName = "a.png",
                    mimeType = "image/png",
                    sizeBytes = 6L * 1024L * 1024L,
                ),
                AdaptiveDropCandidate.UriItem(
                    uriString = "content://provider/img/2",
                    displayName = "b.png",
                    mimeType = "image/png",
                    sizeBytes = 6L * 1024L * 1024L,
                ),
            ),
            existingImageBytes = COMPOSER_MAX_TOTAL_IMAGE_BYTES - (8L * 1024L * 1024L),
        )
        assertEquals(1, budgetResult.accepted.size)
        assertEquals(1, budgetResult.rejected.size)
        assertEquals(AdaptiveDropRejectionReason.EXCEEDS_TOTAL_IMAGE_BUDGET, budgetResult.rejected[0].reason)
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
    fun sanitizesPathTraversalAndControlCharsInDisplayNames() {
        assertEquals("passwd", AdaptiveDragDropGuard.sanitizeDisplayName("../../etc/passwd"))
        assertEquals("report.pdf", AdaptiveDragDropGuard.sanitizeDisplayName("C:\\Users\\evil\\report.pdf"))
        assertEquals("clean_name.png", AdaptiveDragDropGuard.sanitizeDisplayName("clean\u0000_name\n.png"))
        assertEquals("attachment", AdaptiveDragDropGuard.sanitizeDisplayName("..."))
        assertEquals(160, AdaptiveDragDropGuard.sanitizeDisplayName("a".repeat(250)).length)
    }

    @Test
    fun validatesTextPayloadsEmptyBatchesAndMimeDescriptionPreFilter() {
        val emptyBatch = AdaptiveDragDropGuard.validateCandidates(emptyList())
        assertFalse(emptyBatch.hasAccepted)
        assertEquals(AdaptiveDropRejectionReason.EMPTY_PAYLOAD, emptyBatch.rejected.single().reason)

        val textBatch = AdaptiveDragDropGuard.validateCandidates(
            listOf(
                AdaptiveDropCandidate.TextItem("   \n\t "),
                AdaptiveDropCandidate.TextItem("x".repeat(AdaptiveDragDropLimits.DEFAULT_MAX_TEXT_CHARS + 1)),
                AdaptiveDropCandidate.TextItem("alert(1)", mimeType = "application/javascript"),
            ),
        )
        assertFalse(textBatch.hasAccepted)
        assertEquals(
            listOf(
                AdaptiveDropRejectionReason.EMPTY_PAYLOAD,
                AdaptiveDropRejectionReason.TEXT_TOO_LARGE,
                AdaptiveDropRejectionReason.DISALLOWED_MIME_TYPE,
            ),
            textBatch.rejected.map { it.reason },
        )

        assertTrue(AdaptiveDragDropGuard.canAcceptMimeDescriptions(listOf("image/png")))
        assertTrue(AdaptiveDragDropGuard.canAcceptMimeDescriptions(listOf("*/*")))
        assertTrue(AdaptiveDragDropGuard.canAcceptMimeDescriptions(listOf("application/vnd.android.package-archive", "text/plain")))
        assertFalse(AdaptiveDragDropGuard.canAcceptMimeDescriptions(emptyList()))
        assertFalse(AdaptiveDragDropGuard.canAcceptMimeDescriptions(listOf("application/vnd.android.package-archive")))
    }

    @Test
    fun handoffChannelTracksHoverSubmitConsumeAndClear() {
        val controller = AdaptiveWorkspaceController()
        val channel = controller.dragDropHandoff

        assertFalse(channel.isDragHovering)
        assertNull(channel.pendingDrop)

        channel.onDragHoverChanged(true)
        assertTrue(channel.isDragHovering)

        val result = AdaptiveDragDropGuard.validateCandidates(
            listOf(AdaptiveDropCandidate.TextItem("Dropped into split pane")),
        )
        assertTrue(channel.submitDrop(result))
        assertFalse(channel.isDragHovering)
        assertEquals(result, channel.pendingDrop)

        val consumed = channel.consumeDrop()
        assertEquals(result, consumed)
        assertNull(channel.pendingDrop)
        assertNull(channel.consumeDrop())

        // Rejection-only drop still surfaces feedback but returns false for drop acceptance
        val rejectedOnly = AdaptiveDragDropGuard.validateCandidates(
            listOf(AdaptiveDropCandidate.UriItem("file:///etc/hosts", "hosts", "text/plain", 10L)),
        )
        assertFalse(channel.submitDrop(rejectedOnly))
        assertEquals(rejectedOnly, channel.pendingDrop)
        channel.clear()
        assertNull(channel.pendingDrop)
        assertFalse(channel.isDragHovering)
    }
}
