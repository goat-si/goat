package si.goat.mobile.features.threads.detail

import android.net.Uri
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Code
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Image
import androidx.compose.material.icons.outlined.Movie
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.designsystem.components.GoatModalSheet
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.attach.isComposerImageAttachment
import si.goat.mobile.features.threads.attach.isComposerVideoAttachment

private const val PREVIEW_MAX_DIMENSION_PX = 2_048

internal object DraftAttachmentPreviewCopy {
    fun open(name: String, ko: Boolean = ComposerCopy.isKorean()) = if (ko) "$name 미리보기" else "Preview $name"
    fun close(ko: Boolean = ComposerCopy.isKorean()) = if (ko) "미리보기 닫기" else "Close preview"
    fun unavailable(ko: Boolean = ComposerCopy.isKorean()) =
        if (ko) "이 이미지를 미리 볼 수 없습니다." else "This image cannot be previewed."
}

private sealed interface PreviewImage {
    data object Loading : PreviewImage
    data object Unavailable : PreviewImage
    data class Ready(val bitmap: ImageBitmap) : PreviewImage
}

/** One draft attachment before it is sent: the picture itself, or what kind of file it is and how large. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun DraftAttachmentPreviewDialog(attachment: ComposerAttachment, onDismiss: () -> Unit) {
    val colors = GoatTheme.colors
    GoatModalSheet(onDismissRequest = onDismiss, sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        GoatSheetHeader(
            title = attachment.name,
            onClose = onDismiss,
            closeContentDescription = DraftAttachmentPreviewCopy.close(),
        )
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (isComposerImageAttachment(attachment)) {
                DraftAttachmentImage(attachment)
            } else {
                PreviewPlaceholder {
                    Icon(
                        imageVector = when {
                            isComposerVideoAttachment(attachment) -> Icons.Outlined.Movie
                            attachment.kind == AttachmentKind.DIFF || attachment.kind == AttachmentKind.CODE_SNIPPET -> Icons.Outlined.Code
                            else -> Icons.Outlined.Description
                        },
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(40.dp),
                    )
                }
            }
            Text(
                text = listOfNotNull(
                    attachment.mimeType?.takeIf { it.isNotBlank() } ?: attachment.kind.label,
                    attachment.sizeLabel.takeIf { it.isNotBlank() },
                ).joinToString(" · "),
                style = GoatType.Caption,
                color = colors.foregroundMuted,
            )
        }
    }
}

@Composable
private fun DraftAttachmentImage(attachment: ComposerAttachment) {
    val context = LocalContext.current
    val image by produceState<PreviewImage>(PreviewImage.Loading, attachment.uriString) {
        val uri = attachment.uriString?.let { raw -> runCatching { Uri.parse(raw) }.getOrNull() }
        val decoded = uri?.let { ImageScalingHelper.decodeAndScaleFromUri(context, it, PREVIEW_MAX_DIMENSION_PX) }
        value = decoded?.bitmap?.let { PreviewImage.Ready(it.asImageBitmap()) } ?: PreviewImage.Unavailable
    }
    when (val current = image) {
        is PreviewImage.Ready -> Image(
            bitmap = current.bitmap,
            contentDescription = attachment.name,
            contentScale = ContentScale.Fit,
            modifier = Modifier.fillMaxWidth().heightIn(max = 520.dp).clip(RoundedCornerShape(GoatRadius.Card)),
        )
        PreviewImage.Loading -> PreviewPlaceholder {
            CircularProgressIndicator(color = GoatTheme.colors.foregroundMuted, strokeWidth = 2.dp, modifier = Modifier.size(24.dp))
        }
        PreviewImage.Unavailable -> PreviewPlaceholder {
            Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Icon(Icons.Outlined.Image, null, tint = GoatTheme.colors.foregroundMuted, modifier = Modifier.size(40.dp))
                Text(
                    text = DraftAttachmentPreviewCopy.unavailable(),
                    style = GoatType.Caption,
                    color = GoatTheme.colors.foregroundMuted,
                    modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                )
            }
        }
    }
}

@Composable
private fun PreviewPlaceholder(content: @Composable () -> Unit) {
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 160.dp)
            .clip(RoundedCornerShape(GoatRadius.Card))
            .background(GoatTheme.colors.groupedCard),
        contentAlignment = Alignment.Center,
    ) { content() }
}
