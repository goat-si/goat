package si.goat.mobile.features.prs.detail

import si.goat.mobile.designsystem.theme.GoatTokens
import androidx.compose.ui.unit.dp
import androidx.compose.ui.Modifier
import androidx.compose.ui.Alignment
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import si.goat.mobile.features.media.viewer.ImageLightboxView
import si.goat.mobile.features.media.viewer.LightboxImageItem
import si.goat.mobile.features.media.viewer.LightboxImageSource
import si.goat.mobile.features.richcontent.media.InlineVideoFullscreenDialog
import si.goat.mobile.features.richcontent.media.decodeBoundedBitmap

private const val MAX_IMAGE_BYTES = 25 * 1024 * 1024
private const val TIMEOUT_MS = 15_000

/** True for an attachment the app shows itself; anything else belongs to the browser. */
internal fun opensInApp(attachment: PullRequestDescriptionAttachment): Boolean =
    attachment.uri.startsWith("https://", ignoreCase = true) && attachment.kind != PullRequestAttachmentKind.UNKNOWN

/**
 * Shows an image or video of a pull request over the screen. The provider only serves the attachments of a private repository to
 * a signed-in browser, so one that does not load here goes to [onUnavailable].
 */
@Composable
internal fun PullRequestAttachmentViewer(
    attachment: PullRequestDescriptionAttachment,
    onDismiss: () -> Unit,
    onUnavailable: () -> Unit,
    loadImage: suspend (String) -> ImageBitmap? = ::loadAttachmentImage,
) {
    if (attachment.kind == PullRequestAttachmentKind.VIDEO) {
        InlineVideoFullscreenDialog(
            file = null,
            directUri = attachment.uri,
            title = attachment.caption,
            initialPositionMs = 0,
            onDismiss = { onDismiss() },
            onError = onUnavailable,
        )
        return
    }
    var image by remember(attachment.uri) { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(attachment.uri) {
        val loaded = loadImage(attachment.uri)
        if (loaded == null) onUnavailable() else image = loaded
    }
    Dialog(onDismissRequest = onDismiss, properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        val bitmap = image
        if (bitmap == null) {
            // Closing the dialog cancels the download.
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(color = GoatTokens.DarkPrimaryInk, strokeWidth = 2.dp, modifier = Modifier.size(28.dp))
            }
        } else {
            ImageLightboxView(
                images = listOf(
                    LightboxImageItem(
                        id = attachment.uri,
                        title = attachment.caption,
                        contentDescription = attachment.caption,
                        source = LightboxImageSource.BitmapSource(bitmap),
                    ),
                ),
                onDismiss = onDismiss,
            )
        }
    }
}

private suspend fun loadAttachmentImage(url: String): ImageBitmap? {
    val bytes = withContext(Dispatchers.IO) {
        try {
            download(url) { ensureActive() }
        } catch (_: IOException) {
            null
        }
    }
    return bytes?.let { decodeBoundedBitmap(it) }?.asImageBitmap()
}

/** [checkWanted] throws once nobody waits for the image, which ends the download. */
private fun download(url: String, checkWanted: () -> Unit): ByteArray {
    val connection = URL(url).openConnection() as HttpURLConnection
    try {
        connection.connectTimeout = TIMEOUT_MS
        connection.readTimeout = TIMEOUT_MS
        if (connection.responseCode !in 200..299) throw IOException("HTTP ${connection.responseCode}")
        val out = ByteArrayOutputStream()
        connection.inputStream.use { stream ->
            val buffer = ByteArray(64 * 1024)
            while (true) {
                checkWanted()
                val read = stream.read(buffer)
                if (read < 0) break
                if (out.size() + read > MAX_IMAGE_BYTES) throw IOException("The image is too large.")
                out.write(buffer, 0, read)
            }
        }
        return out.toByteArray()
    } finally {
        connection.disconnect()
    }
}
