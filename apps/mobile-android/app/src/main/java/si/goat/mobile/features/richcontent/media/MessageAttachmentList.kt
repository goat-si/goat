package si.goat.mobile.features.richcontent.media

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.InsertDriveFile
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.AudioFile
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.FolderZip
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.PictureAsPdf
import androidx.compose.material.icons.outlined.TableChart
import androidx.compose.material.icons.outlined.VideoFile
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import si.goat.mobile.R
import si.goat.mobile.core.media.DirectDiskRichMediaHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.MessageAttachmentRef
import si.goat.mobile.features.media.studio.attachmentMediaCacheKey
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.RichContentSharing
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

private val FILE_CARD_MAX_WIDTH = 280.dp

/**
 * Renders a message's attachments under a chat bubble:
 * - Raster images as a 1/2/3/4+ hairline collage ([MessageImageCollage]) opening `ImageLightboxView`
 * - Audio attachments as inline preview/playback cards ([ThreadInlineFilePreviewCard], RN `ThreadInlineFilePreview`)
 * - Video attachments as inline video poster/player cards ([ThreadInlineVideoCard], RN `ThreadMarkdownVideo`)
 * - Other files as [MessageAttachmentFileRow]: press opens PDF preview or `GoatRoute.ThreadAttachment`,
 *   long-press downloads and shares
 * - Unknown attachments (no openable payload) as [MessageAttachmentUnknownRow]
 *
 * Parity references:
 * - RN `features/threads/thread-feed/MessageAttachments.tsx`
 * - RN `features/threads/ThreadInlineFilePreview.tsx`
 * - RN `features/threads/ThreadMarkdownVideo.tsx`
 * - RN `features/threads/MessageImageCollage.tsx`
 * - RN `features/threads/MessageAttachmentImage.tsx`
 * - RN `features/threads/MessageAttachmentUnknown.tsx`
 */
internal enum class MessageAttachmentRowKind {
    UNKNOWN,
    INLINE_AUDIO,
    INLINE_VIDEO,
    FILE_ROW,
}

internal fun classifyMessageAttachmentRow(attachment: MessageAttachmentRef): MessageAttachmentRowKind = when {
    isUnknownAttachment(attachment) -> MessageAttachmentRowKind.UNKNOWN
    inlineFilePreviewKind(attachment.name, attachment.mimeType) != null -> MessageAttachmentRowKind.INLINE_AUDIO
    isVideoAttachment(attachment.name, attachment.mimeType) -> MessageAttachmentRowKind.INLINE_VIDEO
    else -> MessageAttachmentRowKind.FILE_ROW
}

