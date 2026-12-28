package si.goat.mobile.designsystem.components

import android.content.ClipData
import android.content.ClipDescription
import android.content.Context
import android.os.Build
import android.os.PersistableBundle
import android.widget.Toast
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.ClipEntry
import androidx.compose.ui.platform.ClipboardManager
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import si.goat.mobile.R

/**
 * The most one copy may hold. Android sends a copy in one binder call, and all calls of the app that run at the same time share about
 * 1 MB. A call that does not fit throws.
 */
internal const val CLIPBOARD_MAX_BYTES: Int = 256 * 1024

/** For the text of a whole file or artifact, which its screen has measured. Android still refuses what does not fit. */
internal const val CLIPBOARD_WHOLE_FILE: Int = Int.MAX_VALUE

/** Whether [text] is at most [maxBytes] as Android sends it: UTF-8 from Android 11 on, two bytes a character before. */
internal fun fitsClipboard(text: CharSequence, maxBytes: Int = CLIPBOARD_MAX_BYTES, sdk: Int = Build.VERSION.SDK_INT): Boolean {
    if (sdk < Build.VERSION_CODES.R) return text.length * 2L <= maxBytes
    if (text.length > maxBytes) return false
    var bytes = 0L
    for (char in text) {
        bytes += when {
            char.code < 0x80 -> 1
            // A pair of surrogates is one character of four bytes.
            char.code < 0x800 || char.isSurrogate() -> 2
            else -> 3
        }
        if (bytes > maxBytes) return false
    }
    return true
}

private fun ClipData.fits(maxBytes: Int): Boolean =
    (0 until itemCount).map(::getItemAt).all { fitsClipboard(it.text ?: "", maxBytes) && fitsClipboard(it.htmlText ?: "", maxBytes) }

/**
 * Puts [clip] on the clipboard. False when it is too long or Android refuses it, and then the person reads that nothing was copied.
 * A caller that says so itself passes false for [notify].
 */
internal fun Context.setClip(clip: ClipData, maxBytes: Int = CLIPBOARD_MAX_BYTES, notify: Boolean = true): Boolean {
    val isCopied = runCatching {
        val manager = getSystemService(android.content.ClipboardManager::class.java)
        if (manager == null || !clip.fits(maxBytes)) return@runCatching false
        manager.setPrimaryClip(clip)
        true
    }.getOrDefault(false)
    if (!isCopied && notify) sayNotCopied()
    return isCopied
}

/** [setClip] for a text. A [sensitive] one is hidden in the preview that Android shows of a copy. */
internal fun Context.copyText(
    label: String,
    text: String,
    sensitive: Boolean = false,
    maxBytes: Int = CLIPBOARD_MAX_BYTES,
    notify: Boolean = true,
): Boolean {
    val clip = ClipData.newPlainText(label, text)
    if (sensitive && Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
        clip.description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
    }
    return setClip(clip, maxBytes, notify)
}

private fun Context.sayNotCopied() {
    runCatching { Toast.makeText(this, R.string.artifacts_copy_failed, Toast.LENGTH_LONG).show() }
}

/** A clipboard that never ends the app. A copy that fails is said to the person, and one that cannot be read counts as empty. */
internal class BoundedClipboard(
    internal val system: ClipboardManager,
    private val context: Context,
    private val maxBytes: Int,
) : ClipboardManager by system {
    /** False when nothing was copied, so that a button does not say "Copied". */
    fun copy(text: String): Boolean = copy(AnnotatedString(text))

    fun copy(text: AnnotatedString): Boolean = said { fitsClipboard(text, maxBytes) && run { system.setText(text); true } }

    override fun setText(annotatedString: AnnotatedString) {
        copy(annotatedString)
    }

    override fun setClip(clipEntry: ClipEntry?) {
        said { clipEntry?.clipData?.fits(maxBytes) != false && run { system.setClip(clipEntry); true } }
    }

    override fun getText(): AnnotatedString? = runCatching { system.getText() }.getOrNull()

    override fun hasText(): Boolean = runCatching { system.hasText() }.getOrDefault(false)

    override fun getClip(): ClipEntry? = runCatching { system.getClip() }.getOrNull()

    private fun said(write: () -> Boolean): Boolean = runCatching(write).getOrDefault(false).also { if (!it) context.sayNotCopied() }
}

/** The clipboard for every copy button. */
@Composable
internal fun rememberBoundedClipboard(): BoundedClipboard = rememberClipboard(CLIPBOARD_MAX_BYTES)

/** The clipboard for text that can be as long as a file. */
@Composable
internal fun rememberGuardedClipboard(): ClipboardManager = rememberClipboard(CLIPBOARD_WHOLE_FILE)

@Composable
private fun rememberClipboard(maxBytes: Int): BoundedClipboard {
    val current = LocalClipboardManager.current
    val context = LocalContext.current
    return remember(current, context, maxBytes) { BoundedClipboard((current as? BoundedClipboard)?.system ?: current, context, maxBytes) }
}

/**
 * Selections and text fields in [content] copy to the [rememberGuardedClipboard]. A text field deletes what it cuts also when the copy fails,
 * so fields never get the smaller limit.
 */
@Composable
internal fun GuardedClipboard(content: @Composable () -> Unit) =
    CompositionLocalProvider(LocalClipboardManager provides rememberGuardedClipboard(), content = content)

/** Text that a person can select and copy, in any window. Every dialog and sheet starts with Android's own clipboard again. */
@Composable
internal fun GoatSelectionContainer(modifier: Modifier = Modifier, content: @Composable () -> Unit) =
    CompositionLocalProvider(LocalClipboardManager provides rememberBoundedClipboard()) { SelectionContainer(modifier, content) }
