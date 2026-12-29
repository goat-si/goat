package si.goat.mobile.features.bots.work

import android.net.Uri
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ClipboardManager
import androidx.compose.ui.platform.InterceptPlatformTextInput
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.PlatformTextInputInterceptor
import androidx.compose.ui.platform.PlatformTextInputMethodRequest
import androidx.compose.ui.text.AnnotatedString
import androidx.core.view.inputmethod.EditorInfoCompat
import androidx.core.view.inputmethod.InputConnectionCompat
import si.goat.mobile.designsystem.components.extractClipboardImageUris
import si.goat.mobile.designsystem.components.rememberGuardedClipboard

/**
 * Lets the text field in [content] take pasted images, from the Paste command and from the keyboard. Compose's
 * contentReceiver reaches a value-based BasicTextField only for drag and drop (foundation 1.7), so both paths are
 * handled here. [onImages] must call its second argument once it no longer needs to read the images; null refuses them.
 */
@OptIn(ExperimentalComposeUiApi::class)
@Composable
internal fun BotImagePasteTarget(
    onImages: ((images: List<Uri>, onRead: () -> Unit) -> Unit)?,
    content: @Composable () -> Unit,
) {
    val latest by rememberUpdatedState(onImages)
    // The person also cuts here, see GuardedClipboard.
    val system = rememberGuardedClipboard()
    val clipboard = remember(system) { ImagePasteClipboard(system) { latest } }
    // One interceptor for the life of the field: a new one would restart the keyboard session mid-composition.
    val interceptor = remember {
        PlatformTextInputInterceptor { request, nextHandler ->
            nextHandler.startInputMethod(
                PlatformTextInputMethodRequest { editorInfo ->
                    acceptKeyboardImages(request.createInputConnection(editorInfo), editorInfo) { latest }
                },
            )
        }
    }
    CompositionLocalProvider(LocalClipboardManager provides clipboard) {
        InterceptPlatformTextInput(interceptor, content)
    }
}

/** Offers Paste for a copied image and hands the image over when the field asks for the text to paste. */
private class ImagePasteClipboard(
    private val system: ClipboardManager,
    private val onImages: () -> ((List<Uri>, () -> Unit) -> Unit)?,
) : ClipboardManager by system {
    override fun hasText(): Boolean = system.hasText() || (onImages() != null && holdsImage())

    override fun getText(): AnnotatedString? {
        val take = onImages()
        if (take != null && holdsImage()) {
            val images = extractClipboardImageUris(runCatching { system.nativeClipboard.primaryClip }.getOrNull())
            if (images.isNotEmpty()) {
                take(images) {}
                return null
            }
        }
        return system.getText()
    }

    /** Reads only the description, so showing the Paste menu does not count as reading the clipboard. */
    private fun holdsImage(): Boolean = runCatching { system.nativeClipboard.primaryClipDescription }.getOrNull()?.hasMimeType("image/*") == true
}

private fun acceptKeyboardImages(
    connection: InputConnection,
    editorInfo: EditorInfo,
    onImages: () -> ((List<Uri>, () -> Unit) -> Unit)?,
): InputConnection {
    EditorInfoCompat.setContentMimeTypes(editorInfo, arrayOf("image/*"))
    return InputConnectionCompat.createWrapper(connection, editorInfo) { content, flags, _ ->
        val take = onImages() ?: return@createWrapper false
        if (!content.description.hasMimeType("image/*")) return@createWrapper false
        if (flags and InputConnectionCompat.INPUT_CONTENT_GRANT_READ_URI_PERMISSION != 0) {
            try {
                content.requestPermission()
            } catch (_: Exception) {
                return@createWrapper false
            }
        }
        take(listOf(content.contentUri), content::releasePermission)
        true
    }
}
