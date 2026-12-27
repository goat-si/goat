package si.goat.mobile.features.threads.attach

import android.graphics.Bitmap
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.Movie
import androidx.compose.material.icons.rounded.PlayArrow
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalViewConfiguration
import androidx.compose.ui.platform.ViewConfiguration
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import kotlin.math.max
import kotlin.math.roundToInt
import si.goat.mobile.R
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.detail.DEFAULT_THUMBNAIL_MAX_DIMENSION_PX
import si.goat.mobile.features.threads.detail.ImageScalingHelper
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** True when a composer attachment should display as a visual image thumbnail tile (PNG/JPEG/HEIC/WebP/GIF). */
internal fun isComposerImageAttachment(attachment: ComposerAttachment): Boolean =
    attachment.kind == AttachmentKind.IMAGE || isImageMimeOrExtension(attachment.name, attachment.mimeType)

/** True when a composer attachment should display as a visual video thumbnail tile with play badge. */
internal fun isComposerVideoAttachment(attachment: ComposerAttachment): Boolean =
    !isComposerImageAttachment(attachment) && isVideoMimeOrExtension(attachment.name, attachment.mimeType)

/**
 * Horizontal attachment strip shown above the composer text input once photos or files are picked,
 * mirroring RN `apps/mobile/src/components/ComposerAttachmentStrip.tsx`.
 */
