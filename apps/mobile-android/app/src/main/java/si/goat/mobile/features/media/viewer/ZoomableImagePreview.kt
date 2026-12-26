package si.goat.mobile.features.media.viewer

import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import si.goat.mobile.R

/**
 * An inline picture that opens full screen in [ImageLightboxView] when tapped, with pinch zoom, double-tap,
 * drag-to-dismiss and, given [onShare], a share button. [secure] keeps the full-screen window out of screenshots and the
 * recents thumbnail, for a picture shown on a secure surface.
 */
@Composable
internal fun ZoomableImagePreview(
    bitmap: ImageBitmap,
    contentDescription: String?,
    modifier: Modifier = Modifier,
    title: String? = null,
    mimeType: String = "image/*",
    contentScale: ContentScale = ContentScale.Fit,
    secure: Boolean = false,
    onShare: (() -> Unit)? = null,
) {
    var open by remember(bitmap) { mutableStateOf(false) }
    Image(
        bitmap = bitmap,
        contentDescription = contentDescription,
        contentScale = contentScale,
        modifier = modifier.clickable(
            role = Role.Image,
            onClickLabel = stringResource(R.string.a8_media_open_full_screen),
        ) { open = true },
    )
    if (open) {
        val item = remember(bitmap, title, contentDescription, mimeType) {
            LightboxImageItem(
                id = "inline-${System.identityHashCode(bitmap)}",
                title = title,
                contentDescription = contentDescription,
                mimeType = mimeType,
                source = LightboxImageSource.BitmapSource(bitmap),
            )
        }
        ImageLightboxDialog(item = item, onDismiss = { open = false }, secure = secure, onShare = onShare)
    }
}

/** [ImageLightboxView] over the whole screen for one picture. */
@Composable
internal fun ImageLightboxDialog(
    item: LightboxImageItem,
    onDismiss: () -> Unit,
    secure: Boolean = false,
    onShare: (() -> Unit)? = null,
) {
    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
            securePolicy = if (secure) SecureFlagPolicy.SecureOn else SecureFlagPolicy.Inherit,
        ),
    ) {
        ImageLightboxView(
            images = listOf(item),
            onDismiss = onDismiss,
            onShare = onShare?.let { share -> { _: LightboxImageItem -> share() } },
        )
    }
}
