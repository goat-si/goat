package ai.trygoat.bridge.files

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import androidx.core.content.IntentCompat
import java.io.InputStream

class OfferedFile(val address: Uri, val name: String)

/** Reads what another app shares. Only content addresses of other apps count: a file path or an address of this app could name its own data. */
class SharedContent(private val context: Context) {
    fun offered(intent: Intent): List<OfferedFile> {
        val addresses = when (intent.action) {
            Intent.ACTION_SEND -> listOfNotNull(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java))
            Intent.ACTION_SEND_MULTIPLE ->
                IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
            else -> emptyList()
        }
        return addresses.filter(::isForeign).distinct().take(MAX_AT_ONCE).map { OfferedFile(it, SharedFileName.clean(nameOf(it))) }
    }

    fun isForeign(address: Uri): Boolean {
        if (address.scheme != ContentResolver.SCHEME_CONTENT) return false
        // Android accepts a user before the authority, as in 0@authority, and still opens the same provider.
        val authority = address.authority?.substringAfterLast('@')?.takeIf { it.isNotEmpty() } ?: return false
        val owner = context.packageManager.resolveContentProvider(authority, 0)?.packageName
        return owner != context.packageName && authority != context.packageName && !authority.startsWith(context.packageName + ".")
    }

    private fun nameOf(address: Uri): String? = runCatching {
        context.contentResolver.query(address, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null }
    }.getOrNull() ?: address.lastPathSegment

    fun open(file: OfferedFile): InputStream =
        runCatching { context.contentResolver.openInputStream(file.address) }.getOrNull() ?: throw ShareRefused(ShareRefusal.UNREADABLE)

    companion object {
        const val MAX_AT_ONCE = 20
    }
}
