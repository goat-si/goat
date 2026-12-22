package si.goat.mobile.features.threads.composer

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.attach.ComposerAttachmentStrip
import si.goat.mobile.features.threads.attach.isComposerImageAttachment
import si.goat.mobile.features.threads.attach.isComposerVideoAttachment
import si.goat.mobile.features.threads.detail.DraftAttachmentPreviewCopy
import si.goat.mobile.features.threads.detail.DraftAttachmentPreviewDialog

// ComposerAttachmentStrip's tiles: 72dp pictures and 196dp files, with 2dp at each end of the strip.
private val PictureTileWidth = 76.dp
private val FileTileWidth = 200.dp

/**
 * The thread composer's attachment strip: a tap on a tile previews it, and its Remove badge still removes it. Each tile
 * is a one-item [ComposerAttachmentStrip], so the badge sits inside the tile's tap area and takes its own taps first.
 */
@Composable
internal fun ThreadDraftAttachmentStrip(
    attachments: List<ComposerAttachment>,
    onRemove: (String) -> Unit,
    modifier: Modifier = Modifier,
) {
    var previewId by rememberSaveable { mutableStateOf<String?>(null) }
    LazyRow(modifier = modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        items(attachments, key = { it.id }) { attachment ->
            val isPicture = isComposerImageAttachment(attachment) || isComposerVideoAttachment(attachment)
            val label = DraftAttachmentPreviewCopy.open(attachment.name)
            Box(
                Modifier
                    .width(if (isPicture) PictureTileWidth else FileTileWidth)
                    .clip(RoundedCornerShape(GoatRadius.Card))
                    .clickable(role = Role.Button, onClickLabel = label) { previewId = attachment.id }
                    .semantics { contentDescription = label },
            ) {
                ComposerAttachmentStrip(attachments = listOf(attachment), onRemove = onRemove)
            }
        }
    }
    // Looked up by id, so a sent or removed attachment closes its preview.
    attachments.firstOrNull { it.id == previewId }?.let { DraftAttachmentPreviewDialog(it, onDismiss = { previewId = null }) }
}
