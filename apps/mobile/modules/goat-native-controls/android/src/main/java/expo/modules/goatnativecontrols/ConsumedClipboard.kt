package expo.modules.goatnativecontrols

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Build

/**
 * Takes a used pairing link off the clipboard (#5667): an invite pairs once, so a second paste could only be refused.
 * Only when the clipboard still holds exactly the text that was pasted; anything copied since stays. Android 9+ clears
 * the clip; older versions have no clear call, so the clip becomes empty text. It compares the clip's own text only
 * (no coerceToText, which would read a content URI), so it is two clipboard binder calls and no I/O.
 */
internal object ConsumedClipboard {
  fun clearIfText(context: Context, expected: String): Boolean {
    if (expected.isEmpty()) return false
    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return false
    val clip = clipboard.primaryClip ?: return false
    if (clip.itemCount != 1) return false
    val current = clip.getItemAt(0).text?.toString() ?: return false
    if (current != expected) return false
    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
      clipboard.clearPrimaryClip()
    } else {
      clipboard.setPrimaryClip(ClipData.newPlainText("", ""))
    }
    return true
  }
}
