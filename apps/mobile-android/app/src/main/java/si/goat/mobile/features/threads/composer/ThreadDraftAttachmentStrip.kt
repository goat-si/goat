package si.goat.mobile.features.threads.composer

import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.attach.ComposerAttachmentStrip
import si.goat.mobile.features.threads.attach.rememberComposerAttachmentViewer

/**
 * The thread composer's attachment strip: a tap on a picture opens it full screen, a video in the player and any other file
 * in its preview, while the corner Remove badge removes it. The draft keeps its text and attachments either way.
 */
@Composable
internal fun ThreadDraftAttachmentStrip(
    attachments: List<ComposerAttachment>,
    onRemove: (String) -> Unit,
    modifier: Modifier = Modifier,
    canRemove: Boolean = true,
) {
    ComposerAttachmentStrip(
        attachments = attachments,
        onRemove = onRemove,
        modifier = modifier,
        onOpen = rememberComposerAttachmentViewer(attachments),
        canRemove = canRemove,
    )
}