/** [fitUncropped] shows every image whole. Images a tool returned are always shown whole ([isToolOutputImageName]). */
@Composable
fun MessageAttachmentList(
    attachments: List<MessageAttachmentRef>,
    modifier: Modifier = Modifier,
    fitUncropped: Boolean = false,
) {
    if (attachments.isEmpty()) return

    val scope = LocalRichContentScope.current
    val imageAttachments = remember(attachments) {
        attachments.filter { !isUnknownAttachment(it) && isImageAttachment(it.name, it.mimeType) }
    }
    val nonImageAttachments = remember(attachments) {
        attachments.filter { isUnknownAttachment(it) || !isImageAttachment(it.name, it.mimeType) }
    }

    val attachmentIdsKey = remember(attachments) { attachments.map { it.attachmentId } }
    val decodedTiles = remember(attachmentIdsKey) { mutableStateMapOf<String, DecodedMedia>() }
    var galleryStartIndex by remember { mutableStateOf<Int?>(null) }
    var activePdfAttachment by remember { mutableStateOf<MessageAttachmentRef?>(null) }

    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (imageAttachments.isNotEmpty()) {
            MessageImageCollage(
                images = imageAttachments,
                scope = scope,
                decodedTiles = decodedTiles,
                onOpenIndex = { index -> galleryStartIndex = index },
                modifier = Modifier.padding(top = 4.dp),
                fitUncropped = fitUncropped || imageAttachments.all { isToolOutputImageName(it.name) },
            )
        }

        nonImageAttachments.forEach { attachment ->
            when (classifyMessageAttachmentRow(attachment)) {
                MessageAttachmentRowKind.UNKNOWN -> MessageAttachmentUnknownRow(name = attachment.name)
                MessageAttachmentRowKind.INLINE_AUDIO -> ThreadInlineFilePreviewCard(
                    attachment = attachment,
                    scope = scope,
                )
                MessageAttachmentRowKind.INLINE_VIDEO -> ThreadInlineVideoCard(
                    attachment = attachment,
                    scope = scope,
                )
                MessageAttachmentRowKind.FILE_ROW -> MessageAttachmentFileRow(
                    attachment = attachment,
                    scope = scope,
                    onOpenPdf = { activePdfAttachment = attachment },
                )
            }
        }
    }

    val openIndex = galleryStartIndex
    if (openIndex != null && scope != null && imageAttachments.isNotEmpty()) {
        val entries = remember(imageAttachments, scope.host, scope.environmentId, scope.threadId) {
            val hostTag = richMediaHostScopeTag(scope.host)
            val directHost = scope.host as? DirectDiskRichMediaHost
            imageAttachments.map { item ->
                GalleryEntry(
                    id = "att:${item.attachmentId}",
                    title = item.name,
                    contentDescription = item.name,
                    mimeType = item.mimeType.ifBlank { "image/png" },
                    fallbackName = item.name,
                    cacheKey = "$hostTag:${attachmentMediaCacheKey(scope.environmentId, scope.threadId, item.attachmentId)}",
                    directDiskFetch = directHost?.let { host ->
                        { sink ->
                            host.fetchThreadAttachmentToFile(
                                scope.environmentId,
                                scope.threadId,
                                item.attachmentId,
                                sink,
                            )
                        }
                    },
                    load = {
                        scope.host.loadThreadAttachment(
                            scope.environmentId,
                            scope.threadId,
                            item.attachmentId,
                        )
                    },
                )
            }
        }
        val seed = remember(decodedTiles.toMap()) {
            decodedTiles.entries.associate { (id, media) -> "att:$id" to media }
        }
        MediaImageGalleryDialog(
            entries = entries,
            initialIndex = openIndex,
            seedDecoded = seed,
            onDismiss = { galleryStartIndex = null },
        )
    }

    val pdfAttachment = activePdfAttachment
    if (pdfAttachment != null && scope != null) {
        PdfPreviewDialog(
            title = pdfAttachment.name,
            loadBytes = {
                scope.host.loadThreadAttachment(
                    scope.environmentId,
                    scope.threadId,
                    pdfAttachment.attachmentId,
                )
            },
            onDismiss = { activePdfAttachment = null },
            resolvePreviewArgs = ::buildPdfPreviewArgs,
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun MessageAttachmentFileRow(
    attachment: MessageAttachmentRef,
    scope: RichContentScope?,
    onOpenPdf: () -> Unit,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val navigator = LocalGoatNavigator.current
    val coroutineScope = rememberCoroutineScope()

    val isPdf = remember(attachment.name, attachment.mimeType) {
        isPdfFile(attachment.name, attachment.mimeType)
    }
    val fileTypeLabel = remember(attachment.name, attachment.mimeType, context) {
        attachmentFileTypeLabel(attachment.name, attachment.mimeType, context.resources)
    }
    val sizeLabel = remember(attachment.sizeBytes) {
        formatAttachmentSize(attachment.sizeBytes)
    }

    var opening by remember(attachment.attachmentId) { mutableStateOf(false) }
    var alertMessage by remember { mutableStateOf<String?>(null) }

    val canNavigateThreadAttachment = scope != null &&
        !scope.threadId.isNullOrBlank() &&
        navigator.canOpen(GoatRouteName.ThreadAttachment)
    val canOpen = scope != null && (isPdf || canNavigateThreadAttachment)
    val canLongPress = !opening && scope != null

    val handlePress: () -> Unit = {
        if (isPdf) {
            onOpenPdf()
        } else if (scope != null && !scope.threadId.isNullOrBlank() && navigator.canOpen(GoatRouteName.ThreadAttachment)) {
            navigator.navigate(
                GoatRoute.ThreadAttachment(
                    ref = GoatThreadRef(scope.environmentId, scope.threadId),
                    attachmentId = attachment.attachmentId,
                    fileName = attachment.name,
                    mimeType = attachment.mimeType,
                    sizeBytes = attachment.sizeBytes,
                ),
            )
        }
    }

    val handleLongPress: () -> Unit = {
        val activeScope = scope
        if (activeScope != null && !opening) {
            opening = true
            coroutineScope.launch {
                try {
                    val result = withContext(Dispatchers.IO) {
                        activeScope.host.loadThreadAttachment(
                            activeScope.environmentId,
                            activeScope.threadId,
                            attachment.attachmentId,
                        )
                    }
                    when (result) {
                        is HostCallResult.Failure -> {
                            alertMessage = result.error.displayMessage
                                ?: context.getString(R.string.media_attachment_unavailable)
                        }
                        is HostCallResult.Success -> {
                            val payload = result.value
                            val shared = withContext(Dispatchers.IO) {
                                RichContentSharing.shareBytes(
                                    context = context,
                                    fileName = payload.name.ifBlank { attachment.name },
                                    mimeType = payload.mimeType.ifBlank { attachment.mimeType },
                                    bytes = payload.bytes,
                                )
                            }
                            if (!shared) {
                                alertMessage = context.getString(R.string.media_attachment_open_failed)
                            }
                        }
                    }
                } finally {
                    opening = false
                }
            }
        }
    }

    val cardShape = RoundedCornerShape(12.dp)
    val rowA11y = if (canOpen) stringResource(R.string.action_open_named, attachment.name) else attachment.name
    val fileStateA11y = stringResource(R.string.media_file_state_a11y, fileTypeLabel, sizeLabel)
    Surface(
        shape = cardShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier
            .widthIn(max = FILE_CARD_MAX_WIDTH)
            .fillMaxWidth()
            .padding(vertical = 2.dp)
            .clip(cardShape)
            .attachmentRowInteraction(
                canOpen = canOpen,
                tapEnabled = !opening,
                canLongPress = canLongPress,
                onOpen = handlePress,
                onLongPress = handleLongPress,
            )
            .semantics {
                contentDescription = rowA11y
                stateDescription = fileStateA11y
            },
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = GoatTokens.MinTouchTarget)
                .padding(12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Box(
                modifier = Modifier
                    .width(40.dp)
                    .height(48.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(colors.groupedCard),
                contentAlignment = Alignment.Center,
            ) {
                if (opening) {
                    CircularProgressIndicator(
                        color = colors.foregroundMuted,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(18.dp),
                    )
                } else {
                    Icon(
                        imageVector = attachmentFileIcon(attachment.name, attachment.mimeType),
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(24.dp),
                    )
                }
            }

            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = attachment.name,
                    style = MaterialTheme.typography.bodyMedium.copy(fontWeight = FontWeight.Medium),
                    color = colors.foreground,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = stringResource(R.string.files_subtitle_with_size, fileTypeLabel, sizeLabel),
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            if (canOpen) {
                Icon(
                    imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp).testTag(ATTACHMENT_OPEN_CHEVRON_TAG),
                )
            }
        }
    }

    alertMessage?.let { message ->
        AlertDialog(
            onDismissRequest = { alertMessage = null },
            title = { Text(stringResource(R.string.media_attachment_open_failed_title)) },
            text = { Text(message) },
            confirmButton = {
                TextButton(onClick = { alertMessage = null }) {
                    Text(stringResource(R.string.action_ok))
                }
            },
        )
    }
}

@Composable
private fun MessageAttachmentUnknownRow(name: String) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            imageVector = Icons.AutoMirrored.Rounded.InsertDriveFile,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(16.dp),
        )
        Text(
            text = name,
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foreground,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f),
        )
    }
}

internal fun attachmentFileIcon(name: String, mimeType: String?): ImageVector {
    val kind = classifyAttachmentPreviewKind(name, mimeType)
    return when (kind) {
        AttachmentPreviewKind.PDF -> Icons.Outlined.PictureAsPdf
        AttachmentPreviewKind.IMAGE -> Icons.Outlined.Image
        AttachmentPreviewKind.VIDEO -> Icons.Outlined.VideoFile
        AttachmentPreviewKind.AUDIO -> Icons.Outlined.AudioFile
        AttachmentPreviewKind.ARCHIVE -> Icons.Outlined.FolderZip
        AttachmentPreviewKind.HTML, AttachmentPreviewKind.MARKDOWN -> Icons.Outlined.Description
        AttachmentPreviewKind.TEXT -> {
            if (attachmentDelimiter(name, mimeType) != null) Icons.Outlined.TableChart
            else Icons.Outlined.Code
        }
        AttachmentPreviewKind.SQLITE, AttachmentPreviewKind.UNSUPPORTED -> Icons.AutoMirrored.Rounded.InsertDriveFile
    }
}
