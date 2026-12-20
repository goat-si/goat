package si.goat.mobile.features.adaptive

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context

/**
 * Writes [target] the way RN copyThreadReference does on Android (apps/mobile/src/lib/copyThreadReference.ts and
 * GoatComposerClipboard.write in native/android/libs/goat-composer-editor-core): a pull request link as plain text,
 * a thread chip as HTML text whose fragment a GOAT composer imports on paste. False when the clipboard refuses.
 */
internal fun writeThreadCopyTarget(context: Context, target: ThreadCopyTarget): Boolean = runCatching {
    val clipboard = checkNotNull(context.getSystemService(ClipboardManager::class.java))
    clipboard.setPrimaryClip(
        when (target) {
            is ThreadCopyTarget.PullRequestLink -> ClipData.newPlainText("GOAT", target.url)
            is ThreadCopyTarget.ThreadChip -> ClipData.newHtmlText("GOAT", target.text, target.html)
        },
    )
}.isSuccess
