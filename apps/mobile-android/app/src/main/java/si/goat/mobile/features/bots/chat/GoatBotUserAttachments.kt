package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.designsystem.l10n.describedAs
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.media.MessageAttachmentList

/**
 * Files the person sent, with the thread view's own previews: photo thumbnails with a gallery, inline video, and file
 * rows that open (GoatBotUserAttachments.tsx). Without a host to read them from, only their names show.
 */
@Composable
internal fun GoatBotUserAttachments(attachments: List<GoatBotUserAttachment>, modifier: Modifier = Modifier) {
    val scope = LocalRichContentScope.current
    if (scope == null || scope.environmentId.isBlank()) {
        AttachmentNames(attachments, modifier)
        return
    }
    val refs = remember(attachments) { goatBotAttachmentRefs(attachments) }
    MessageAttachmentList(refs, modifier)
}

/** The shared viewer's references. A file still on this phone keeps its address, so a waiting message can show it. */
internal fun goatBotAttachmentRefs(attachments: List<GoatBotUserAttachment>): List<MessageAttachmentRef> =
    attachments.map { MessageAttachmentRef(it.id, it.name, it.mimeType, it.sizeBytes, localUri = it.localUri) }

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun AttachmentNames(attachments: List<GoatBotUserAttachment>, modifier: Modifier) {
    val colors = GoatTheme.colors
    FlowRow(
        modifier = modifier,
        horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        attachments.forEach { attachment ->
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Row(
                    modifier = Modifier
                        .padding(horizontal = 10.dp, vertical = 6.dp)
                        .describedAs(stringResource(R.string.label_attachment, attachment.name)),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(
                        imageVector = if (attachment.isImage) Icons.Outlined.Image else Icons.Outlined.Description,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = attachment.name,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.widthIn(max = 180.dp),
                    )
                    if (attachment.sizeLabel.isNotBlank()) {
                        Text(
                            text = attachment.sizeLabel,
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}