@Composable
fun ComposerAttachmentStrip(
    attachments: List<ComposerAttachment>,
    onRemove: (String) -> Unit,
    modifier: Modifier = Modifier,
    decodeDispatcher: CoroutineDispatcher = Dispatchers.IO,
    /** Shows the file; null leaves the tiles as they are, for a composer without a file screen. */
    onOpen: ((ComposerAttachment) -> Unit)? = null,
    /** False while the message is being sent: the remove buttons stay in place and say they are off. */
    canRemove: Boolean = true,
) {
    if (attachments.isEmpty()) return

    LazyRow(
        modifier = modifier.fillMaxWidth(),
        contentPadding = PaddingValues(horizontal = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        items(
            items = attachments,
            key = { it.id },
        ) { attachment ->
            when {
                isComposerImageAttachment(attachment) -> ComposerPhotoAttachmentTile(
                    attachment = attachment,
                    onRemove = { onRemove(attachment.id) },
                    canRemove = canRemove,
                    onOpen = onOpen?.let { open -> { open(attachment) } },
                    decodeDispatcher = decodeDispatcher,
                )
                isComposerVideoAttachment(attachment) -> ComposerVideoAttachmentTile(
                    attachment = attachment,
                    onRemove = { onRemove(attachment.id) },
                    canRemove = canRemove,
                    onOpen = onOpen?.let { open -> { open(attachment) } },
                    decodeDispatcher = decodeDispatcher,
                )
                else -> ComposerFileAttachmentTile(
                    attachment = attachment,
                    onRemove = { onRemove(attachment.id) },
                    canRemove = canRemove,
                    onOpen = onOpen?.let { open -> { open(attachment) } },
                )
            }
        }
    }
}

@Composable
private fun ComposerVideoAttachmentTile(
    attachment: ComposerAttachment,
    onRemove: () -> Unit,
    canRemove: Boolean,
    decodeDispatcher: CoroutineDispatcher,
    onOpen: (() -> Unit)?,
) {
    val context = LocalContext.current
    val colors = GoatTheme.colors
    var thumbnail by remember(attachment.uriString) { mutableStateOf<ImageBitmap?>(null) }

    LaunchedEffect(attachment.uriString) {
        val rawUri = attachment.uriString ?: return@LaunchedEffect
        val parsed = runCatching { Uri.parse(rawUri) }.getOrNull() ?: return@LaunchedEffect
        val frame: Bitmap? = withContext(decodeDispatcher) {
            val retriever = MediaMetadataRetriever()
            try {
                retriever.setDataSource(context, parsed)
                val maxDim = DEFAULT_THUMBNAIL_MAX_DIMENSION_PX
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
                    retriever.getScaledFrameAtTime(
                        0L,
                        MediaMetadataRetriever.OPTION_CLOSEST_SYNC,
                        maxDim,
                        maxDim,
                    )
                } else {
                    val raw = retriever.getFrameAtTime(0L, MediaMetadataRetriever.OPTION_CLOSEST_SYNC)
                    if (raw == null) {
                        null
                    } else {
                        val longest = max(raw.width, raw.height)
                        if (longest <= maxDim || longest <= 0) {
                            raw
                        } else {
                            val scale = maxDim.toFloat() / longest.toFloat()
                            val dstW = (raw.width * scale).roundToInt().coerceAtLeast(1)
                            val dstH = (raw.height * scale).roundToInt().coerceAtLeast(1)
                            val scaled = Bitmap.createScaledBitmap(raw, dstW, dstH, true)
                            if (scaled !== raw) raw.recycle()
                            scaled
                        }
                    }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Throwable) {
                null
            } finally {
                runCatching { retriever.release() }
            }
        }
        if (!isActive) {
            frame?.recycle()
            return@LaunchedEffect
        }
        thumbnail = frame?.asImageBitmap()
    }

    val tileShape = RoundedCornerShape(GoatTokens.CardRadius)
    Box(
        modifier = Modifier
            .size(72.dp)
            .clip(tileShape)
            .openable(attachment.name, onOpen)
            .background(Color.Black),
    ) {
        Surface(
            shape = tileShape,
            color = if (thumbnail != null) Color.Black else colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxSize(),
        ) {
            Box(modifier = Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                if (thumbnail != null) {
                    Image(
                        bitmap = thumbnail!!,
                        contentDescription = attachment.name,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier.fillMaxSize(),
                    )
                    Box(
                        modifier = Modifier
                            .size(26.dp)
                            .clip(CircleShape)
                            .background(Color(0x99000000)),
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.PlayArrow,
                            contentDescription = null,
                            tint = Color.White,
                            modifier = Modifier.size(16.dp),
                        )
                    }
                } else {
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(horizontal = 6.dp, vertical = 8.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.Center,
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Movie,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(22.dp),
                        )
                        Text(
                            text = attachment.name,
                            style = MaterialTheme.typography.labelMedium,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
            }
        }
        AttachmentRemoveBadge(
            attachmentName = attachment.name,
            onRemove = onRemove,
            canRemove = canRemove,
            modifier = Modifier.align(Alignment.TopEnd),
        )
    }
}

@Composable
private fun ComposerPhotoAttachmentTile(
    attachment: ComposerAttachment,
    onRemove: () -> Unit,
    canRemove: Boolean,
    decodeDispatcher: CoroutineDispatcher,
    onOpen: (() -> Unit)?,
) {
    val context = LocalContext.current
    val colors = GoatTheme.colors
    var thumbnail by remember(attachment.uriString) { mutableStateOf<ImageBitmap?>(null) }

    LaunchedEffect(attachment.uriString) {
        val rawUri = attachment.uriString ?: return@LaunchedEffect
        val parsed = runCatching { Uri.parse(rawUri) }.getOrNull() ?: return@LaunchedEffect
        val decoded = ImageScalingHelper.decodeAndScaleFromUri(
            context = context,
            uri = parsed,
            maxDimensionPx = DEFAULT_THUMBNAIL_MAX_DIMENSION_PX,
            dispatcher = decodeDispatcher,
        )
        thumbnail = decoded?.bitmap?.asImageBitmap()
    }

    val tileShape = RoundedCornerShape(GoatTokens.CardRadius)
    Box(
        modifier = Modifier
            .size(72.dp)
            .clip(tileShape)
            .openable(attachment.name, onOpen)
            .background(colors.groupedCard),
    ) {
        Surface(
            shape = tileShape,
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxSize(),
        ) {
            if (thumbnail != null) {
                Image(
                    bitmap = thumbnail!!,
                    contentDescription = attachment.name,
                    contentScale = ContentScale.Crop,
                    modifier = Modifier.fillMaxSize(),
                )
            } else {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(horizontal = 6.dp, vertical = 8.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    Icon(
                        imageVector = Icons.Outlined.Image,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(22.dp),
                    )
                    Text(
                        text = attachment.name,
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        AttachmentRemoveBadge(
            attachmentName = attachment.name,
            onRemove = onRemove,
            canRemove = canRemove,
            modifier = Modifier.align(Alignment.TopEnd),
        )
    }
}

@Composable
private fun ComposerFileAttachmentTile(
    attachment: ComposerAttachment,
    onRemove: () -> Unit,
    canRemove: Boolean,
    onOpen: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val icon = when {
        isVideoMimeOrExtension(attachment.name, attachment.mimeType) -> Icons.Outlined.Movie
        attachment.kind == AttachmentKind.DIFF || attachment.kind == AttachmentKind.CODE_SNIPPET -> Icons.Outlined.Code
        else -> Icons.Outlined.Description
    }
    val tileShape = RoundedCornerShape(GoatTokens.CardRadius)
    Box(
        modifier = Modifier
            .height(72.dp)
            .widthIn(min = 132.dp, max = 196.dp)
            .clip(tileShape)
            .openable(attachment.name, onOpen),
    ) {
        Surface(
            shape = tileShape,
            color = colors.groupedCard,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
            modifier = Modifier.fillMaxSize(),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(start = 12.dp, top = 10.dp, bottom = 10.dp, end = 30.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(36.dp)
                        .clip(RoundedCornerShape(10.dp))
                        .background(colors.card),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                }
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = attachment.name,
                        style = MaterialTheme.typography.labelMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = attachment.sizeLabel,
                        style = GoatTokens.TabularNumericStyle,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
        AttachmentRemoveBadge(
            attachmentName = attachment.name,
            onRemove = onRemove,
            canRemove = canRemove,
            modifier = Modifier.align(Alignment.TopEnd),
        )
    }
}

/** The whole tile opens the file. The remove badge is drawn above it and keeps its own taps. */
@Composable
private fun Modifier.openable(name: String, onOpen: (() -> Unit)?): Modifier {
    if (onOpen == null) return this
    val label = stringResource(R.string.b22_attachment_open_a11y, name)
    return clickable(onClickLabel = label, role = Role.Button, onClick = onOpen).semantics { contentDescription = label }
}

/** The drawn x: a 22 dp circle, 4 dp in from the tile's top and end corner. */
private val RemoveBadgeSize = 22.dp
private val RemoveBadgeInset = 4.dp

/**
 * What a finger hits to remove: the x and 2 dp around it, in the tile's corner. A 72 dp tile keeps its middle (and a finger
 * pad around it) for opening the file, so the corner target stays this size and does not grow to the 48 dp minimum touch size.
 */
internal val RemoveTouchSize = 28.dp

@Composable
private fun AttachmentRemoveBadge(
    attachmentName: String,
    onRemove: () -> Unit,
    canRemove: Boolean,
    modifier: Modifier = Modifier,
) {
    val removeLabel = stringResource(R.string.a8_composer_remove_attachment_a11y, attachmentName)
    // Compose widens any smaller target to 48 dp for touches nothing else takes. Here that would reach the middle of the tile.
    val base = LocalViewConfiguration.current
    val cornerOnly = remember(base) {
        object : ViewConfiguration by base {
            override val minimumTouchTargetSize: DpSize get() = DpSize(RemoveTouchSize, RemoveTouchSize)
        }
    }
    CompositionLocalProvider(LocalViewConfiguration provides cornerOnly) {
        AttachmentRemoveTarget(removeLabel, onRemove, canRemove, modifier)
    }
}

@Composable
private fun AttachmentRemoveTarget(removeLabel: String, onRemove: () -> Unit, canRemove: Boolean, modifier: Modifier) {
    Box(
        modifier = modifier
            .size(RemoveTouchSize)
            .clickable(enabled = canRemove, role = Role.Button, onClick = onRemove)
            .semantics { contentDescription = removeLabel },
        contentAlignment = Alignment.TopEnd,
    ) {
        Box(
            modifier = Modifier
                .padding(top = RemoveBadgeInset, end = RemoveBadgeInset)
                .size(RemoveBadgeSize)
                .clip(CircleShape)
                .background(Color(0x99000000)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Outlined.Close,
                contentDescription = null,
                tint = Color.White,
                modifier = Modifier.size(12.dp),
            )
        }
    }
}
