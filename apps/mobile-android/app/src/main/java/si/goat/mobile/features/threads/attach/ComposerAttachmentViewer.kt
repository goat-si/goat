package si.goat.mobile.features.threads.attach

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import si.goat.mobile.features.media.viewer.ImageLightboxView
import si.goat.mobile.features.media.viewer.LightboxImageItem
import si.goat.mobile.features.media.viewer.LightboxImageSource
import si.goat.mobile.features.richcontent.media.InlineVideoFullscreenDialog
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.detail.DraftAttachmentPreviewDialog

/**
 * Opens a draft attachment over the composer and returns the opener for [ComposerAttachmentStrip]'s `onOpen`. A picture opens
 * in the full-screen image viewer (with the draft's other pictures beside it), a video in the full-screen player, any other
 * file in the preview sheet. The draft's text and attachments stay as they are. The open attachment is looked up by id, so a
 * sent or removed one closes its viewer.
 */
@Composable
internal fun rememberComposerAttachmentViewer(attachments: List<ComposerAttachment>): (ComposerAttachment) -> Unit {
    var openId by rememberSaveable { mutableStateOf<String?>(null) }
    attachments.firstOrNull { it.id == openId }?.let { open ->
        ComposerAttachmentViewer(attachment = open, attachments = attachments, onDismiss = { openId = null })
    }
    return remember { { attachment -> openId = attachment.id } }
}

/** The pictures of a draft the image viewer pages through, in strip order. Pictures without a local file are left out. */
internal fun composerLightboxImages(attachments: List<ComposerAttachment>): List<LightboxImageItem> =
    attachments.filter { isComposerImageAttachment(it) && !it.uriString.isNullOrBlank() }.map { picture ->
        LightboxImageItem(
            id = picture.id,
            title = picture.name,
            contentDescription = picture.name,
            mimeType = picture.mimeType?.takeIf { it.isNotBlank() } ?: "image/*",
            source = LightboxImageSource.ContentUri(picture.uriString.orEmpty()),
        )
    }

@Composable
private fun ComposerAttachmentViewer(attachment: ComposerAttachment, attachments: List<ComposerAttachment>, onDismiss: () -> Unit) {
    // A video the player cannot read falls back to the sheet, which still names the file.
    var videoFailed by remember(attachment.id) { mutableStateOf(false) }
    val uri = attachment.uriString?.takeIf { it.isNotBlank() }
    when {
        uri != null && isComposerImageAttachment(attachment) -> {
            val pictures = remember(attachments) { composerLightboxImages(attachments) }
            Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
                ImageLightboxView(
                    images = pictures,
                    initialIndex = pictures.indexOfFirst { it.id == attachment.id }.coerceAtLeast(0),
                    onDismiss = onDismiss,
                )
            }
        }
        uri != null && isComposerVideoAttachment(attachment) && !videoFailed -> InlineVideoFullscreenDialog(
            file = null,
            directUri = uri,
            title = attachment.name,
            initialPositionMs = 0,
            onDismiss = { onDismiss() },
            onError = { videoFailed = true },
        )
        else -> DraftAttachmentPreviewDialog(attachment, onDismiss = onDismiss)
    }
}
