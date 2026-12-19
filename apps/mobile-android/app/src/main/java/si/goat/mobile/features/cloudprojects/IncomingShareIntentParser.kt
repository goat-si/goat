package si.goat.mobile.features.cloudprojects

import android.content.Intent
import android.net.Uri
import android.os.Build

/**
 * Android `Intent` wrapper for `ACTION_SEND` / `ACTION_SEND_MULTIPLE` share ingestion.
 *
 * Extracts extras and delegates to [IncomingShareModel.parseActionSendExtras].
 * Activity delivery (`MainActivity` `onCreate` / `onNewIntent`) and manifest `<intent-filter>`
 * belong to lane A1; draft import into `NewTaskFlowStore` belongs to lane A9.
 */
object IncomingShareIntentParser {
    @Suppress("DEPRECATION")
    fun parseIntent(
        intent: Intent?,
        createdAtMs: Long = System.currentTimeMillis(),
        resolveStream: (Uri) -> SharedStreamItem = { uri -> SharedStreamItem(uri = uri.toString()) },
    ): IncomingShareDraft? {
        if (intent == null) return null
        val action = intent.action ?: return null
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) return null
        val subject = intent.getStringExtra(Intent.EXTRA_SUBJECT)
        val text = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()
        val uris = when (action) {
            Intent.ACTION_SEND -> listOfNotNull(
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
                },
            )
            Intent.ACTION_SEND_MULTIPLE -> {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
                } else {
                    intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
                }
            }
            else -> emptyList()
        }
        val extras = ActionSendExtras(
            action = action,
            mimeType = intent.type,
            subject = subject,
            text = text,
            streams = uris.map(resolveStream),
        )
        return IncomingShareModel.parseActionSendExtras(extras = extras, createdAtMs = createdAtMs)
    }
}
