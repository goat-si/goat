package ai.trygoat.bridge.security

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.os.PersistableBundle

object SensitiveClipboard {
    /** The key of ClipDescription.EXTRA_IS_SENSITIVE. Android 12 and older ignore it, some keyboards there do not. */
    private const val IS_SENSITIVE = "android.content.extra.IS_SENSITIVE"

    /** Copies [text] so that Android does not show it in the clipboard preview. */
    fun copy(context: Context, label: String, text: String) {
        val clip = ClipData.newPlainText(label, text)
        clip.description.extras = PersistableBundle().apply { putBoolean(IS_SENSITIVE, true) }
        context.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
    }

    /** Reads a pairing code and removes it, because whoever has the code can connect. */
    fun take(context: Context, accept: (String) -> Boolean): String? {
        val clipboard = context.getSystemService(ClipboardManager::class.java)
        if (clipboard.primaryClipDescription?.hasMimeType(ClipDescription.MIMETYPE_TEXT_PLAIN) != true) return null
        val text = clipboard.primaryClip?.getItemAt(0)?.text?.toString()?.trim() ?: return null
        if (!accept(text)) return null
        clipboard.clearPrimaryClip()
        return text
    }
}

