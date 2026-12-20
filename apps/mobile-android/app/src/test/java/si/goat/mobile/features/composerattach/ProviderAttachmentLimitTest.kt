package si.goat.mobile.features.composerattach

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.attach.ComposerAttachText
import si.goat.mobile.features.threads.attach.PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE
import si.goat.mobile.features.threads.attach.providerAttachmentLimitError

/** Pins RN's send-time check `getProviderAttachmentLimitError` (packages/contracts/src/chatAttachment.ts:208-225). */
class ProviderAttachmentLimitTest {
    private fun image(index: Int, bytes: Long, mime: String = "image/png", kind: AttachmentKind = AttachmentKind.IMAGE) =
        ComposerAttachment(
            id = "img-$index",
            name = "photo-$index.png",
            kind = kind,
            sizeLabel = "",
            uriString = "content://media/$index",
            mimeType = mime,
            sizeBytes = bytes,
        )

    @Test
    fun imagesUpToEightyMibPassAndOneByteMoreFails() {
        val tenMib = 10L * 1024 * 1024
        val eight = (1..8).map { image(it, tenMib) }
        assertNull(providerAttachmentLimitError(eight))
        val over = eight + image(9, 1L)
        assertEquals(PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE, providerAttachmentLimitError(over))
        assertEquals(
            "Images can total up to 80 MiB per message or question response. Use smaller images or send fewer at once.",
            PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE.resolveEnglish(),
        )
    }

    @Test
    fun imageMimeOnFileKindCountsAndNonImageFilesDoNot() {
        val tenMib = 10L * 1024 * 1024
        val files = (1..9).map { image(it, tenMib, mime = "application/pdf", kind = AttachmentKind.FILE) }
        assertNull(providerAttachmentLimitError(files))
        val webpAsFile = (1..9).map { image(it, tenMib, mime = "IMAGE/WEBP", kind = AttachmentKind.FILE) }
        assertEquals(PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE, providerAttachmentLimitError(webpAsFile))
    }

    @Test
    fun moreThanOneHundredAttachmentsUsesTheContractCountMessage() {
        val many = (1..101).map { image(it, 1L, mime = "text/plain", kind = AttachmentKind.FILE) }
        assertEquals(
            "You can attach up to 100 files per message or question response.",
            providerAttachmentLimitError(many)?.resolveEnglish(),
        )
    }

    @OptIn(ExperimentalCoroutinesApi::class)
    @Test
    fun sendKeepsTheDraftAndShowsTheContractErrorWhenImagesAreOverTheTotal() =
        runTest(UnconfinedTestDispatcher()) {
            val vm = ThreadViewModel(
                threadId = "thread-m3b",
                coreClient = PreviewGoatCoreClient(),
                scope = backgroundScope,
                resolveComposerText = ComposerAttachText::resolveEnglish,
            )
            val tenMib = 10L * 1024 * 1024
            vm.updateDraftText("ship it")
            vm.addAttachments((1..9).map { image(it, tenMib) })
            vm.sendMessage()
            assertEquals(PROVIDER_TOTAL_IMAGE_LIMIT_MESSAGE.resolveEnglish(), vm.uiState.value.feedbackMessage)
            assertEquals(9, vm.uiState.value.attachments.size)
            assertEquals("ship it", vm.uiState.value.draftText)
        }
}
