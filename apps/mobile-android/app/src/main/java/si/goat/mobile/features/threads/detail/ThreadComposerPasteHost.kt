package si.goat.mobile.features.threads.detail

import android.content.ClipboardManager
import android.content.Context
import android.net.Uri
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.platform.InterceptPlatformTextInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalTextToolbar
import androidx.compose.ui.platform.PlatformTextInputInterceptor
import androidx.compose.ui.platform.PlatformTextInputMethodRequest
import androidx.compose.ui.platform.TextToolbar
import androidx.core.view.inputmethod.EditorInfoCompat
import androidx.core.view.inputmethod.InputConnectionCompat
import androidx.core.view.inputmethod.InputContentInfoCompat
import si.goat.mobile.designsystem.components.extractClipboardImageUris

/**
 * Lets the composer field take images from the keyboard, the Paste menu and Ctrl+V.
 *
 * Modifier.contentReceiver around BasicTextField(value) only sees drag and drop in this Compose version, so the three
 * paste routes are handled here.
 */
@OptIn(ExperimentalComposeUiApi::class)
@Composable
internal fun ThreadComposerPasteHost(
    onPasteImageUris: ((List<Uri>) -> Unit)?,
    content: @Composable () -> Unit,
) {
    val context = LocalContext.current
    val currentPaste by rememberUpdatedState(onPasteImageUris)
    val clipboard = remember(context) { ComposerImageClipboard(context) }
    val keyboard = remember { ComposerKeyboardImages { uris -> currentPaste?.invoke(uris) } }
    DisposableEffect(keyboard) { onDispose { keyboard.releaseAll() } }

    fun pasteFromClipboard(): Boolean {
        val paste = currentPaste ?: return false
        val uris = clipboard.imageUris()
        if (uris.isEmpty()) return false
        paste(uris)
        return true
    }

    val platformToolbar = LocalTextToolbar.current
    val toolbar = remember(platformToolbar, clipboard) {
        ImagePasteTextToolbar(platformToolbar, { currentPaste != null && clipboard.hasImage() }, ::pasteFromClipboard)
    }
    // The interceptor restarts the input session when it changes, which would drop Hangul composition: keep one.
    val interceptor = remember(keyboard) {
        PlatformTextInputInterceptor { request, nextHandler ->
            nextHandler.startInputMethod(
                PlatformTextInputMethodRequest { editorInfo ->
                    val connection = request.createInputConnection(editorInfo)
                    if (currentPaste == null) {
                        connection
                    } else {
                        EditorInfoCompat.setContentMimeTypes(editorInfo, arrayOf("image/*"))
                        @Suppress("DEPRECATION") // The View overload needs a receiver on the whole ComposeView.
                        InputConnectionCompat.createWrapper(connection, editorInfo, keyboard)
                    }
                },
            )
        }
    }
    CompositionLocalProvider(LocalTextToolbar provides toolbar) {
        InterceptPlatformTextInput(interceptor) {
            Box(
                modifier = Modifier.onPreviewKeyEvent { event ->
                    val isPaste = event.key == Key.Paste || (event.isCtrlPressed && event.key == Key.V)
                    isPaste && event.type == KeyEventType.KeyDown && clipboard.hasImage() && pasteFromClipboard() &&
                        !clipboard.hasText() // Text copied with the image still goes to the field.
                },
            ) { content() }
        }
    }
}

private class ComposerImageClipboard(context: Context) {
    private val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager

    /** Reads the description only, so opening the menu does not trigger the system's clipboard access notice. */
    fun hasImage(): Boolean = manager?.primaryClipDescription?.hasMimeType("image/*") == true

    fun hasText(): Boolean = manager?.primaryClipDescription?.hasMimeType("text/*") == true

    fun imageUris(): List<Uri> = extractClipboardImageUris(runCatching { manager?.primaryClip }.getOrNull())
}

/** Receives images the keyboard commits. Read access ends when the content info is released, so recent ones are kept. */
private class ComposerKeyboardImages(
    private val onImages: (List<Uri>) -> Unit,
) : InputConnectionCompat.OnCommitContentListener {
    private val granted = ArrayDeque<InputContentInfoCompat>()

    override fun onCommitContent(info: InputContentInfoCompat, flags: Int, opts: android.os.Bundle?): Boolean {
        if (!info.description.hasMimeType("image/*")) return false
        if (flags and InputConnectionCompat.INPUT_CONTENT_GRANT_READ_URI_PERMISSION != 0) {
            if (runCatching { info.requestPermission() }.isFailure) return false
            granted.addLast(info)
            if (granted.size > MAX_GRANTED) granted.removeFirst().releasePermission()
        }
        onImages(listOf(info.contentUri))
        return true
    }

    fun releaseAll() {
        granted.forEach { it.releasePermission() }
        granted.clear()
    }

    private companion object {
        const val MAX_GRANTED = 8
    }
}

/** The platform text menu, with Paste available and routed to the attachments when the clipboard holds an image. */
private class ImagePasteTextToolbar(
    private val platform: TextToolbar,
    private val hasImage: () -> Boolean,
    private val pasteImage: () -> Boolean,
) : TextToolbar by platform {
    override fun showMenu(
        rect: Rect,
        onCopyRequested: (() -> Unit)?,
        onPasteRequested: (() -> Unit)?,
        onCutRequested: (() -> Unit)?,
        onSelectAllRequested: (() -> Unit)?,
    ) {
        val paste: (() -> Unit)? = if (hasImage()) {
            {
                // Compose only offers its own Paste when the clipboard has text, so text beside the image is kept.
                pasteImage()
                onPasteRequested?.invoke()
                platform.hide()
            }
        } else {
            onPasteRequested
        }
        platform.showMenu(rect, onCopyRequested, paste, onCutRequested, onSelectAllRequested)
    }
}
